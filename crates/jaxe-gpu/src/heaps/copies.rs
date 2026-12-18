//! Reusable copy packing, adapted from skuza-oss/vodka f6426ea and 41441a0
//! (GPL-3.0-or-later, adwen-007 #1441 and Antoniazog493's clearing design).
//!
//! The parent allocator already picks the fullest fitting heap and joins
//! adjacent holes. A slot here stays *taken* across two retirements. After
//! the last COM reference and all prior submissions, we queue a clear. Only
//! once the submission carrying that clear has landed does dropping Tiles
//! publish the slot. Thus even a direct upload or a list on another queue
//! cannot race a late clear. Fresh heaps are created zeroed.

use super::{Kind, STEP, Tiles};
use crate::host::Host;
use crate::hostmem::Pool;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D::ID3DDestructionNotifier;
use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12Resource};
use windows::core::Interface;

const LARGEST: u64 = 1 << 20;
const KINDS: [Kind; 2] = [Kind::OwnedCopy, Kind::UploadedCopy];

fn reuse_enabled(setting: Option<&str>) -> bool {
    !setting.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| reuse_enabled(std::env::var("JAXE_COPY_SLAB_REUSE").ok().as_deref()))
}

fn size_for(budget: u64) -> u64 {
    if budget < 10 << 30 { 4 << 20 } else { 8 << 20 }
}

pub(super) fn capacity() -> u64 {
    static BY_BUDGET: OnceLock<u64> = OnceLock::new();
    *BY_BUDGET.get_or_init(|| {
        let bytes = crate::cardmem::figures().map_or(4 << 20, |f| size_for(f.budget));
        tracing::info!(
            heap_mib = bytes >> 20,
            "copy slot reuse active (JAXE_COPY_SLAB_REUSE=0 to disable)"
        );
        bytes
    })
}

static ZERO: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
static PLACED: AtomicU64 = AtomicU64::new(0);
static FALLBACK: AtomicU64 = AtomicU64::new(0);
static CLEARED: AtomicU64 = AtomicU64::new(0);
static RETRIED: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicU64 = AtomicU64::new(0);
static PADDING: AtomicU64 = AtomicU64::new(0);
static WAITING: AtomicBool = AtomicBool::new(false);
static DIRTY: Mutex<Vec<Tiles>> = Mutex::new(Vec::new());

/// Estimate PR #3758's smaller slots without narrowing a single live view.
/// A 4 KiB allowance precedes rounding. Savings exclude heap fragmentation
/// and the 64 KiB guard the proposal also leaves at each heap's end.
fn layout(len: u64) -> Option<(u64, u64)> {
    if len == 0 || len > LARGEST {
        return None;
    }
    let bytes = len.next_multiple_of(STEP);
    let page = 4 << 10;
    let padding = if len < STEP {
        bytes.saturating_sub((len + page).next_multiple_of(page))
    } else {
        0
    };
    Some((bytes, padding))
}

/// Caller retains the original allocation path on any refusal. Neither
/// alias-pool storage nor CPU-mapped GPU_UPLOAD buffers come through here.
pub(crate) fn buffer(kind: Kind, len: u64) -> Option<ID3D12Resource> {
    if !enabled() {
        return None;
    }
    let (bytes, padding) = layout(len)?;
    let result = place(crate::host::host()?, kind, bytes, padding);
    if result.is_none() && FALLBACK.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::warn!("copy slot placement unavailable, using existing allocation path");
    }
    result
}

struct Allocation {
    slot: Tiles,
    padding: u64,
}

fn place(host: &Host, kind: Kind, bytes: u64, padding: u64) -> Option<ID3D12Resource> {
    debug_assert!(KINDS.contains(&kind));
    // Reserve a dedicated, zero-initialized source before taking any slots.
    ZERO.get_or_init(|| host.uav_buffer(Pool::Copies, LARGEST))
        .as_ref()?;
    let slot = super::tiles(&host.device, kind, Pool::Copies, bytes)?;
    let resource = match kind {
        Kind::OwnedCopy => host.owned_title_buffer(bytes, Some((slot.heap(), slot.at())))?,
        Kind::UploadedCopy => host.uav_buffer_from(slot.heap(), slot.at(), bytes)?,
        _ => unreachable!(),
    };
    // Descriptors and lists can outlive Shadow. Track the resource itself.
    let notifier = resource.cast::<ID3DDestructionNotifier>().ok()?;
    let ptr = Box::into_raw(Box::new(Allocation { slot, padding }));
    // SAFETY: resource is still held here. On success the destruction
    // callback owns the box and runs exactly once at final release.
    if unsafe { notifier.RegisterDestructionCallback(Some(destroyed), ptr.cast()) }.is_err() {
        drop(notifier);
        drop(resource);
        // SAFETY: no callback was registered, and the slot was never used.
        unsafe { drop(Box::from_raw(ptr)) };
        return None;
    }
    LIVE.fetch_add(bytes, Ordering::Relaxed);
    PADDING.fetch_add(padding, Ordering::Relaxed);
    PLACED.fetch_add(1, Ordering::Relaxed);
    Some(resource)
}

unsafe extern "system" fn destroyed(ptr: *mut c_void) {
    // SAFETY: this is the unique allocation transferred in place().
    let Allocation { slot, padding } = *unsafe { Box::from_raw(ptr.cast::<Allocation>()) };
    LIVE.fetch_sub(slot.len, Ordering::Relaxed);
    PADDING.fetch_sub(padding, Ordering::Relaxed);
    // No device calls here, even if the submission has already landed.
    crate::host::retire(Retired(Some(slot)));
}

struct Retired(Option<Tiles>);

impl Drop for Retired {
    fn drop(&mut self) {
        if let Some(slot) = self.0.take() {
            enqueue(slot);
        }
    }
}

fn enqueue(slot: Tiles) {
    let mut dirty = DIRTY.lock().unwrap_or_else(|e| e.into_inner());
    dirty.push(slot);
    WAITING.store(true, Ordering::Release);
}

pub(crate) fn waiting() -> bool {
    WAITING.load(Ordering::Acquire)
}

/// A clear that has not been submitted still owns dirty memory. Dropping
/// this batch requeues the slots, even if closing the command list fails.
#[derive(Default)]
pub(crate) struct Clears(Vec<(ID3D12Resource, Tiles)>);

impl Clears {
    pub(crate) fn submitted(mut self) {
        CLEARED.fetch_add(self.0.len() as u64, Ordering::Relaxed);
        // Tuple fields drop in order. Release each temporary resource before
        // returning its range to the allocator.
        crate::host::retire_vec(std::mem::take(&mut self.0));
    }
}

impl Drop for Clears {
    fn drop(&mut self) {
        for (resource, slot) in self.0.drain(..) {
            drop(resource);
            RETRIED.fetch_add(1, Ordering::Relaxed);
            enqueue(slot);
        }
    }
}

pub(crate) fn record(host: &Host, list: &ID3D12GraphicsCommandList) -> Clears {
    let Some(Some(zero)) = ZERO.get() else {
        return Clears::default();
    };
    let slots = {
        let mut dirty = DIRTY.lock().unwrap_or_else(|e| e.into_inner());
        WAITING.store(false, Ordering::Release);
        std::mem::take(&mut *dirty)
    };
    let mut clears = Clears(Vec::with_capacity(slots.len()));
    for slot in slots {
        let Some(dst) = host.uav_buffer_from(slot.heap(), slot.at(), slot.len) else {
            // Still dirty. Never expose the previous owner's bytes.
            RETRIED.fetch_add(1, Ordering::Relaxed);
            enqueue(slot);
            continue;
        };
        // SAFETY: the previous resource and its submissions are gone. The
        // destination covers this whole reserved range, including padding.
        unsafe { list.CopyBufferRegion(&dst, 0, zero, 0, slot.len) };
        clears.0.push((dst, slot));
    }
    clears
}

fn usage() -> (u64, u64) {
    let (mut kept, mut taken) = (0, 0);
    {
        let pools = super::pools();
        for kind in KINDS {
            for h in pools[kind as usize].heaps.iter().flatten() {
                kept += h.size;
                taken += h.size - h.free_bytes;
            }
        }
    }
    (kept, taken)
}

// A fragmentation limit only, never a DXGI pressure gate. Existing holes
// remain usable. This is a soft bound because heap creation runs off-lock.
pub(super) fn may_expand(len: u64, heap: u64) -> bool {
    let (kept, _) = usage();
    kept + heap <= 2 * (LIVE.load(Ordering::Relaxed) + len) + (64 << 20)
}

pub(crate) fn log(copies: u64) {
    if !enabled() {
        return;
    }
    let (kept, taken) = usage();
    tracing::info!(
        copies_with_free_kib = (copies + kept - taken) >> 10,
        live_kib = LIVE.load(Ordering::Relaxed) >> 10,
        reserved_kib = taken >> 10,
        kept_kib = kept >> 10,
        potential_tight_savings_kib = PADDING.load(Ordering::Relaxed) >> 10,
        placed = PLACED.load(Ordering::Relaxed),
        clears = CLEARED.load(Ordering::Relaxed),
        clear_retries = RETRIED.load(Ordering::Relaxed),
        fallback = FALLBACK.load(Ordering::Relaxed),
        "copy slabs"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_MESSAGE_CALLBACK_FLAG_NONE, D3D12_MESSAGE_CATEGORY, D3D12_MESSAGE_ID,
        D3D12_MESSAGE_SEVERITY, D3D12_MESSAGE_SEVERITY_ERROR, ID3D12InfoQueue1,
    };

    // Host drains the message queue after each submission. Count errors at
    // their source so validation cannot pass just because the queue is empty.
    static ERRORS: AtomicU64 = AtomicU64::new(0);

    unsafe extern "system" fn message(
        _: D3D12_MESSAGE_CATEGORY,
        severity: D3D12_MESSAGE_SEVERITY,
        _: D3D12_MESSAGE_ID,
        _: windows::core::PCSTR,
        _: *mut c_void,
    ) {
        if severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
            ERRORS.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn validate(host: &Host) -> impl FnOnce() + '_ {
        let callback = std::env::var_os("JAXE_D3D12_DEBUG").map(|_| {
            let queue = host
                .device
                .cast::<ID3D12InfoQueue1>()
                .expect("D3D12 debug layer unavailable. Install Windows Graphics Tools");
            assert_eq!(host.log_messages(), None);
            let mut cookie = 0;
            // SAFETY: the callback only touches a static counter.
            unsafe {
                queue
                    .RegisterMessageCallback(
                        Some(message),
                        D3D12_MESSAGE_CALLBACK_FLAG_NONE,
                        std::ptr::null_mut(),
                        &mut cookie,
                    )
                    .unwrap();
            }
            eprintln!("D3D12 debug layer active, message callback registered");
            (queue, cookie)
        });
        move || {
            // SAFETY: the device is live, and this owns the registration.
            unsafe {
                host.device.GetDeviceRemovedReason().unwrap();
                if let Some((queue, cookie)) = callback {
                    queue.UnregisterMessageCallback(cookie).unwrap();
                    assert_eq!(host.log_messages(), None);
                    assert_eq!(ERRORS.load(Ordering::Relaxed), 0, "D3D12 validation errors");
                }
            }
        }
    }

    #[test]
    fn reuse_defaults_on_and_respects_opt_out() {
        assert!(reuse_enabled(None));
        assert!(reuse_enabled(Some("1")));
        for value in ["0", " off ", "FALSE", "no"] {
            assert!(!reuse_enabled(Some(value)));
        }
    }

    #[test]
    fn budget_uses_the_ten_gib_boundary_for_both_producers() {
        assert_eq!(size_for((10 << 30) - 1), 4 << 20);
        assert_eq!(size_for(10 << 30), 8 << 20);
        for kind in KINDS {
            assert!(kind.on_card());
            assert_ne!(kind, Kind::Card);
        }
        assert_ne!(KINDS[0], KINDS[1]);
    }

    #[test]
    fn slots_stay_on_64_kib_and_the_tight_estimate_keeps_view_room() {
        for size in [0, LARGEST + 1, u64::MAX] {
            assert_eq!(layout(size), None);
        }
        assert_eq!(layout(1), Some((STEP, 56 << 10)));
        assert_eq!(layout(4097), Some((STEP, 52 << 10)));
        assert_eq!(layout(60 << 10), Some((STEP, 0)));
        assert_eq!(layout(STEP + 1), Some((2 * STEP, 0)));
        assert_eq!(layout(LARGEST), Some((LARGEST, 0)));
        for len in 1..=STEP {
            let (width, saving) = layout(len).unwrap();
            assert_eq!(width, STEP);
            assert!(width - saving >= (len + 4096).min(STEP));
        }
    }

    fn copy(host: &Host, src: &ID3D12Resource, dst: &ID3D12Resource, bytes: u64) {
        let list = host.new_list().unwrap();
        list.note_gpu_work();
        // SAFETY: both resources cover bytes and live until execute returns.
        unsafe { list.list.CopyBufferRegion(dst, 0, src, 0, bytes) };
        list.close();
        host.execute(&[&list]);
    }

    fn check(back: &ID3D12Resource, bytes: u64, expected: u8) {
        let mut ptr = std::ptr::null_mut();
        // SAFETY: the synchronous submission finished writing the whole range.
        unsafe {
            back.Map(0, None, Some(&mut ptr)).unwrap();
            let data = std::slice::from_raw_parts(ptr.cast::<u8>(), bytes as usize);
            let mismatch = data.iter().position(|&b| b != expected);
            back.Unmap(0, None);
            assert_eq!(mismatch, None, "first byte different from {expected:#x}");
        }
    }

    /// Run once per setting in fresh processes. Deliberately pin one slot
    /// per 256 KiB heap, then replace the other three. This is a stress
    /// case for fragmentation, not a model of title lifetimes or FPS.
    #[test]
    #[ignore = "isolated D3D12 host with JAXE_PACK_COPIES=1, compare default reuse and opt-out"]
    fn fragmented_copies_on_device() {
        jaxe_core::logging::init();
        crate::cardmem::ask(Some(7 << 30));
        let host = crate::host::host().expect("D3D12");
        let finish = validate(host);
        assert!(crate::cardmem::pack_copies());
        let take = || {
            buffer(Kind::UploadedCopy, 4096)
                .or_else(|| {
                    crate::copyheaps::buffer(STEP, |heap, at| host.uav_buffer_from(heap, at, STEP))
                })
                .unwrap()
        };
        let footprint = || {
            let account = crate::hostmem::now();
            let (kept, taken) = usage();
            account.pools[Pool::Copies as usize][crate::hostmem::Place::Card as usize] + kept
                - taken
        };
        let before = footprint();
        let mut buffers: Vec<_> = (0..4096).map(|_| Some(take())).collect();
        let full = footprint() - before;
        let mut times = Vec::new();
        for batch in buffers.chunks_mut(128) {
            let start = std::time::Instant::now();
            for group in batch.chunks_exact_mut(4) {
                group[1..].fill(None);
            }
            let list = host.new_list().unwrap();
            list.close();
            host.execute(&[&list]);
            for slot in batch.iter_mut() {
                slot.get_or_insert_with(take);
            }
            times.push(start.elapsed());
        }
        times.sort_unstable();
        let end = footprint() - before;
        eprintln!(
            "{} reuse={} full={} MiB after={} MiB median batch={:?} max={:?}",
            host.adapter_name(),
            enabled(),
            full >> 20,
            end >> 20,
            times[16],
            times[31]
        );
        if enabled() {
            assert_eq!(PADDING.load(Ordering::Relaxed), 4096 * (56 << 10));
            assert_eq!(FALLBACK.load(Ordering::Relaxed), 0);
            assert_eq!(end, full);
        } else {
            assert_eq!(end - full, 3072 * STEP);
        }
        drop(buffers);
        finish();
    }

    #[test]
    #[ignore = "isolated D3D12 host with default copy slot reuse"]
    fn cleared_slots_on_device() {
        assert!(enabled());
        jaxe_core::logging::init();
        crate::cardmem::ask(Some(7 << 30));
        let host = crate::host::host().expect("D3D12");
        let finish = validate(host);
        eprintln!(
            "{}: {} MiB copy heaps",
            host.adapter_name(),
            capacity() >> 20
        );
        assert_eq!(capacity(), 4 << 20);
        let (upload, ptr) = host.upload_buffer(Pool::Upload, LARGEST).unwrap();
        let back = host.read_back_buffer(Pool::ReadBack, LARGEST).unwrap();
        // SAFETY: mapped for the entire upload, before submission.
        unsafe {
            std::ptr::write_bytes(ptr, 0xa5, LARGEST as usize);
            upload.Unmap(0, None);
        }
        for kind in KINDS {
            let take = |n| buffer(kind, n).expect("reusable slot");
            let first = take(LARGEST);
            let neighbour = take(LARGEST);
            // SAFETY: the resources are live at each address query.
            let address = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
            let original = address(&first);
            copy(host, &upload, &first, LARGEST);
            copy(host, &upload, &neighbour, LARGEST);
            copy(host, &first, &back, LARGEST);
            check(&back, LARGEST, 0xa5);

            let descriptor = first.clone();
            drop(first);
            let held = LIVE.load(Ordering::Relaxed);
            drop(descriptor);
            assert_eq!(held - LIVE.load(Ordering::Relaxed), LARGEST);
            assert!(waiting());
            // A recorded clear that never reaches a queue must be retried.
            let cancelled = host.new_list().unwrap();
            let clears = record(host, &cancelled.list);
            assert!(!waiting());
            cancelled.close();
            drop(cancelled);
            drop(clears);
            assert!(waiting());
            let other = take(STEP);
            assert_ne!(address(&other), original, "dirty range exposed");
            copy(host, &neighbour, &back, LARGEST);
            assert!(!waiting());
            check(&back, LARGEST, 0xa5);
            let a = take(STEP);
            let b = take(LARGEST - STEP);
            assert_eq!(address(&a), original);
            assert_eq!(address(&b), original + STEP);
            for (resource, bytes) in [(&a, STEP), (&b, LARGEST - STEP)] {
                copy(host, resource, &back, bytes);
                check(&back, bytes, 0);
            }
            drop((a, b));
            copy(host, &neighbour, &back, LARGEST);
            check(&back, LARGEST, 0xa5);
            assert_eq!(address(&take(LARGEST)), original, "holes did not join");
        }
        copy(host, &upload, &back, LARGEST);
        assert_eq!(LIVE.load(Ordering::Relaxed), 0);
        assert_eq!(FALLBACK.load(Ordering::Relaxed), 0);
        assert_eq!(RETRIED.load(Ordering::Relaxed), KINDS.len() as u64);
        assert!(!waiting());
        finish();
    }
}
