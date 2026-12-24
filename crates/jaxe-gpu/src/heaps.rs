//! Host buffers cut from heaps of ours, for the buffers a frame makes and
//! lets go.
//!
//! A committed buffer is an allocation of the graphics kernel's on
//! Microsoft's runtime (`crate::made`): made and freed every frame by the
//! hundred, they keep the card at paging work. A placed buffer is a piece of
//! a heap that stays: making one maps nothing, and letting it go gives its
//! piece back for the next. vkd3d-proton cuts its buffers so by itself.
//!
//! Pieces use 64 KiB placement except for the dedicated tight copy pools.
//! A normal piece is given back when the host destroys the buffer, by a
//! private-data object of the buffer's that the host releases then (as
//! `crate::host`'s `Gone`). The layer lets a buffer go only once the
//! submissions that name it have finished (`crate::host::retire`, a list's
//! reset), so a piece is never taken again while the card may use it.
//!
//! What a piece holds when it is taken again is what the buffer before it
//! held: a committed buffer starts zeroed, a placed one does not. So only
//! buffers whose taker writes every byte it reads later are cut here: upload
//! memory the CPU fills, read-back buffers a copy fills, ray tracing's
//! structures, scratch, decoded inputs, instance arrays and compacted sizes
//! (zeroed by their maker), and a list's indirect arguments. Host copies of
//! title memory can read unwritten padding. Only the dedicated pools in
//! [`copies`] accept those, with a clear before a range becomes free again.
//!
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory
//! that tiles of a reserved buffer are mapped to, ray tracing's structure
//! memory and positions' pool (`crate::sparse`), whose takers write every
//! byte before it is read too.
//!
//! **Heaps go back.** A piece is taken from the fullest heap that has room
//! for it, so that pieces gather in few heaps and the others empty. A heap
//! with every piece free is released, but for one spare of each kind kept
//! empty for the next buffers: made and let go every frame, they would
//! otherwise make and release a heap at the boundary, also while the card's
//! use is past the layer's target, where it stays on a small card. So
//! memory the reserved buffers give back is the card's again, but for one
//! heap for up to a minute. Low system RAM shortens the wait for RAM-backed heaps
//! (idle spare release ported from a fork of this layer, GPL-3.0-or-later).
//! A heap's number stays its own while it lives (pieces name it); a released
//! one's number is taken by the next heap made. Releasing is safe once every
//! piece is free: a buffer's piece is given back when the host destroys the
//! buffer, and a [`Tiles`] only once no tile is mapped to it and no
//! submission may use it.
//!
//! **The lock.** `POOLS` protects the table of heaps and their free pieces.
//! The driver call that makes a heap is made with no lock held; the heap is
//! installed under the lock afterwards, its number looked for again there
//! ([`take`]). A heap is released after the lock is let go ([`put_back`]).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

pub(crate) mod copies;

/// A heap's size, and the largest buffer cut from one (larger ones are
/// committed, as before).
const HEAP: u64 = 128 << 20;
const MOST: u64 = 32 << 20;
/// What a buffer is placed on (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;
/// Fixed-tile heap size for [`Kind::CardTilesFixed`] when compact heaps are
/// enabled: isolates immovable RT structure/position sparse tiles (64 KiB and
/// 1 MiB) from transient frame buffer heaps so `Kind::Card` heaps can empty
/// (upstream PR #5692 via victory-bogdy V2.4 `vb-engine` `heaps.rs`,
/// GPL-3.0-or-later).
const FIXED_TILE_HEAP: u64 = 4 << 20;

/// `JAXE_COMPACT_HEAPS=1` (off by default): reduces pure unused heap slack on
/// the card without altering any rendered asset by combining:
/// 1. `heaps.rs`: 4 MiB [`Kind::CardTilesFixed`] heaps for RT sparse tiles and
///    32 MiB `Kind::Card` buffer heaps (keeping `MOST = 32 MiB`);
/// 2. `texheap.rs` + `d3d12ma/shim.cpp`: 5 size-segregated texture pools with a
///    32 MiB top block (8 / 16 / 16 / 32 / 32 MiB) instead of 3 x 64 MiB pools.
///
/// Granular overrides `JAXE_CARD_HEAP_MB=32|64|128` and
/// `JAXE_TEX_BLOCK_MB=8..256` also opt in independently. With all unset,
/// behaviour is byte-identical to upstream. Ported from victory-bogdy V2.4
/// (`vb-engine` `heaps.rs`, `texheap.rs`, `d3d12ma/shim.cpp`, GPL-3.0-or-later).
pub(crate) fn compact_heaps() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_COMPACT_HEAPS").is_ok_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "on" | "true" | "yes"
            )
        });
        if on {
            tracing::info!(
                "heaps: compact card buffer heaps (32 MiB + 4 MiB fixed tiles) and 32 MiB size-segregated texture pools (JAXE_COMPACT_HEAPS=1)"
            );
        }
        on
    })
}

fn card_heap_override(raw: &str) -> Option<u64> {
    match raw.trim() {
        "32" => Some(32 << 20),
        "64" => Some(64 << 20),
        "128" => Some(128 << 20),
        _ => None,
    }
}

fn configured_card_heap() -> Option<u64> {
    static CARD: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *CARD.get_or_init(|| {
        let raw = std::env::var("JAXE_CARD_HEAP_MB").ok()?;
        let size = card_heap_override(&raw);
        if let Some(bytes) = size {
            tracing::info!(
                "heaps: card buffer heap override: {} MiB (JAXE_CARD_HEAP_MB)",
                bytes >> 20
            );
        } else {
            tracing::warn!("JAXE_CARD_HEAP_MB expects 32, 64 or 128; ignoring");
        }
        size
    })
}

fn selected_heap_size(kind: Kind, compact: bool, card_override: Option<u64>) -> u64 {
    match kind {
        Kind::CardTilesFixed => FIXED_TILE_HEAP,
        Kind::OwnedCopy | Kind::UploadedCopy | Kind::TightOwned | Kind::TightUploaded => copies::capacity(),
        Kind::Card => card_override.unwrap_or(if compact { 32 << 20 } else { HEAP }),
        Kind::Upload | Kind::ReadBack | Kind::Shared => HEAP,
    }
}

fn heap_size_of(kind: Kind) -> u64 {
    selected_heap_size(kind, compact_heaps(), configured_card_heap())
}

fn tile_kind(
    kind: Kind,
    pool: crate::hostmem::Pool,
    len: u64,
    compact: bool,
    has_card_override: bool,
) -> Kind {
    if (compact || has_card_override)
        && kind == Kind::Card
        && matches!(pool, crate::hostmem::Pool::RayTracing)
        && len <= FIXED_TILE_HEAP
    {
        Kind::CardTilesFixed
    } else {
        kind
    }
}

fn is_card_kind(kind: usize) -> bool {
    kind == Kind::Card as usize
        || kind == Kind::CardTilesFixed as usize
        || kind == Kind::OwnedCopy as usize
        || kind == Kind::UploadedCopy as usize
        || kind == Kind::TightOwned as usize
        || kind == Kind::TightUploaded as usize
}

/// Where a buffer's memory is and how it is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// The card's memory; shaders may write it.
    Card = 0,
    /// Upload memory, mapped for writing.
    Upload = 1,
    /// Read-back memory.
    ReadBack = 2,
    /// System memory the CPU maps (write-back) and shaders read and write
    /// (`Host::shared_buffer`'s).
    Shared = 3,
    /// Card memory for immovable [`Tiles`] (RT structures and positions pool)
    /// in [`FIXED_TILE_HEAP`] heaps when compact heaps are enabled.
    CardTilesFixed = 4,
    /// Keep long-lived GPU-owned copies apart from uploaded buffer objects.
    OwnedCopy = 5,
    UploadedCopy = 6,
    /// Separate page pools keep every ordinary allocation on 64 KiB.
    TightOwned = 7,
    TightUploaded = 8,
}

const KINDS: usize = 9;

impl Kind {
    fn tight(self) -> bool {
        matches!(self, Kind::TightOwned | Kind::TightUploaded)
    }

    fn copy_pool(self) -> bool {
        matches!(self, Kind::OwnedCopy | Kind::UploadedCopy) || self.tight()
    }

    /// Whether its heaps are in the card's own memory.
    fn on_card(self) -> bool {
        is_card_kind(self as usize)
    }

    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        if self.on_card() {
            crate::hostmem::Place::Card
        } else {
            crate::hostmem::Place::Pc
        }
    }
}

struct Heap {
    heap: ID3D12Heap,
    /// This heap's capacity in bytes ([`heap_size_of`] its kind).
    size: u64,
    /// Free pieces: offset to length, none touching another.
    free: BTreeMap<u64, u64>,
    /// Their bytes.
    free_bytes: u64,
    /// Excludes the guard at the end of a tight copy heap.
    usable: u64,
    /// Follows the heap through deferred release, including driver teardown.
    reservation: Option<copies::Reservation>,
}

impl Heap {
    fn empty(&self) -> bool {
        self.free_bytes == self.usable
    }
}

#[derive(Default)]
struct Pool {
    /// By number; `None`: released, the number free for the next heap made.
    heaps: Vec<Option<Heap>>,
    /// Said once: no more heaps of this kind can be made.
    refused: bool,
    /// The one empty spare heap and the timestamp (`now_ms`) when its final piece was returned.
    spare: Option<(usize, u64)>,
}
// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Pool {}

static POOLS: Mutex<[Pool; KINDS]> = Mutex::new(
    [const {
        Pool {
            heaps: Vec::new(),
            refused: false,
            spare: None,
        }
    }; KINDS],
);

/// Buffers placed, buffers given back, pieces lost (a buffer that took no
/// private data), heaps released.
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn pools() -> std::sync::MutexGuard<'static, [Pool; KINDS]> {
    POOLS.lock().unwrap_or_else(|e| e.into_inner())
}

impl Pool {
    /// Prefer the fullest suitable heap, then the first contiguous hole in it.
    fn try_take(&mut self, len: u64) -> Option<(ID3D12Heap, usize, u64)> {
        let mut best = None;
        let mut least = u64::MAX;
        for (i, entry) in self.heaps.iter().enumerate() {
            let Some(h) = entry else { continue };
            if h.free_bytes < len || h.free_bytes >= least {
                continue;
            }
            if let Some((&at, &n)) = h.free.iter().find(|&(_, &n)| n >= len) {
                best = Some((i, at, n));
                least = h.free_bytes;
                if least == len {
                    break;
                }
            }
        }
        let (i, at, n) = best?;
        let h = self.heaps[i].as_mut()?;
        h.free.remove(&at);
        if n > len {
            h.free.insert(at + len, n - len);
        }
        h.free_bytes -= len;
        if self.spare.is_some_and(|(slot, _)| slot == i) {
            self.spare = None;
        }
        Some((h.heap.clone(), i, at))
    }
}

/// Reserve copy capacity before calling the driver with POOLS unlocked.
/// A concurrent take or return can open a hole while creation is in flight.
#[track_caller]
fn take(device: &ID3D12Device, kind: Kind, len: u64) -> Option<(ID3D12Heap, usize, u64)> {
    let copy_heap = kind.copy_pool();
    // The first budget lookup can acquire the card memory lock.
    let heap_bytes = heap_size_of(kind);
    let usable = heap_bytes - if kind.tight() { STEP } else { 0 };
    if len > usable {
        return None;
    }
    let reservation = {
        let mut pools = pools();
        let pool = &mut pools[kind as usize];
        if let Some(piece) = pool.try_take(len) {
            return Some(piece);
        }
        if pool.refused {
            return None;
        }
        if copy_heap {
            Some(copies::reserve(len, heap_bytes)?)
        } else {
            None
        }
    };
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: heap_bytes,
        Properties: match kind {
            Kind::Card | Kind::CardTilesFixed | Kind::OwnedCopy | Kind::UploadedCopy
            | Kind::TightOwned | Kind::TightUploaded => {
                D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                }
            }
            Kind::Upload => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_UPLOAD,
                ..Default::default()
            },
            Kind::ReadBack => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_READBACK,
                ..Default::default()
            },
            Kind::Shared => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = unsafe { device.CreateHeap(&desc, &mut heap) };
    let Some(heap) = made.ok().and(heap) else {
        let mut pools = pools();
        let pool = &mut pools[kind as usize];
        if copy_heap && let Some(piece) = pool.try_take(len) {
            return Some(piece);
        }
        if !pool.refused {
            pool.refused = true;
            tracing::warn!(
                kind = kind as usize,
                "no heap for placed buffers: buffers of this kind are committed from now on"
            );
        }
        return None;
    };
    crate::made::at("heap of placed buffers", heap_bytes);
    crate::hostmem::heap_of_pieces(kind.place(), heap_bytes);
    crate::residency::set_heap(
        device,
        &heap,
        if copy_heap {
            crate::residency::Priority::Elevated
        } else if kind.on_card() {
            crate::residency::Priority::Critical
        } else {
            crate::residency::Priority::Low
        },
    );
    crate::host::name(&heap, || "a heap of placed buffers".into());
    let mut free = BTreeMap::new();
    if usable > len {
        free.insert(len, usable - len);
    }
    let mut made = Heap {
        heap: heap.clone(),
        size: heap_bytes,
        free,
        free_bytes: usable - len,
        usable,
        reservation,
    };
    let mut pools = pools();
    let pool = &mut pools[kind as usize];
    if let Some(book) = &mut made.reservation {
        if let Some(piece) = pool.try_take(len) {
            drop(pools);
            drop(heap);
            release(kind as usize, made);
            return Some(piece);
        }
        book.publish();
    }
    let number = match pool.heaps.iter().position(Option::is_none) {
        Some(i) => {
            RECREATED.fetch_add(1, Ordering::Relaxed);
            pool.heaps[i] = Some(made);
            i
        }
        None => {
            pool.heaps.push(Some(made));
            pool.heaps.len() - 1
        }
    };
    Some((heap, number, 0))
}

/// Gives a placed buffer's piece back ([`put_back`]), counted.
fn give(kind: usize, heap: usize, at: u64, len: u64) {
    put_back(kind, heap, at, len);
    COUNT[1].fetch_add(1, Ordering::Relaxed);
}

/// A piece free again: joined with the free pieces beside it. A heap it
/// leaves empty is released unless it is its kind's spare (module comment,
/// "Heaps go back").
fn put_back(kind: usize, heap: usize, mut at: u64, mut len: u64) {
    let released = {
        let mut pools = pools();
        let pool = &mut pools[kind];
        let Some(Some(h)) = pool.heaps.get_mut(heap) else {
            return;
        };
        h.free_bytes += len;
        if let Some((&before, &n)) = h.free.range(..at).next_back()
            && before + n == at
        {
            h.free.remove(&before);
            at = before;
            len += n;
        }
        if let Some(&n) = h.free.get(&(at + len)) {
            h.free.remove(&(at + len));
            len += n;
        }
        h.free.insert(at, len);
        if !h.empty() {
            return;
        }
        if pool.spare.is_some() {
            pool.heaps[heap].take()
        } else {
            pool.spare = Some((heap, crate::host::now_ms()));
            None
        }
    };
    // Dropped outside the lock: the host's release of the heap.
    if let Some(h) = released {
        retire(kind, h);
    }
}

/// `JAXE_HEAP_RELEASE_THREAD=1`: an emptied heap is released on a thread of its
/// own at below-normal priority, so the driver's teardown of 128 MiB does not
/// stall the thread that gave the last piece back (ported from victory-bogdy
/// V2.4 / vodka 0.7.3, GPL-3.0-or-later). Off by default; the launcher turns it
/// on per card series.
fn release_thread() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_HEAP_RELEASE_THREAD")
            .is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true" | "yes"));
        if on {
            tracing::info!("heaps: emptied heaps released on a background thread (JAXE_HEAP_RELEASE_THREAD)");
        }
        on
    })
}

/// Card bytes handed to the release thread and not yet gone.
static DEFERRED: AtomicU64 = AtomicU64::new(0);
/// The most card bytes that may wait for the release thread.
const MAX_DEFERRED: u64 = 256 << 20;

/// Whether `bytes` more may wait: under [`MAX_DEFERRED`] in all and the card
/// under its target (past it, memory goes back at once).
fn may_defer(bytes: u64, pending: &AtomicU64, card: Option<crate::cardmem::Figures>) -> bool {
    if card.is_some_and(|f| f.budget != 0 && f.used >= f.target()) {
        return false;
    }
    pending
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            n.checked_add(bytes).filter(|&t| t <= MAX_DEFERRED)
        })
        .is_ok()
}

/// Releases `heap` on the release thread when [`release_thread`] is on and
/// it may wait; here otherwise (no thread, its queue full, or no headroom).
fn retire(kind: usize, heap: Heap) {
    use std::sync::{OnceLock, mpsc};
    if !release_thread() {
        return release(kind, heap);
    }
    let card = is_card_kind(kind);
    let bytes = heap.size;
    if card && !may_defer(bytes, &DEFERRED, crate::cardmem::figures()) {
        return release(kind, heap);
    }
    static REAPER: OnceLock<Option<mpsc::SyncSender<(usize, Heap)>>> = OnceLock::new();
    let tx = REAPER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<(usize, Heap)>(8);
        std::thread::Builder::new()
            .name("jaxe-heap-release".into())
            .spawn(move || {
                // SAFETY: lowers this thread's own priority only.
                unsafe {
                    use windows::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
                    };
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                }
                for (kind, heap) in rx {
                    let bytes = heap.size;
                    release(kind, heap);
                    if is_card_kind(kind) {
                        DEFERRED.fetch_sub(bytes, Ordering::Relaxed);
                    }
                }
            })
            .ok()
            .map(|_| tx)
    });
    let sent = match tx {
        Some(tx) => tx.try_send((kind, heap)),
        None => Err(mpsc::TrySendError::Disconnected((kind, heap))),
    };
    if let Err(mpsc::TrySendError::Full((kind, heap)) | mpsc::TrySendError::Disconnected((kind, heap))) = sent {
        let bytes = heap.size;
        release(kind, heap);
        if card {
            DEFERRED.fetch_sub(bytes, Ordering::Relaxed);
        }
    }
}

/// The regular sweep releases empty heaps after their idle interval. An urgent
/// request can also release empty card heaps between sweeps or before that interval.
/// Ported from a fork of this layer, GPL-3.0-or-later.
pub(crate) fn trim_empty(now: u64, regular_idle_ms: Option<u64>, urgent: bool) -> (usize, u64) {
    let mut released = Vec::new();
    // On an AMD card the PC's heaps go with the card's, as before.
    let pc_idle_ms = crate::host::host()
        .is_some_and(|h| !h.is_amd())
        .then(|| ram_spare_ms(crate::host::available_physical_ram()));
    {
        let mut pools = pools();
        for (kind, pool) in pools.iter_mut().enumerate() {
            let Some(min_idle_ms) = trim_idle_ms(kind, regular_idle_ms, urgent, pc_idle_ms) else {
                continue;
            };
            for (i, slot) in pool.heaps.iter_mut().enumerate() {
                // Keep recently returned upload and card heaps warm on early trims.
                if pool.spare.is_some_and(|(index, since)| {
                    index == i && now.saturating_sub(since) < min_idle_ms
                }) {
                    continue;
                }
                if slot.as_ref().is_some_and(Heap::empty)
                    && let Some(h) = slot.take()
                {
                    if pool.spare.is_some_and(|(s, _)| s == i) {
                        pool.spare = None;
                    }
                    released.push((kind, h));
                }
            }
        }
    }
    let count = released.len();
    let mut bytes = 0u64;
    for (kind, h) in released {
        bytes += h.size;
        release(kind, h);
    }
    (count, bytes)
}

/// How long an empty heap of `kind` waits in [`trim_empty`]; `None`: this sweep leaves the kind alone. A heap in the
/// PC's memory takes nothing from the card, so it waits `pc_idle_ms`, as [`release_idle`] has it: past the card's budget
/// for a whole drive, a spare heap of 128 MB there went back at a sweep and was made again seconds later, 32 times in
/// 212 s.
fn trim_idle_ms(kind: usize, regular_idle_ms: Option<u64>, urgent: bool, pc_idle_ms: Option<u64>) -> Option<u64> {
    let card = is_card_kind(kind);
    if urgent && card {
        return Some(0);
    }
    let idle = regular_idle_ms?;
    Some(if card { idle } else { idle.max(pc_idle_ms.unwrap_or(0)) })
}

fn release(kind: usize, heap: Heap) {
    let place = if is_card_kind(kind) {
        crate::hostmem::Place::Card
    } else {
        crate::hostmem::Place::Pc
    };
    crate::hostmem::heap_of_pieces_gone(place, heap.size);
    COUNT[3].fetch_add(1, Ordering::Relaxed);
    drop(heap);
}

/// By kind ([`Kind`]), for a line: the heaps, their MB and the MB of them free.
pub(crate) fn by_kind() -> String {
    const NAMES: [&str; KINDS] = [
        "card", "upload", "read-back", "shared", "fixed tiles", "owned copies", "uploaded copies", "tight owned",
        "tight uploaded",
    ];
    let mut said = Vec::new();
    for (name, pool) in NAMES.iter().zip(pools().iter()) {
        let (count, bytes, free) = pool
            .heaps
            .iter()
            .flatten()
            .fold((0u64, 0u64, 0u64), |(n, b, f), h| (n + 1, b + h.size, f + h.free_bytes));
        if count > 0 {
            said.push(format!("{name} {count} of {} MB, {} free", bytes >> 20, free >> 20));
        }
    }
    said.join("; ")
}

static IDLE_RELEASES: AtomicU64 = AtomicU64::new(0);
static RECREATED: AtomicU64 = AtomicU64::new(0);

/// New physical buffer heaps installed in slots vacated by a released heap of the same kind.
#[allow(dead_code)]
pub(crate) fn recreated() -> u64 {
    RECREATED.load(Ordering::Relaxed)
}

#[allow(dead_code)]
pub(crate) fn idle_releases() -> u64 {
    IDLE_RELEASES.load(Ordering::Relaxed)
}

/// Fast non-blocking check called from the submission sweep.
/// If `POOLS` is busy, returns `true` so the background worker checks on its own thread.
pub(crate) fn may_have_spare() -> bool {
    POOLS
        .try_lock()
        .map_or(true, |pools| pools.iter().any(|pool| pool.spare.is_some()))
}

const NORMAL_SPARE_MS: u64 = 60_000;

pub(crate) fn ram_spare_ms(available: Option<u64>) -> u64 {
    let timeouts = if crate::memory_saver::enabled() {
        [20_000, 5_000, 2_000]
    } else {
        [NORMAL_SPARE_MS, 10_000, 2_000]
    };
    crate::host::ram_idle_ms(available, timeouts)
}

/// Releases empty spare heaps whose idle age exceeds their timeout.
/// RAM-backed heaps (`Upload`, `ReadBack`, `Shared`) scale against available Windows RAM;
/// `Card` keeps the 60 s timeout. Called from the background pipeline-blobs worker thread.
pub(crate) fn release_idle(now: u64, available: Option<u64>) {
    let ram_ms = ram_spare_ms(available);
    let released = {
        let mut pools = pools();
        std::array::from_fn::<_, KINDS, _>(|kind| {
            let pool = &mut pools[kind];
            let (index, since) = pool.spare?;
            let timeout = if is_card_kind(kind) {
                NORMAL_SPARE_MS
            } else {
                ram_ms
            };
            if now.saturating_sub(since) < timeout {
                return None;
            }
            pool.spare = None;
            pool.heaps[index].take()
        })
    };
    for (kind, heap) in released.into_iter().enumerate() {
        if let Some(heap) = heap {
            release(kind, heap);
            IDLE_RELEASES.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The piece a placed buffer lies in, given back when the host destroys the
/// buffer: private data of the buffer, a minimal COM object (its first
/// field the table of `IUnknown`'s three methods). Its bytes are counted in
/// `pool` (`crate::hostmem`) while it is taken.
#[repr(C)]
struct Piece {
    methods: &'static Methods,
    refs: AtomicU32,
    pool: crate::hostmem::Pool,
    kind: Kind,
    heap: usize,
    at: u64,
    len: u64,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods {
    query: Piece::query,
    add_ref: Piece::add_ref,
    release: Piece::release,
};

/// The key of a [`Piece`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x8f3a_2c51_6d0b_4e7a_9c14_5b2e_71d8_a6f3);

impl Piece {
    unsafe extern "system" fn query(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Piece`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Piece::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        unsafe { &*this.cast::<Piece>() }
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        let left = unsafe { &*this.cast::<Piece>() }
            .refs
            .fetch_sub(1, Ordering::AcqRel)
            - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `buffer`.
            let piece = unsafe { Box::from_raw(this.cast::<Piece>()) };
            crate::hostmem::piece_back(piece.pool, piece.kind.place(), piece.len);
            give(piece.kind as usize, piece.heap, piece.at, piece.len);
        }
        left
    }
}

/// A buffer of `size` bytes of `kind` for `pool`, placed in a heap of ours,
/// starting in `state` with `flags`; `None` where it is too large for one
/// or no heap can be made (the caller makes a committed one, as before).
/// Its bytes are not zeroed.
#[track_caller]
pub(crate) fn buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Option<ID3D12Resource> {
    let len = size.max(1).next_multiple_of(STEP);
    if len > MOST {
        return None;
    }
    let (heap, number, at) = take(device, kind, len)?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a heap of ours and a piece of it nothing else lies in.
    let placed = unsafe { device.CreatePlacedResource(&heap, at, &desc, state, None, &mut made) };
    let Some(buffer) = placed.as_ref().ok().and(made) else {
        give(kind as usize, number, at, len);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?placed.err(),
                size,
                kind = kind as usize,
                "a buffer could not be placed in a heap of ours: committed instead (said once)"
            );
        });
        return None;
    };
    let piece = Box::into_raw(Box::new(Piece {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        pool,
        kind,
        heap: number,
        at,
        len,
    }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let unknown = unsafe { IUnknown::from_raw(piece.cast()) };
    // SAFETY: a plain call on a live buffer; the host takes a reference of
    // its own, and releases it when it destroys the buffer.
    if unsafe { buffer.SetPrivateDataInterface(&KEY, &unknown) }.is_err() {
        // The piece is given back when `unknown` goes, right here: keep it
        // out of the heap instead, so that nothing else is placed in it
        // while this buffer lives.
        std::mem::forget(unknown);
        COUNT[2].fetch_add(1, Ordering::Relaxed);
    }
    // Counted while taken; a lost piece stays counted, as it stays taken.
    crate::hostmem::piece(pool, kind.place(), len);
    COUNT[0].fetch_add(1, Ordering::Relaxed);
    Some(buffer)
}

/// A piece of a heap of ours with no buffer placed in it: memory that tiles of a reserved
/// resource are mapped to (`crate::sparse`). Counted in its pool (`crate::hostmem`) while it is
/// held, and given back when it is dropped: its holder drops it only once no tile is mapped to
/// it and no submission that may use it is running, so a piece is never another buffer's while
/// the card may reach it through a mapping.
/// A piece that was one buffer's is another's only in a later submission: D3D12 needs no
/// aliasing barrier there ("the synchronization definition of ExecuteCommandLists is equivalent
/// to an aliasing barrier", `CreatePlacedResource`), and a buffer needs no initialization.
pub(crate) struct Tiles {
    heap: ID3D12Heap,
    number: usize,
    at: u64,
    len: u64,
    kind: Kind,
    pool: crate::hostmem::Pool,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Tiles {}
// SAFETY: as above.
unsafe impl Sync for Tiles {}

impl Tiles {
    /// The heap it lies in.
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its offset in bytes. Only tight copies may start between 64 KiB tiles.
    pub(crate) fn at(&self) -> u64 {
        self.at
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        crate::hostmem::piece_back(self.pool, self.kind.place(), self.len);
        put_back(self.kind as usize, self.number, self.at, self.len);
    }
}

/// A piece of whole 64 KiB tiles (4 KiB pages for dedicated tight copies)
/// of a heap of `kind` for `pool`, with no buffer in it; `None` where it is larger or no heap
/// has room and none can be made.
pub(crate) fn tiles(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    len: u64,
) -> Option<Tiles> {
    let step = if kind.tight() { copies::PAGE } else { STEP };
    if len == 0 || !len.is_multiple_of(step) || len > MOST {
        return None;
    }
    let kind = tile_kind(
        kind,
        pool,
        len,
        compact_heaps(),
        configured_card_heap().is_some(),
    );
    let (heap, number, at) = take(device, kind, len)?;
    crate::hostmem::piece(pool, kind.place(), len);
    Some(Tiles {
        heap,
        number,
        at,
        len,
        kind,
        pool,
    })
}

/// For the line of `crate::made`: buffers placed and given back since the
/// start, pieces lost, heaps held, heaps released since the start.
pub(crate) fn counts() -> [u64; 5] {
    let heaps = pools()
        .iter()
        .map(|p| p.heaps.iter().flatten().count() as u64)
        .sum();
    [
        COUNT[0].load(Ordering::Relaxed),
        COUNT[1].load(Ordering::Relaxed),
        COUNT[2].load(Ordering::Relaxed),
        heaps,
        COUNT[3].load(Ordering::Relaxed),
    ]
}

#[cfg(test)]
mod release_tests {
    use super::*;

    #[test]
    fn deferred_releases_stop_at_the_cap_and_past_the_target() {
        use crate::cardmem::Figures;
        let pending = AtomicU64::new(0);
        assert!(may_defer(128 << 20, &pending, None));
        assert!(may_defer(128 << 20, &pending, None));
        assert!(!may_defer(1, &pending, None));
        pending.store(0, Ordering::Relaxed);
        let f = Figures { budget: 8 << 30, system: 12 << 30, used: 8 << 30 };
        assert!(!may_defer(1, &pending, Some(f)));
        assert_eq!(pending.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_full_card_leaves_the_pcs_spare_heaps_to_the_pcs_memory() {
        let (card, upload) = (Kind::Card as usize, Kind::Upload as usize);
        assert_eq!(trim_idle_ms(card, Some(0), false, Some(60_000)), Some(0));
        assert_eq!(trim_idle_ms(upload, Some(0), false, Some(60_000)), Some(60_000));
        assert_eq!(trim_idle_ms(upload, Some(0), false, None), Some(0));
        assert_eq!(trim_idle_ms(card, None, true, Some(60_000)), Some(0));
        assert_eq!(trim_idle_ms(upload, None, true, Some(60_000)), None);
    }

    #[test]
    fn compact_heap_sizing_and_fixed_tile_routing() {
        assert_eq!(card_heap_override("32"), Some(32 << 20));
        assert_eq!(card_heap_override("64"), Some(64 << 20));
        assert_eq!(card_heap_override("128"), Some(128 << 20));
        assert_eq!(card_heap_override("16"), None);
        assert_eq!(card_heap_override("invalid"), None);

        // Default off: exact 128 MiB card heaps and no fixed-tile split.
        assert_eq!(selected_heap_size(Kind::Card, false, None), 128 << 20);
        assert_eq!(
            tile_kind(Kind::Card, crate::hostmem::Pool::RayTracing, 64 << 10, false, false),
            Kind::Card
        );

        // Compact mode: 32 MiB card heaps, 4 MiB fixed-tile heaps for <= 4 MiB RT tiles only.
        assert_eq!(selected_heap_size(Kind::Card, true, None), 32 << 20);
        assert_eq!(selected_heap_size(Kind::CardTilesFixed, true, None), 4 << 20);
        assert_eq!(selected_heap_size(Kind::Upload, true, None), 128 << 20);
        assert_eq!(
            tile_kind(Kind::Card, crate::hostmem::Pool::RayTracing, 64 << 10, true, false),
            Kind::CardTilesFixed
        );
        assert_eq!(
            tile_kind(Kind::Card, crate::hostmem::Pool::RayTracing, 1 << 20, true, false),
            Kind::CardTilesFixed
        );
        assert_eq!(
            tile_kind(Kind::Card, crate::hostmem::Pool::RayTracing, 8 << 20, true, false),
            Kind::Card
        );
        // 4 MiB streamed geometry chunks stay in 32 MiB Card heaps (avoid 4 MiB heap churn).
        assert_eq!(
            tile_kind(Kind::Card, crate::hostmem::Pool::Geometry, 4 << 20, true, false),
            Kind::Card
        );
        assert!(is_card_kind(Kind::Card as usize));
        assert!(is_card_kind(Kind::CardTilesFixed as usize));
        assert!(!is_card_kind(Kind::Upload as usize));
    }
}
