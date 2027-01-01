//! Adjacent, single-record indirect calls on a direct list. Observation and
//! execution both use the same filter. Never delay a call across a list cut.
use super::Scratch;
use crate::host::transition;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Off,
    Observe,
    Execute,
}

fn select(legacy: bool, value: Option<&str>) -> Mode {
    match (legacy, value) {
        (true, Some("observe")) => Mode::Observe,
        (true, None | Some("1" | "auto" | "on" | "")) => Mode::Execute,
        _ => Mode::Off,
    }
}

pub(crate) fn mode() -> Mode {
    if jaxe_shader::emit::legacy_gpu() { return Mode::Off; }
    let setting = if jaxe_shader::emit::rdna1() {
        if !super::fast_mesh() { return Mode::Off; }
        "JAXE_RDNA1_PAIRS"
    } else if crate::barriers::legacy::enabled() {
        "JAXE_POLARIS_PAIRS"
    } else {
        return Mode::Off;
    };
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = select(true, std::env::var(setting).ok().as_deref());
        if mode != Mode::Off {
            tracing::info!(?mode, "mesh pairing requested for noted lists");
        }
        mode
    })
}

// These translated mesh programs read buffers only. Their sole writes are
// to our private output. A pixel shader can still store through heap handles,
// so check both translations for stores and replacements as well.
pub(crate) fn audited(mesh: &str, pixel: &str) -> bool {
    matches!(
        (mesh, pixel),
        (
            "0a2ea81ca59d6510" | "29f7805ffefc2e63",
            "19acd330dacc8f32" | "4b3d2c8f7a15e7a1"
        ) | ("38ad582f523fd7cf", "d42a2d8a9d2c954a")
            | ("3a087a87f2a2ad3c", "89069e131eabee03")
            | ("45f081396c2c59ba", "59b1ba494f18c894")
            | ("7972997d15fd9e69", "9f14b72117e2abec")
    )
}

// Each title resource has its own bounds even when two views alias.
// Only X is read, but both complete records must be disjoint.
pub(crate) fn records(inputs: [(u64, u64, u64); 2]) -> Option<[u64; 2]> {
    let [Some(a), Some(b)] = inputs.map(|(base, size, at)| {
        base.checked_add(size)?;
        if base == 0 || base % 4 != 0 || at % 4 != 0 || size.saturating_sub(at) < 12 {
            return None;
        }
        base.checked_add(at)
    }) else {
        return None;
    };
    (a.abs_diff(b) >= 12).then_some([a, b])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Result {
    State,
    Pipeline,
    Arguments,
    Scratch,
    Bind,
    Observed,
    Paired,
    Partial,
    RetrySecond,
}

impl Result {
    /// Calls already started on the list. Only retry the untouched suffix.
    pub(crate) fn consumed(self) -> usize {
        match self {
            Self::Paired | Self::Partial => 2,
            Self::RetrySecond => 1,
            _ => 0,
        }
    }
}

/// Only CPU-side graphics-root writes may separate two prepared mesh jobs.
/// A three-word encoding fits even the shortest original view record.
#[derive(Clone, Copy)]
pub(crate) enum Edit {
    Constant(u32, u32, u32),
    View(u32, u64, u64),
    Table(u32, u64, Option<u64>),
}

impl Edit {
    pub(crate) fn words(self) -> [u64; 3] {
        let (kind, slot, a, b) = match self {
            Self::Constant(s, v, at) => (0u64, s, u64::from(v), u64::from(at)),
            Self::View(s, address, size) => (1, s, address, size),
            Self::Table(s, handle, None) => (2, s, handle, 0),
            Self::Table(s, handle, Some(layout)) => (3, s, handle, layout),
        };
        [(kind << 32) | u64::from(slot), a, b]
    }
}

// Taking the slice before applying it prevents a failed second bind
// from applying transient table fills again during serial recovery.
#[derive(Default)]
pub(crate) struct Edits<'a>(pub(crate) &'a [[u64; 3]]);

impl Edits<'_> {
    pub(crate) fn apply(&mut self, state: &mut crate::draw::State) {
        for &[key, a, b] in std::mem::take(&mut self.0) {
            let slot = key as u32;
            match key >> 32 {
                0 => state.set_constants(false, slot, &[a as u32], b as u32),
                1 => state.set_view(false, slot, a, b),
                2 => state.set_table_as(false, slot, a, None),
                3 => state.set_table_as(false, slot, a, Some(b)),
                _ => unreachable!("invalid recorded mesh binding"),
            }
        }
    }
}

pub(crate) static WITH_EDITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static BATCHED: AtomicU64 = AtomicU64::new(0);

static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
pub(crate) static REUSED: AtomicU64 = AtomicU64::new(0);
static SINGLES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Partition the existing counter without another atomic per indirect.
pub(crate) fn single(words: &[u64], end: usize, edits: usize) {
    // A recorded entry begins with a function and its exclusive end.
    let bucket = if end == 0 {
        0
    } else if edits > 0 {
        if edits == 1 && end + 4 == words.len() { 2 } else { 3 }
    } else if end == words.len() {
        1
    } else if words.get(end + 1) == Some(&(words.len() as u64)) {
        2
    } else {
        3
    };
    SINGLES[bucket].fetch_add(1, Relaxed);
}

pub(crate) fn count(result: Result) {
    COUNTS[result as usize].fetch_add(1, Relaxed);
}

pub(crate) fn report() {
    let [state, pipeline, arguments, scratch, bind, observed, paired, partial, retry_second] =
        COUNTS.each_ref().map(|n| n.swap(0, Relaxed));
    let [no_candidate, adjacent, one_between, multiple_between] =
        SINGLES.each_ref().map(|n| n.swap(0, Relaxed));
    tracing::info!(
        single_records = no_candidate + adjacent + one_between + multiple_between,
        no_candidate,
        adjacent,
        one_between,
        multiple_between,
        reused_mesh_slices = REUSED.swap(0, Relaxed),
        binding_candidates = WITH_EDITS.swap(0, Relaxed),
        binding_pairs = BATCHED.swap(0, Relaxed),
        state,
        pipeline,
        arguments,
        scratch,
        bind,
        observed,
        paired,
        partial,
        retry_second,
        "Polaris adjacent mesh pairs in interval"
    );
}

pub(crate) struct Layout {
    pub group_bytes: u32,
    pub primitives: u32,
    pub output_uav: u32,
    pub vertices_srv: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Prepare,
    Compute,
    Unpack,
}

impl Scratch {
    /// Two independent, uncounted X records. The fast path in PREP_SOURCE
    /// never reads or writes a slot map. Reuse its first 32 bytes for the
    /// second dispatch/draw, with the original layout for each command.
    ///
    /// # Safety
    /// A direct list and valid aligned input words held through execution.
    /// The caller binds the corresponding compute and graphics pipelines.
    /// The compute stage must only write the output slice. No graphics
    /// command is issued until both binds have succeeded.
    pub(crate) unsafe fn record_pair(
        &self,
        list: &ID3D12GraphicsCommandList,
        args: [u64; 2],
        layout: Layout,
        mut bind: impl FnMut(Phase) -> bool,
    ) -> bool {
        let cap = self.capacity(layout.group_bytes);
        if self.passes(cap) != 1 { return false; }
        let Some(second) = self.pair_output() else { return false };
        if cap == 0 || !bind(Phase::Prepare) {
            return false;
        }
        let common = D3D12_RESOURCE_STATE_COMMON;
        let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let srv = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let input = srv | D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT;
        // SAFETY: each independent output retains the full per-draw capacity.
        // Each prep writes 32 bytes at most. Both sets of commands are
        // consumed before scratch returns to the shared COMMON state.
        unsafe {
            let outputs = [self.output.GetGPUVirtualAddress(), second.GetGPUVirtualAddress()];
            let base = self.indirect.GetGPUVirtualAddress();
            list.ResourceBarrier(&[transition(&self.indirect, common, uav)]);
            list.SetComputeRootSignature(&self.prep.0);
            list.SetPipelineState(&self.prep.1);
            for (i, addr) in args.into_iter().enumerate() {
                let offset = (addr & 15) as u32;
                let params = [1, 12, cap, layout.primitives, offset, offset, 0, 0];
                list.SetComputeRoot32BitConstants(0, 8, params.as_ptr().cast(), 0);
                list.SetComputeRootShaderResourceView(1, addr & !15);
                list.SetComputeRootShaderResourceView(2, addr & !15);
                list.SetComputeRootUnorderedAccessView(3, base + i as u64 * 32);
                list.Dispatch(1, 1, 1);
            }
            list.ResourceBarrier(&[
                transition(&self.indirect, uav, input),
                transition(&self.output, common, uav),
                transition(second, common, uav),
            ]);
            let computed = bind(Phase::Compute);
            if computed {
                for i in 0..2u64 {
                    list.SetComputeRootUnorderedAccessView(
                        layout.output_uav,
                        outputs[i as usize],
                    );
                    list.ExecuteIndirect(&self.dispatch, 1, &self.indirect, i * 32, None, 0);
                }
                list.ResourceBarrier(&[
                    transition(&self.output, uav, srv),
                    transition(second, uav, srv),
                ]);
            }
            let drawn = computed && bind(Phase::Unpack);
            if drawn {
                list.IASetPrimitiveTopology(
                    windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                );
                for i in 0..2u64 {
                    list.SetGraphicsRootShaderResourceView(
                        layout.vertices_srv,
                        outputs[i as usize],
                    );
                    list.ExecuteIndirect(&self.draw, 1, &self.indirect, 16 + i * 32, None, 0);
                }
            }
            list.ResourceBarrier(&[
                transition(&self.output, if computed { srv } else { uav }, common),
                transition(second, if computed { srv } else { uav }, common),
                transition(&self.indirect, input, common),
            ]);
            drawn
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_defaults_to_legacy_only_and_respects_opt_out() {
        for value in [None, Some("0"), Some("1"), Some("observe"), Some("yes")] {
            assert_eq!(select(false, value), Mode::Off);
        }
        assert_eq!(select(true, None), Mode::Execute);
        assert_eq!(select(true, Some("0")), Mode::Off);
        assert_eq!(select(true, Some("off")), Mode::Off);
        assert_eq!(select(true, Some("yes")), Mode::Off);
        assert_eq!(select(true, Some("observe")), Mode::Observe);
        assert_eq!(select(true, Some("1")), Mode::Execute);
    }

    #[test]
    fn single_records_need_alignment_bounds_and_disjoint_ranges() {
        assert_eq!(records([(16, 12, 0), (80, 16, 4)]), Some([16, 84]));
        assert_eq!(records([(16, 12, 0), (80, 12, 4)]), None);
        assert_eq!(records([(16, 12, 0), (20, 12, 0)]), None);
        let same = |base, size, offsets: [u64; 2]| records(offsets.map(|at| (base, size, at)));
        assert_eq!(same(16, 24, [0, 12]), Some([16, 28]));
        assert_eq!(same(16, 32, [20, 4]), Some([36, 20]));
        for bad in [[0, 8], [0, 0], [1, 16], [0, 24], [0, u64::MAX]] {
            assert_eq!(same(16, 32, bad), None);
        }
        assert_eq!(same(16, 23, [0, 12]), None);
        assert_eq!(same(u64::MAX - 15, 32, [0, 12]), None);
    }

    #[test]
    fn reject_unknown_combinations_and_pixel_shader_writes() {
        assert!(audited("0a2ea81ca59d6510", "19acd330dacc8f32"));
        assert!(!audited("0a2ea81ca59d6510", "59b1ba494f18c894"));
        for ps in ["8ba01719b71d1d35", "f7e1d1eb6ccd3923", "6a95a0ddf9ce7d21"] {
            assert!(!audited("29f7805ffefc2e63", ps));
        }
    }
}
