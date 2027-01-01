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
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAGS,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::core::Interface;

const LARGEST: u64 = 1 << 20;
const PRODUCERS: [Kind; 2] = [Kind::OwnedCopy, Kind::UploadedCopy];
const KINDS: [Kind; 4] = [
    Kind::OwnedCopy,
    Kind::UploadedCopy,
    Kind::TightOwned,
    Kind::TightUploaded,
];
pub(super) const PAGE: u64 = 4096;

// Agility SDK d3d12.h. The pinned Windows bindings predate both names.
// Placement and the heap-end guard follow SlickAmogus, skuza-oss/vodka
// #3758 (f953df9 and d09e898, GPL-3.0-or-later).
const TIGHT_ALIGNMENT: D3D12_FEATURE = D3D12_FEATURE(54);
const USE_TIGHT_ALIGNMENT: D3D12_RESOURCE_FLAGS = D3D12_RESOURCE_FLAGS(0x400);

pub(crate) fn flags(tight: bool) -> D3D12_RESOURCE_FLAGS {
    if tight {
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | USE_TIGHT_ALIGNMENT
    } else {
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
    }
}

fn fits_page(width: u64, alignment: u64, bytes: u64) -> bool {
    alignment != 0 && PAGE.is_multiple_of(alignment) && bytes == width
}

fn supports_pages(host: &Host) -> bool {
    let mut tier = 0u32;
    // SAFETY: D3D12_FEATURE_DATA_TIGHT_ALIGNMENT contains one 32-bit tier.
    let result = unsafe {
        host.device
            .CheckFeatureSupport(TIGHT_ALIGNMENT, (&raw mut tier).cast(), 4)
    };
    if result.is_err() || tier < 1 {
        return false;
    }
    // Some devices still round allocations up. Check the actual UAV layout
    // of every width used by both the original resource and its clear.
    (PAGE..STEP).step_by(PAGE as usize).all(|width| {
        let desc = crate::host::placed_uav_desc(width, flags(true));
        // SAFETY: the live device supports the flag and the slice is valid.
        let info = unsafe { host.device.GetResourceAllocationInfo(0, &[desc]) };
        fits_page(width, info.Alignment, info.SizeInBytes)
    })
}

fn tight(host: &Host) -> bool {
    static TIGHT: OnceLock<bool> = OnceLock::new();
    *TIGHT.get_or_init(|| {
        let requested = reuse_enabled(std::env::var("JAXE_COPY_TIGHT").ok().as_deref());
        let active = requested && supports_pages(host);
        tracing::info!(requested, active, "tight copy placement (JAXE_COPY_TIGHT)");
        active
    })
}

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
static SAVED: AtomicU64 = AtomicU64::new(0);
static TIGHT_RETRIES: AtomicU64 = AtomicU64::new(0);
static PADDED_ROOTS: AtomicU64 = AtomicU64::new(0);
static WAITING: AtomicBool = AtomicBool::new(false);
static DIRTY: Mutex<Vec<Tiles>> = Mutex::new(Vec::new());

/// Keep a page beyond the title range for view rounding. Never grow a
/// copy beyond its original 64 KiB multiple.
fn layout(len: u64) -> Option<(u64, u64)> {
    if len == 0 || len > LARGEST {
        return None;
    }
    let bytes = len.next_multiple_of(STEP);
    let padding = if len < STEP {
        bytes.saturating_sub((len + PAGE).next_multiple_of(PAGE))
    } else {
        0
    };
    Some((bytes, padding))
}

/// Alias pools and CPU-mapped GPU_UPLOAD buffers retain their own paths.
pub(crate) fn buffer(kind: Kind, len: u64) -> Option<ID3D12Resource> {
    if !enabled() {
        return None;
    }
    debug_assert!(PRODUCERS.contains(&kind));
    let (bytes, padding) = layout(len)?;
    let host = crate::host::host()?;
    // Reserve a dedicated, zero-initialized source before taking any slots.
    ZERO.get_or_init(|| host.uav_buffer(Pool::Copies, LARGEST))
        .as_ref()?;
    if padding > 0 && tight(host) {
        let pages = match kind {
            Kind::OwnedCopy => Kind::TightOwned,
            Kind::UploadedCopy => Kind::TightUploaded,
            _ => unreachable!(),
        };
        if let Some(resource) = place(host, pages, Pool::Copies, bytes - padding, padding) {
            return Some(resource);
        }
        if TIGHT_RETRIES.fetch_add(1, Ordering::Relaxed) == 0 {
            tracing::warn!("tight copy placement failed, retrying on 64 KiB");
        }
    }
    let result = place(host, kind, Pool::Copies, bytes, padding);
    if result.is_none() && FALLBACK.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::warn!("copy slot placement unavailable, using existing allocation path");
    }
    result
}

/// Whether what each list keeps for its indirect work (the budget, the
/// clamped arguments) is packed: only on the NVIDIA 4 GB trial, `JAXE_LIST_TIGHT=1`
/// or `0` selects it there. Some 770 lists hold them for the whole run, and a
/// committed or ordinary placed buffer takes 64 KiB for a budget of 256
/// bytes. Placing the budget is koolaid's small-buffers-placed (by way of
/// Nerr/larp-nerr #1, GPL-3.0-or-later: making each one committed held
/// frames up), its 4 KiB page is ours.
pub(crate) fn lists_packed(host: &Host) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = jaxe_shader::native::nvidia_4gb()
            && reuse_enabled(std::env::var("JAXE_LIST_TIGHT").ok().as_deref())
            && enabled() && tight(host);
        tracing::info!(on, "lists' indirect budgets and arguments on 4 KiB pages (JAXE_LIST_TIGHT)");
        on
    })
}

/// A buffer of `len` bytes that shaders write and one list keeps
/// ([`lists_packed`]); `None`: not packed or not under 64 KiB, the caller
/// makes it as before.
pub(crate) fn list_buffer(host: &Host, len: u64) -> Option<ID3D12Resource> {
    let bytes = len.max(1).checked_next_multiple_of(PAGE)?;
    if bytes >= STEP || !lists_packed(host) {
        return None;
    }
    // What a piece given back is cleared from ([`record`]).
    ZERO.get_or_init(|| host.uav_buffer(Pool::Copies, LARGEST))
        .as_ref()?;
    place(host, Kind::TightUploaded, Pool::Bind, bytes, STEP - bytes)
}

/// Keep the old 64 KiB zero extension for unbounded root CBVs/SRVs.
/// Only the prefix is ever written, and no shader can write this scratch.
/// The high water mark must survive a cancelled recording: the previous
/// contents can still be there even after a shorter copy was recorded.
pub(crate) struct Root {
    pub(crate) buffer: ID3D12Resource,
    written: u64,
}

const MAX_ROOTS: usize = (8 << 20) / STEP as usize;
static ROOTS: Mutex<Vec<Root>> = Mutex::new(Vec::new());
static ROOT_MISSES: AtomicU64 = AtomicU64::new(0);

impl Root {
    pub(crate) fn take() -> Option<Self> {
        PADDED_ROOTS.fetch_add(1, Ordering::Relaxed);
        if let Some(root) = ROOTS.lock().unwrap_or_else(|e| e.into_inner()).pop() {
            return Some(root);
        }
        ROOT_MISSES.fetch_add(1, Ordering::Relaxed);
        let buffer = buffer(Kind::UploadedCopy, STEP)
            .or_else(|| crate::host::host()?.uav_buffer(Pool::Bind, STEP))?;
        Some(Self { buffer, written: 0 })
    }

    /// The caller overwrites the prefix and transitions for shader reads.
    pub(crate) fn clear_tail(&mut self, list: &ID3D12GraphicsCommandList, bytes: u64) {
        debug_assert!(bytes <= STEP);
        if self.written > bytes {
            let zero = ZERO.get().and_then(Option::as_ref).expect("live copy pool");
            // SAFETY: this list exclusively owns the retired buffer. Both
            // ranges fit in STEP and the destination is already COPY_DEST.
            unsafe { list.CopyBufferRegion(&self.buffer, bytes, zero, 0, self.written - bytes) };
        }
        self.written = self.written.max(bytes);
    }

    /// Only called at list reset, after every submission has completed.
    /// Drop any excess outside the lock via normal copy slot retirement.
    pub(crate) fn recycle(roots: &mut Vec<Self>) {
        if roots.is_empty() {
            return;
        }
        let mut spare = ROOTS.lock().unwrap_or_else(|e| e.into_inner());
        let count = roots.len().min(MAX_ROOTS - spare.len());
        spare.extend(roots.drain(roots.len() - count..));
        drop(spare);
        roots.clear();
    }
}

struct Allocation {
    slot: Tiles,
    padding: u64,
}

fn place(host: &Host, kind: Kind, pool: Pool, bytes: u64, padding: u64) -> Option<ID3D12Resource> {
    let slot = super::tiles(&host.device, kind, pool, bytes)?;
    let resource = match kind {
        Kind::OwnedCopy | Kind::TightOwned => {
            host.owned_title_buffer_as(bytes, Some((slot.heap(), slot.at())), kind.tight())?
        }
        Kind::UploadedCopy | Kind::TightUploaded => {
            host.uav_buffer_from_as(slot.heap(), slot.at(), bytes, kind.tight())?
        }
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
    padding_counter(kind).fetch_add(padding, Ordering::Relaxed);
    PLACED.fetch_add(1, Ordering::Relaxed);
    Some(resource)
}

fn padding_counter(kind: Kind) -> &'static AtomicU64 {
    if kind.tight() { &SAVED } else { &PADDING }
}

unsafe extern "system" fn destroyed(ptr: *mut c_void) {
    // SAFETY: this is the unique allocation transferred in place().
    let Allocation { slot, padding } = *unsafe { Box::from_raw(ptr.cast::<Allocation>()) };
    LIVE.fetch_sub(slot.len, Ordering::Relaxed);
    padding_counter(slot.kind).fetch_sub(padding, Ordering::Relaxed);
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
        let Some(dst) =
            host.uav_buffer_from_as(slot.heap(), slot.at(), slot.len, slot.kind.tight())
        else {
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
                taken += h.usable - h.free_bytes;
            }
        }
    }
    (kept, taken)
}

// The sampled baseline must exclude requests still inside CreateHeap.
// The reservation covers both those requests and every retained heap.
#[derive(Default)]
struct Capacity {
    reserved: AtomicU64,
    published: AtomicU64,
}

static CAPACITY: Capacity = Capacity {
    reserved: AtomicU64::new(0),
    published: AtomicU64::new(0),
};

pub(crate) fn published() -> u64 {
    CAPACITY.published.load(Ordering::Acquire)
}

pub(crate) fn reserved() -> u64 {
    CAPACITY.reserved.load(Ordering::Acquire)
}

pub(super) struct Reservation {
    bytes: u64,
    published: bool,
}

impl Reservation {
    pub(super) fn publish(&mut self) {
        debug_assert!(!self.published);
        self.published = true;
        CAPACITY.published.fetch_add(self.bytes, Ordering::Release);
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if self.published {
            CAPACITY.published.fetch_sub(self.bytes, Ordering::Release);
        }
        CAPACITY.reserved.fetch_sub(self.bytes, Ordering::Release);
    }
}

// Limit fragmentation without denying a reusable hole under DXGI pressure.
// No card-memory lock or pool scan from the allocation lock.
fn book(counter: &AtomicU64, live: u64, len: u64, heap: u64) -> bool {
    let limit = live
        .saturating_add(len)
        .saturating_mul(2)
        .saturating_add(64 << 20);
    counter
        .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |current| {
            current.checked_add(heap).filter(|&next| next <= limit)
        })
        .is_ok()
}

pub(super) fn reserve(len: u64, bytes: u64) -> Option<Reservation> {
    if !book(&CAPACITY.reserved, LIVE.load(Ordering::Relaxed), len, bytes) {
        return None;
    }
    Some(Reservation {
        bytes,
        published: false,
    })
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
        tight_saved_kib = SAVED.load(Ordering::Relaxed) >> 10,
        tight_retries = TIGHT_RETRIES.load(Ordering::Relaxed),
        padded_roots = PADDED_ROOTS.load(Ordering::Relaxed),
        root_misses = ROOT_MISSES.load(Ordering::Relaxed),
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
    fn tight_slots_keep_view_room_and_never_grow() {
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

    #[test]
    fn only_exact_allocations_with_compatible_alignment_fit() {
        for alignment in [1, 8, 128, PAGE] {
            assert!(fits_page(2 * PAGE, alignment, 2 * PAGE));
        }
        for alignment in [0, 3, 4095, STEP, u64::MAX] {
            assert!(!fits_page(PAGE, alignment, PAGE));
        }
        for bytes in [0, PAGE - 1, STEP, u64::MAX] {
            assert!(!fits_page(PAGE, 8, bytes));
        }
    }

    #[test]
    fn concurrent_creators_cannot_overbook_the_last_heap() {
        let bytes = 4 << 20;
        let counter = AtomicU64::new((64 << 20) - bytes);
        let barrier = std::sync::Barrier::new(8);
        let winners = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        book(&counter, 0, PAGE, bytes)
                    })
                })
                .collect();
            workers
                .into_iter()
                .filter_map(|w| w.join().unwrap().then_some(()))
                .count()
        });
        assert_eq!(winners, 1);
        assert_eq!(counter.load(Ordering::Relaxed), 64 << 20);
        assert!(!book(&counter, 0, PAGE, u64::MAX));
    }

    #[test]
    fn failed_growth_and_deferred_release_return_the_reservation() {
        let bytes = 4 << 20;
        let before = (reserved(), published());
        let request = reserve(PAGE, bytes).unwrap();
        assert_eq!((reserved(), published()), (before.0 + bytes, before.1));
        drop(request);
        assert_eq!((reserved(), published()), before);
        let mut kept = reserve(PAGE, bytes).unwrap();
        kept.publish();
        assert_eq!(
            (reserved(), published()),
            (before.0 + bytes, before.1 + bytes)
        );
        drop(kept);
        assert_eq!((reserved(), published()), before);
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

    #[test]
    #[ignore = "isolated D3D12 host, run with both the OS runtime and Agility SDK"]
    fn page_neighbours_on_device() {
        jaxe_core::logging::init();
        crate::cardmem::ask(Some(7 << 30));
        let host = crate::host::host().expect("D3D12");
        let finish = validate(host);
        let pages = tight(host);
        eprintln!("{} tight={pages}", host.adapter_name());
        let (upload, ptr) = host.upload_buffer(Pool::Upload, STEP).unwrap();
        let back = host.read_back_buffer(Pool::ReadBack, STEP).unwrap();
        // SAFETY: fill the whole mapped source before recording copies.
        unsafe {
            std::ptr::write_bytes(ptr, 0x7b, STEP as usize);
            upload.Unmap(0, None);
        }
        for kind in PRODUCERS {
            let widths = (1..=15).map(|n| n * PAGE);
            let take = |n| buffer(kind, n).unwrap();
            let mut resources = Vec::new();
            for len in widths {
                let r = take(len);
                let width = if pages { len + PAGE } else { STEP };
                // SAFETY: inspect the just-created, live placed resource.
                let desc = unsafe { r.GetDesc() };
                assert_eq!(desc.Width, width);
                assert_eq!(desc.Flags, flags(width < STEP));
                copy(host, &upload, &r, width);
                resources.push((Some(r), width));
            }
            // Drop every other slot, retaining the alternating live canaries.
            for (r, _) in resources.iter_mut().step_by(2) {
                drop(r.take());
            }
            copy(host, &upload, &back, PAGE);
            for (index, (r, width)) in resources.iter_mut().enumerate() {
                let resource = r.get_or_insert_with(|| take((index as u64 + 1) * PAGE));
                copy(host, resource, &back, *width);
                check(&back, *width, if index % 2 == 0 { 0 } else { 0x7b });
            }
        }
        copy(host, &upload, &back, STEP);
        // The fence covers the copy. The release worker may still own the
        // cleared placements after that fence completes.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while usage().1 != 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(usage().1, 0);
        assert_eq!(SAVED.load(Ordering::Relaxed), 0);
        assert_eq!(TIGHT_RETRIES.load(Ordering::Relaxed), 0);
        assert_eq!(FALLBACK.load(Ordering::Relaxed), 0);
        assert_eq!(RETRIED.load(Ordering::Relaxed), 0);
        assert_eq!(published(), reserved());
        super::super::trim_empty(u64::MAX, Some(0), false);
        assert_eq!((published(), reserved()), (0, 0));
        finish();
    }

    #[test]
    #[ignore = "isolated D3D12 host, synthetic NVIDIA 4 GB selection"]
    fn list_buffers_follow_alignment_support_and_keep_the_large_fallback() {
        let host = crate::host::host().expect("D3D12");
        jaxe_shader::native::set_nvidia_4gb(true);
        assert!(list_buffer(host, STEP).is_none());
        assert!(list_buffer(host, u64::MAX).is_none());
        let packed = lists_packed(host);
        for (request, width) in [(256, PAGE), (PAGE + 1, 2 * PAGE)] {
            let buffer = list_buffer(host, request);
            assert_eq!(buffer.is_some(), packed);
            if let Some(buffer) = buffer {
                // SAFETY: the test holds the resource for the query.
                assert_eq!(unsafe { buffer.GetDesc() }.Width, width);
            }
        }
        eprintln!("4 KiB list buffer placement active: {packed}");
    }

    #[test]
    #[ignore = "isolated D3D12 host with tight alignment"]
    fn padded_views_on_device() {
        jaxe_core::logging::init();
        let host = crate::host::host().expect("D3D12");
        let finish = validate(host);
        assert!(tight(host), "run with the Agility SDK and a tier 1 device");
        let start = 0x100000;
        let len = PAGE + 3;
        let shadow = crate::shadow::Shadow::owned_for_test(start, len);
        assert_eq!(shadow.room(start), 3 * PAGE);
        assert!(shadow.needs_padded_root(start, 0));
        assert!(shadow.needs_padded_root(start + 1, 3 * PAGE));
        assert!(!shadow.needs_padded_root(start + 1, 3 * PAGE - 1));
        let (upload, ptr) = host.upload_buffer(Pool::Upload, STEP).unwrap();
        let back = host.read_back_buffer(Pool::ReadBack, STEP).unwrap();
        // SAFETY: the upload is mapped for STEP bytes, before submission.
        unsafe {
            std::ptr::write_bytes(ptr, 0x93, STEP as usize);
            upload.Unmap(0, None);
        }
        // Poison even the source's padding. Both guarded views must copy
        // only title bytes and keep all remaining bytes zero.
        copy(host, &upload, &shadow.buffer, shadow.room(start));
        for srv in [true, false] {
            let list = host.new_list().unwrap();
            let address = list.padded_root(&shadow, start + 13, srv).unwrap();
            let dst = list.padded_buffer_for_test();
            list.close();
            host.execute(&[&list]);
            let bias = if srv { 13 } else { 0 };
            // SAFETY: the padded allocation is held until readback.
            assert_eq!(address, unsafe { dst.GetGPUVirtualAddress() } + bias);
            copy(host, &dst, &back, STEP);
            let mut mapped = std::ptr::null_mut();
            // SAFETY: synchronous copy has completed, read only mapped bytes.
            unsafe {
                back.Map(0, None, Some(&mut mapped)).unwrap();
                let bytes = std::slice::from_raw_parts(mapped.cast::<u8>(), STEP as usize);
                let (data, padding) = bytes.split_at((len - 13 + bias) as usize);
                let valid = data.iter().all(|&b| b == 0x93) && padding.iter().all(|&b| b == 0);
                back.Unmap(0, None);
                assert!(valid);
            }
            drop(dst);
            list.release();
            if srv {
                // A cancelled, shorter recording must not forget the end
                // of the data written by the preceding, completed list.
                let cancelled = host.new_list().unwrap();
                cancelled.padded_root(&shadow, start + 1024, false).unwrap();
                cancelled.close();
                cancelled.release();
            }
        }
        assert_eq!(ROOT_MISSES.load(Ordering::Relaxed), 1);
        finish();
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
            let padding = if tight(host) { &SAVED } else { &PADDING };
            assert_eq!(padding.load(Ordering::Relaxed), 4096 * (56 << 10));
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
        for kind in PRODUCERS {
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
        assert_eq!(RETRIED.load(Ordering::Relaxed), PRODUCERS.len() as u64);
        assert!(!waiting());
        finish();
    }
}
