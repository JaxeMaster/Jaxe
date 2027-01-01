//! Compute and vertex mesh dispatch. Prep shader and root signature adapted from
//! cgz12345/vodka-legacy 4ea86be, larp-nomesh-compat.patch (GPL-3.0-or-later).
//! Only the graphics queue consumes these buffers. Each invocation returns
//! scratch to COMMON so independently recorded lists can execute in any order.
use crate::hostmem::Pool;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use crate::host::{Host, host};

pub(crate) mod pairs;

pub(crate) mod indexed;
pub(crate) use indexed::Indexed;

#[derive(Clone, Copy)]
struct Budget {
    output: u32,
    fast: bool,
}

static MULTIPASS: OnceLock<Budget> = OnceLock::new();

fn budget(mb: u64, fast: bool) -> Budget {
    let output = match mb {
        7680.. => 256,
        5632.. => 128,
        _ => 64,
    };
    Budget { output: output << 20, fast: fast && mb >= 5632 }
}

pub(crate) fn set_rdna1(mb: u64, fast: bool) {
    let _ = MULTIPASS.set(budget(mb, fast));
}

/// Reuse the complete multi-pass command layout. A smaller output changes
/// the slice size, never the number of groups covered by a dispatch.
pub(crate) fn set_legacy(mb: u64) {
    let _ = MULTIPASS.set(budget(mb, false));
}

fn fit_output(mut bytes: u32, room: Option<u64>) -> u32 {
    // At most a quarter of remaining working space for mesh output. Leave
    // headroom for descriptors, the optional index buffer and streaming.
    if let Some(headroom) = room {
        while bytes > BYTES && u64::from(bytes) * 4 > headroom {
            bytes /= 2;
        }
    }
    bytes
}

#[test]
fn legacy_scratch_respects_pressure_and_covers_a_full_dispatch() {
    for (mb, spare, expected) in [(4096, 0, 32), (6144, 256, 64), (8192, 512, 128),
                                  (8192, 1024, 256), (3072, 2048, 64)] {
        let bytes = fit_output(budget(mb, false).output, Some(spare << 20));
        assert_eq!(bytes, expected << 20);
        for stride in (2560..=35840).step_by(512) {
            let cap = stock_capacity(bytes, stride, 65535);
            let passes = rx_passes(cap);
            let slice = if passes > 1 { cap & !3 } else { cap };
            assert!(slice * passes >= 65535);
        }
    }
    assert_eq!(fit_output(128 << 20, None), 128 << 20);
}

pub(crate) fn fast_mesh() -> bool {
    MULTIPASS.get().is_some_and(|b| b.fast)
}

// Only allocation pressure is transient. Do not retry device loss or a
// rejected root signature, shader or command signature on every draw.
struct RetryCell<T> {
    ready: OnceLock<Option<T>>,
    retry: Mutex<Option<Instant>>,
}

impl<T> RetryCell<T> {
    const fn new() -> Self {
        Self { ready: OnceLock::new(), retry: Mutex::new(None) }
    }

    fn get(&self, now: impl Fn() -> Instant, make: impl FnOnce() -> Result<Option<T>, ()>) -> Option<&T> {
        if let Some(value) = self.ready.get() {
            return value.as_ref();
        }
        let mut retry = self.retry.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(value) = self.ready.get() {
            return value.as_ref();
        }
        if retry.is_some_and(|deadline| now() < deadline) {
            return None;
        }
        match make() {
            Ok(value) => self.ready.get_or_init(|| value).as_ref(),
            Err(()) => {
                *retry = Some(now() + Duration::from_secs(1));
                tracing::warn!("mesh scratch allocation failed, retrying after one second");
                None
            }
        }
    }
}

#[test]
fn scratch_allocation_failure_recovers_without_retrying_device_loss() {
    let cache = RetryCell::new();
    let start = Instant::now();
    assert_eq!(cache.get(|| start, || Err(())), None);
    assert_eq!(cache.get(|| start, || panic!("busy retry")), None);
    assert_eq!(cache.get(|| start + Duration::from_secs(1), || Ok(Some(7))), Some(&7));
    assert_eq!(cache.get(|| panic!("hot clock"), || panic!("reallocation")), Some(&7));
    let lost = RetryCell::<usize>::new();
    assert!(lost.get(|| start, || Ok(None)).is_none());
    assert!(lost.get(|| start + Duration::from_secs(2), || panic!("lost")).is_none());
}

pub(crate) struct Scratch {
    pub indexed: Option<Indexed>,
    rdna1: bool,
    pub time_passes: bool,
    pub compact_commands: bool,
    second: OnceLock<Option<ID3D12Resource>>,
    output_bytes: u32,
    pub(crate) command_slots: u32,
    max_groups: u32,
    pub chunks: u32,
    pub output: ID3D12Resource,
    pub indirect: ID3D12Resource,
    pub prep: (ID3D12RootSignature, ID3D12PipelineState),
    pub dispatch: ID3D12CommandSignature,
    pub draw: ID3D12CommandSignature,
}
const BYTES: u32 = 32 << 20;
// Each chunk has a dispatch at 0 and a draw at 16. The optional
// per-group ID map follows all command records.
pub(crate) const ARG_BYTES: u64 = 32;
const MAX_GROUPS: u32 = 4096;
const MAX_CHUNKS: u32 = 64; // Polaris override only.
// Even the smallest supported aligned capacity (four groups) can cover
// the entire first dispatch. Paired calls share the header, never a map.
const RX_MAX_CHUNKS: u32 = 65535u32.div_ceil(4);
const RX_HEADER: u64 = RX_MAX_CHUNKS as u64 * ARG_BYTES;
const RX_INDIRECT_BYTES: u64 = RX_HEADER + 2 * 65536 * 4;
const _: () = assert!(RX_INDIRECT_BYTES >= 2 * RX_HEADER);
pub(crate) const PAIR_ARGS: u32 = 2;
pub(crate) const RECORDS: u32 = 3;

/// A counted batch carries the number of records already consumed. The
/// GPU owns the count, so even a skipped record needs cleared commands.
/// safe_indirect_count has bounded every argument offset to a u32.
pub(crate) fn batches(
    args: [u32; 8],
    records_per_batch: u32,
) -> impl Iterator<Item = [u32; 8]> {
    (0..args[0]).step_by(records_per_batch as usize).map(move |first| {
        let mut batch = args;
        batch[0] = (args[0] - first).min(records_per_batch);
        batch[4] += first * args[1];
        if args[6] > RECORDS {
            batch[6] += first;
        }
        batch
    })
}

fn parse_chunks(value: Option<&str>) -> u32 {
    value
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| (1..=MAX_CHUNKS).contains(n))
        .unwrap_or(2)
}

pub(crate) fn chunks() -> u32 {
    static COUNT: OnceLock<u32> = OnceLock::new();
    *COUNT.get_or_init(|| {
        let n = parse_chunks(std::env::var("JAXE_POLARIS_MESH_CHUNKS").ok().as_deref());
        tracing::info!(chunks = n, "Polaris indirect mesh scratch");
        n
    })
}

#[test]
fn indirect_continuation_defaults_to_two_and_is_bounded() {
    for v in [None, Some("0"), Some("65"), Some("auto"), Some("-1")] {
        assert_eq!(parse_chunks(v), 2);
    }
    assert_eq!(parse_chunks(Some("1")), 1);
    assert_eq!(parse_chunks(Some("2")), 2);
    assert_eq!(parse_chunks(Some("64")), 64);
}

const WIDE_OUTPUT: u32 = 384 << 20;

// A mapped stream can contain multiple valid records whose total exceeds
// 65,535 groups. Its aggregate limit depends on rounding to a whole number
// of slices. Preserve the original boundaries and map offsets for that case.
fn stock_capacity(output: u32, group_bytes: u32, max_groups: u32) -> u32 {
    output.min(256 << 20).checked_div(group_bytes).unwrap_or(0).min(max_groups)
}

#[test]
fn wider_scratch_keeps_the_original_group_limit_for_multiple_records() {
    // Two 40k records fit two stock slices. A single wider slice would
    // silently discard the last 14,465 groups of the second record.
    let cap = stock_capacity(WIDE_OUTPUT, 5632, 65535);
    assert_eq!((cap & !3) * rx_passes(cap), 95320);
    for stride in (2560..=35840).step_by(512) {
        let c = stock_capacity(WIDE_OUTPUT, stride, 65535);
        assert_eq!(c, ((256 << 20) / stride).min(65535));
        assert_eq!(stock_capacity(128 << 20, stride, 65535), (128 << 20) / stride);
    }
}

// Allocate once at startup. Keep the existing index budget. A failed
// experiment must retry the exact stock size before the normal halving path.
fn wide_allowed(profile: Budget, level: u8, room: Option<u64>) -> bool {
    profile.fast && profile.output == 256 << 20 && level == 0
        && room.is_some_and(|bytes| bytes >= 1024 << 20)
}

fn allocate_output<T>(stock: u32, wide: bool, mut allocate: impl FnMut(u32) -> Option<T>)
    -> Option<(T, u32)>
{
    if wide && let Some(output) = allocate(WIDE_OUTPUT) {
        return Some((output, WIDE_OUTPUT));
    }
    let mut bytes = stock;
    loop {
        if let Some(output) = allocate(bytes) {
            return Some((output, bytes));
        }
        if bytes <= BYTES { return None; }
        bytes /= 2;
    }
}

#[test]
fn wide_mesh_respects_pressure_and_restores_the_original_retry_sequence() {
    let high = budget(8192, true);
    assert!(wide_allowed(high, 0, Some(1 << 30)));
    for b in [budget(8192, false), budget(6144, true), budget(4096, true)] {
        assert!(!wide_allowed(b, 0, Some(4 << 30)));
    }
    assert!(!wide_allowed(high, 1, Some(4 << 30)));
    assert!(!wide_allowed(high, 0, None));
    assert!(!wide_allowed(high, 0, Some((1 << 30) - 1)));
    let mut attempts = Vec::new();
    let result = allocate_output(high.output, true, |bytes| {
        attempts.push(bytes >> 20);
        (bytes == 128 << 20).then_some(())
    });
    assert_eq!(attempts, [384, 256, 128]);
    assert_eq!(result, Some(((), 128 << 20)));
    assert_eq!(allocate_output(high.output, false, Some), Some((256 << 20, 256 << 20)));
    assert_eq!(allocate_output::<()>(high.output, true, |_| None), None);
}

impl Scratch {
    fn new(
        h: &Host,
        mut allocate: impl FnMut(u64) -> Option<ID3D12Resource>,
    ) -> Result<Option<Self>, ()> {
        // A native RDNA3 host runs only the reported program this way. It takes the
        // exact multi-pass form, which never cuts a draw's groups.
        let native = budget(8192, false);
        let rdna = MULTIPASS.get().or_else(|| {
            (jaxe_shader::emit::mesh_compute_enabled()
                || crate::pipeline::host::waxman::requested() == Some(jaxe_shader::emit::Waxman::Compute))
                .then_some(&native)
        });
        let requested = if rdna.is_some() { 1 } else { chunks() };
        let wide = requested == 2;
        let stock = rdna.map_or(if wide { BYTES * 2 } else { BYTES }, |b| b.output);
        let adaptive = rdna.is_some() && (jaxe_shader::emit::legacy_gpu()
            || (jaxe_shader::emit::rdna1() && crate::legacy_gpu::stream()));
        let stock = if adaptive {
            fit_output(stock, crate::cardmem::figures().map(|f| f.target().saturating_sub(f.used)))
        } else { stock };
        let larger = jaxe_shader::emit::rdna1() && rdna.is_some_and(|b| {
            std::env::var("JAXE_RDNA1_WIDE_MESH").as_deref() == Ok("1")
                && !crate::barriers::legacy::enabled()
                && wide_allowed(*b, crate::cardmem::auto::level(),
                    crate::cardmem::figures().map(|f| f.target().saturating_sub(f.used)))
        });
        let (output, bytes) = allocate_output(stock, larger, |n| allocate(u64::from(n))).ok_or(())?;
        // At most two full 64K maps after rounding up to a whole final pass.
        let size = if rdna.is_some() {
            RX_INDIRECT_BYTES
        } else {
            (ARG_BYTES + u64::from(MAX_GROUPS) * 4) * u64::from(requested)
        };
        let indirect = allocate(size).ok_or(())?;
        let Some(mut scratch) = Self::with_buffers(&h.device, output, indirect) else {
            return Ok(None);
        };
        scratch.chunks = requested;
        if let Some(b) = rdna {
            scratch.rdna1 = true;
            scratch.compact_commands = b.fast && !crate::barriers::legacy::enabled()
                && std::env::var("JAXE_RDNA1_MESH_COMMANDS").as_deref() == Ok("1");
            scratch.max_groups = 65535;
            if b.fast && bytes >= 128 << 20 {
                scratch.indexed = Indexed::new(h, bytes.min(stock) / 4);
            }
        } else if wide && scratch.output_bytes >= BYTES * 2 {
            scratch.max_groups = MAX_GROUPS * 2;
            scratch.chunks = 1;
        }
        tracing::info!(
            bytes = scratch.output_bytes,
            groups = scratch.max_groups,
            indexed = scratch.indexed.is_some(),
            rdna1 = scratch.rdna1,
            time_passes = scratch.time_passes,
            compact_commands = scratch.compact_commands,
            "mesh scratch ready"
        );
        Ok(Some(scratch))
    }

    pub fn passes(&self, cap: u32) -> u32 {
        if self.rdna1 { rx_passes(cap) } else { self.chunks }
    }

    /// The output budget limits a single pass, never the dispatch.
    pub(crate) fn indirect_passes(&self, cap: u32) -> u32 {
        self.chunks.max(rx_passes(cap))
    }

    pub(crate) fn can_index(&self, group_bytes: u32, primitives: u32) -> bool {
        self.indexed.as_ref().is_some_and(|idx| {
            // Select the unpack shader with the original budget. At 384 MiB
            // some layouts fit the output in one pass but still need two
            // index slices. draw.rs clamps the actual slices to both buffers.
            let output = stock_capacity(self.output_bytes, group_bytes, self.max_groups);
            fits_index_passes(output, idx.capacity(primitives))
        })
    }

    /// The caller holds scratch in INDIRECT_ARGUMENT state. PREP writes X
    /// at the start of each slot. With MaxCommandCount=1, zero suppresses
    /// the command and any positive X consumes exactly one record.
    pub(crate) unsafe fn execute(
        &self,
        list: &ID3D12GraphicsCommandList,
        signature: &ID3D12CommandSignature,
        offset: u64,
    ) {
        let count = self.rdna1.then_some(&self.indirect);
        let slot = if self.rdna1 { offset & !(ARG_BYTES - 1) } else { 0 };
        // SAFETY: both reads are inside the same prepared 32-byte slot.
        unsafe { list.ExecuteIndirect(signature, 1, &self.indirect, offset, count, slot) };
    }

    #[cfg(test)]
    pub(crate) fn enable_test_counts(&mut self) {
        self.rdna1 = true;
    }

    #[cfg(test)]
    pub(crate) fn set_test_pair_output(&self, second: ID3D12Resource) {
        assert!(self.second.set(Some(second)).is_ok());
    }

    /// Keep a second output only when an eligible pair actually arrives.
    /// If either draw needs multiple passes, replay both serially in order.
    pub(crate) fn pair_output(&self) -> Option<&ID3D12Resource> {
        if self.chunks != 1 {
            return None;
        }
        self.second.get_or_init(|| {
            host()?.uav_buffer(Pool::Bind, u64::from(self.output_bytes))
        }).as_ref()
    }

    pub(crate) fn with_buffers(
        device: &ID3D12Device,
        output: ID3D12Resource,
        indirect: ID3D12Resource,
    ) -> Option<Self> {
        // SAFETY: scratch owns both buffers for its lifetime.
        let output_bytes = u32::try_from(unsafe { output.GetDesc() }.Width).ok()?;
        let command_slots = u32::try_from(unsafe { indirect.GetDesc() }.Width / ARG_BYTES).ok()?;
        if command_slots < 2 {
            return None;
        }
        Some(Self {
            indexed: None,
            rdna1: false,
            time_passes: crate::cardzones::mesh_times(),
            compact_commands: false,
            second: OnceLock::new(),
            output_bytes,
            command_slots,
            max_groups: MAX_GROUPS,
            chunks: 1,
            output,
            indirect,
            prep: create_prep_pipeline(device)?,
            dispatch: create_command_signature(
                device,
                D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
                12,
            )?,
            draw: create_command_signature(device, D3D12_INDIRECT_ARGUMENT_TYPE_DRAW, 16)?,
        })
    }

    pub fn get() -> Option<&'static Self> {
        static SCRATCH: RetryCell<Scratch> = RetryCell::new();
        SCRATCH.get(Instant::now, || {
            let Some(h) = host() else { return Err(()) };
            match Self::new(h, |size| h.uav_buffer(Pool::Bind, size)) {
                // SAFETY: the live Host owns this device.
                Err(()) if unsafe { h.device.GetDeviceRemovedReason() }.is_err() => Ok(None),
                result => result,
            }
        })
    }
    pub(crate) fn draw_capacity(&self, bytes: u32, mapped: bool) -> u32 {
        if mapped && self.rdna1 {
            stock_capacity(self.output_bytes, bytes, self.max_groups)
        } else {
            self.capacity(bytes)
        }
    }

    pub fn capacity(&self, bytes: u32) -> u32 {
        self.output_bytes.checked_div(bytes).unwrap_or(0).min(self.max_groups)
    }
}
// Cover the first unseen single dispatch as well as later calls. Map slices
// use the same four-group alignment as the command recorder.
fn rx_passes(cap: u32) -> u32 {
    if cap >= 65535 { return 1; }
    65535u32.div_ceil((cap & !3).max(4))
}

// Index conversion is an extra GPU dispatch. It must not also force
// another complete mesh pass or depend on the pair observation mode.
fn fits_index_passes(output: u32, indices: u32) -> bool {
    indices >= 4 && output >= 4 && rx_passes(output.min(indices)) == rx_passes(output)
}

#[cfg(test)]
pub(crate) fn check_scratch_recovery(draw: fn(&Scratch)) {
    let h = host().unwrap();
    // Try both the original two-chunk layout and the current 4 GiB profile.
    jaxe_shader::emit::set_legacy_gpu(true, false, true, false);
    for legacy in [false, true] {
        if legacy {
            set_legacy(4096);
        }
        let indirect = if legacy { RX_INDIRECT_BYTES } else { 32832 };
        let large = 64 << 20;
        let small = 32 << 20;
        for failures in [&[large, small][..], &[indirect], &[large], &[]] {
            let cache = RetryCell::new();
            let start = Instant::now();
            let attempt = |ms, fail: &[u64]| {
                let mut sizes = Vec::new();
                let result = cache.get(
                    || start + Duration::from_millis(ms),
                    || Scratch::new(h, |size| {
                        sizes.push(size);
                        if fail.contains(&size) { None } else { h.uav_buffer(Pool::Bind, size) }
                    }),
                );
                (result, sizes)
            };
            let (first, sizes) = attempt(0, failures);
            let scratch = if failures == [large] || failures.is_empty() {
                let expected = if failures.is_empty() {
                    vec![large, indirect]
                } else {
                    vec![large, small, indirect]
                };
                assert_eq!(sizes, expected);
                first.unwrap()
            } else {
                assert!(first.is_none());
                assert_eq!(sizes, [large, if failures == [indirect] { indirect } else { small }]);
                for ms in [1, 500, 999] {
                    let (result, sizes) = attempt(ms, &[]);
                    assert!(result.is_none() && sizes.is_empty());
                }
                let (again, retried) = attempt(1000, failures);
                assert!(again.is_none());
                assert_eq!(retried, sizes);
                assert!(attempt(1999, &[]).1.is_empty());
                let (recovered, sizes) = attempt(2000, &[]);
                assert_eq!(sizes, [large, indirect]);
                recovered.unwrap()
            };
            let (cached, sizes) = attempt(3000, failures);
            assert!(sizes.is_empty() && std::ptr::eq(scratch, cached.unwrap()));
            for bytes in [2560, 8192, 35840] {
                let cap = scratch.capacity(bytes);
                let passes = scratch.indirect_passes(cap);
                assert!(passes <= scratch.command_slots);
                assert!(u64::from(if passes > 1 { cap & !3 } else { cap }) * u64::from(passes) >= 65535);
            }
            draw(scratch);
        }
    }
}

#[test]
fn indexing_never_adds_a_pass_for_small_vertex_layouts() {
    assert!(!fits_index_passes(65535, 43690));
    assert!(!fits_index_passes(32768, 21845));
    assert!(fits_index_passes(43690, 43690));
    assert!(fits_index_passes(7490, 43690));
    assert!(!fits_index_passes(7490, 0));
}

#[test]
#[ignore = "isolated RX 5000 enhanced mode with JAXE_RDNA1_WIDE_MESH=1 and JAXE_RDNA1_TIMES=1"]
fn rx5000_wide_scratch_and_mesh_marks_reach_the_device() {
    let _h = host().unwrap();
    jaxe_shader::emit::set_rdna1(false, true, true, false);
    set_rdna1(8192, true);
    let s = Scratch::get().unwrap();
    assert_eq!(s.output_bytes, 384 << 20);
    assert_eq!(s.passes(s.draw_capacity(35840, false)), 6);
    assert_eq!(s.passes(s.draw_capacity(35840, true)), 9);
    assert_eq!(s.draw_capacity(5632, true) & !3, 47660);
    assert_eq!(s.draw_capacity(5632, false), 65535);
    assert!(s.indexed.is_some());
    // Widening the output must not switch indexed shaders to serial unpack.
    assert!(s.can_index(5632, 128));
    assert!(!s.can_index(2560, 128));
    assert!(s.time_passes);
    assert_eq!(crate::cardzones::limit(), 16383);
}

#[test]
fn rx5000_budget_and_first_draw_continuation_are_bounded() {
    for (mb, size, fast) in [(0,64,false), (4096,64,false), (6144,128,true), (8192,256,true)] {
        let b = budget(mb, true);
        assert_eq!((b.output >> 20, b.fast), (size, fast));
        assert!(!budget(mb, false).fast);
    }
    assert_eq!(rx_passes((32 << 20) / 35840), 71);
    for cap in 4..=65535 {
        let n = rx_passes(cap);
        let slots = if n > 1 { cap & !3 } else { cap };
        assert!((65535..=131072).contains(&(slots * n)));
        assert!(n <= RX_MAX_CHUNKS);
        assert!(u64::from(n) * ARG_BYTES + u64::from(slots * n) * 4 <= RX_INDIRECT_BYTES);
        assert!(u64::from(n) * 2 * ARG_BYTES <= RX_INDIRECT_BYTES);
    }
}

pub(crate) fn safe_indirect_count(available: u64, stride: u32, max: u32, offset: u32) -> u32 {
    if stride < 4 || stride % 4 != 0 || available < 4 || offset % 4 != 0 {
        return 0;
    }
    let stride = u64::from(stride);
    let last = u64::from(u32::MAX) - 3;
    let offset = u64::from(offset);
    if offset > last {
        return 0;
    }
    u64::from(max.min(4096))
        .min(1 + (available - 4) / stride)
        .min(1 + (last - offset) / stride) as u32
}
const PREP_SOURCE: &str = r#"
cbuffer PrepArgs : register(b0) {
    uint max_cmds;
    uint stride_bytes;
    uint group_cap;
    uint max_primitives;
    uint args_offset;
    uint count_offset;
    uint input_kind;  // 0/1 mapped, 2 pair, 3 separate records, 4 + first counted record
    uint extra_chunks;
};

ByteAddressBuffer args_buf  : register(t0);
ByteAddressBuffer count_buf : register(t1);
RWByteAddressBuffer out_ind : register(u0);

// A single dispatch prepares every chunk. Completely overwrite even
// unused commands, since the scratch is reused across calls.
void commands(uint total, uint start) {
    for (uint i = 0; i <= extra_chunks; ++i) {
        uint n = min(total, group_cap);
        uint at = (start + i) * 32;
        out_ind.Store3(at, uint3(n, 1, 1));
        // Indexed records reuse the padding after the three dispatch words.
        if (max_primitives & 0x80000000u) {
            out_ind.Store(at + 12, n * (max_primitives & 0x7fffffffu) * 3);
            out_ind.Store4(at + 16, uint4(1, 0, 0, 0));
        } else {
            out_ind.Store4(at + 16, uint4(n * max_primitives * 3, 1, 0, 0));
        }
        total -= n;
    }
}

[numthreads(1, 1, 1)]
void main() {
    // Give each record a complete set of commands. The mesh CS adds
    // the local chunk base, so no aggregate group-ID map is needed.
    if (input_kind >= 3u) {
        uint active = max_cmds;
        if (input_kind >= 4u) {
            uint count = count_buf.Load(count_offset);
            uint first = input_kind - 4u;
            active = count > first ? min(count - first, max_cmds) : 0u;
        }
        for (uint r = 0; r < max_cmds; ++r) {
            uint groups = 0;
            if (r < active) groups = args_buf.Load(args_offset + r * stride_bytes);
            commands(groups <= 65535u ? groups : 0u, r * (extra_chunks + 1));
        }
        return;
    }
    // The single-record path adds the chunk base in the mesh CS.
    if (max_cmds == 1u && input_kind != 1u) {
        uint gx = args_buf.Load(args_offset);
        commands(gx <= 65535u ? gx : 0u, 0);
        if (input_kind == 2u) {
            uint second = count_buf.Load(count_offset);
            commands(second <= 65535u ? second : 0u, extra_chunks + 1);
        }
        return;
    }
    uint num_cmds = min(max_cmds, 4096u);
    if (input_kind == 1u) {
        num_cmds = min(num_cmds, count_buf.Load(count_offset));
    }
    uint limit = group_cap * (extra_chunks + 1);
    uint map_offset = 32 * (extra_chunks + 1);
    uint emitted = 0;
    for (uint i = 0; i < num_cmds && emitted < limit; ++i) {
        // Only X is supplied. Unfilled records can contain garbage.
        uint gx = args_buf.Load(args_offset + i * stride_bytes);
        if (gx == 0 || gx > 65535u) continue;
        // A record can straddle chunks. Only a new record resets g.
        for (uint g = 0; g < gx && emitted < limit; ++g) {
            out_ind.Store(map_offset + emitted * 4, g);
            emitted++;
        }
    }
    commands(emitted, 0);
}
"#;
pub(crate) fn create_prep_pipeline(
    device: &ID3D12Device,
) -> Option<(ID3D12RootSignature, ID3D12PipelineState)> {
    create_mesh_pipeline(device, PREP_SOURCE)
}

pub(crate) fn create_mesh_pipeline(device: &ID3D12Device, source: &str)
    -> Option<(ID3D12RootSignature, ID3D12PipelineState)> {
    let params = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                    Num32BitValues: 8,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR {
                    ShaderRegister: 1,
                    RegisterSpace: 0,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];

    let root_desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        ..Default::default()
    };
    let mut sig_blob = None;
    let mut err_blob = None;
    // SAFETY: valid root signature descriptor.
    let ser = unsafe {
        D3D12SerializeRootSignature(
            &root_desc,
            D3D_ROOT_SIGNATURE_VERSION_1_0,
            &mut sig_blob,
            Some(&mut err_blob),
        )
    };
    if let Err(e) = ser {
        tracing::warn!(error = %e, "mesh_emu prep root signature serialization failed");
        return None;
    }
    let sig_blob = sig_blob?;
    // SAFETY: `sig_blob` is a valid serialized root signature.
    let sig_slice = unsafe {
        std::slice::from_raw_parts(
            sig_blob.GetBufferPointer().cast::<u8>(),
            sig_blob.GetBufferSize(),
        )
    };
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, sig_slice) }.ok()?;

    let mut code = None;
    let mut compile_err = None;
    // SAFETY: source is valid UTF-8 HLSL.
    let hr = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("mesh_emu_prep"),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut compile_err),
        )
    };
    if let Err(e) = hr {
        let msg = compile_err.map(|b| unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(
                b.GetBufferPointer().cast::<u8>(),
                b.GetBufferSize(),
            ))
            .unwrap_or("")
            .to_string()
        });
        tracing::warn!(error = %e, ?msg, "mesh_emu prep CS compilation failed");
        return None;
    }
    let code = code?;
    let pso_desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: unsafe { std::mem::transmute_copy(&root) },
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: unsafe { code.GetBufferPointer() },
            BytecodeLength: unsafe { code.GetBufferSize() },
        },
        ..Default::default()
    };
    let pso: ID3D12PipelineState = unsafe { device.CreateComputePipelineState(&pso_desc) }.ok()?;

    Some((root, pso))
}

fn create_command_signature(
    device: &ID3D12Device,
    arg_type: D3D12_INDIRECT_ARGUMENT_TYPE,
    stride: u32,
) -> Option<ID3D12CommandSignature> {
    let arg = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: arg_type,
        ..Default::default()
    };
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: stride,
        NumArgumentDescs: 1,
        pArgumentDescs: &arg,
        NodeMask: 0,
    };
    let mut sig: Option<ID3D12CommandSignature> = None;
    // SAFETY: `desc` has 1 non-root-constant indirect argument, so root signature is null.
    unsafe { device.CreateCommandSignature(&desc, None::<&ID3D12RootSignature>, &mut sig) }.ok()?;
    sig
}

#[test]
#[ignore = "isolated forced legacy D3D12 device with the default Polaris settings"]
fn polaris_defaults_enable_full_dispatch_and_lazy_pairing() {
    let h = host().unwrap();
    assert!(crate::barriers::legacy::enabled());
    assert_eq!(pairs::mode(), pairs::Mode::Execute);
    let s = Scratch::get().unwrap();
    assert_eq!(s.capacity(8192), 8192);
    assert_eq!(s.chunks, 1);
    assert!(s.second.get().is_none());
    let second = s.pair_output().expect("second output on demand");
    // SAFETY: both resources belong to process-lifetime scratch.
    unsafe {
        assert_ne!(second.GetGPUVirtualAddress(), s.output.GetGPUVirtualAddress());
        assert_eq!(second.GetDesc().Width, s.output.GetDesc().Width);
    }
    assert_eq!(h.log_messages(), None);
}
