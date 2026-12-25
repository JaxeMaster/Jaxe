//! Buffers whose card memory follows their use: ray tracing's structure memory and positions'
//! pool (`crate::rt`) and the buffers of streamed geometry's pieces (`crate::pieces`), named by
//! addresses that must not change but used in a part of their size.
//!
//! A [`Sparse`] is a D3D12 reserved buffer (`CreateReservedResource`): its address range is its
//! whole size, and card memory is mapped into it chunk by chunk, a chunk a whole number of
//! 64 KiB tiles (`ID3D12CommandQueue::UpdateTileMappings`, whose ranges count "in tiles (not
//! bytes)"; a reserved resource may "have tiles from multiple heaps"). The memory of a chunk is
//! a piece of a heap of `crate::heaps` (kind `Card`, [`crate::heaps::Tiles`]), counted in the
//! memory account (`crate::hostmem`, the pool of the buffer's [`Class`]) while the chunk holds
//! it and back in the heaps when it does not. A buffer's layout is row-major, reserved or not, so its bytes
//! are where a whole buffer's are.
//!
//! Reserved resources need tiled resources tier 1 (`D3D12_FEATURE_D3D12_OPTIONS`); below it
//! they "cannot be used, not even for buffers". There, or where the creation fails,
//! [`Sparse::new`] makes nothing and the caller makes the buffer whole.
//!
//! "Mappings start off all NULL when a resource is initially created", and on tier 1 "GPU
//! reads or writes to NULL mappings are undefined": nothing may touch a chunk that is not
//! mapped. So what uses bytes of a buffer holds a [`Span`] of them ([`Sparse::span`]): each
//! chunk it touches counts one more user, and a chunk with no memory takes its piece then, at
//! the call, so that a want of heap memory is known where the work can still be refused. The
//! span's drop counts the users down. A chunk is unmapped (no memory), taken (its piece, the
//! mapping not yet on a queue) or mapped. A taken chunk whose users go to none gives its piece
//! back at once: nothing on a queue maps it. A mapped chunk with no user for [`IDLE_US`] is
//! unmapped at the next look ([`LOOK_US`]) if the card is short of room ([`ROOM`]): a structure
//! freed and another built in its place later costs no queue operation.
//!
//! Acceleration structures (the ray-tracing specification, "Acceleration structure memory
//! restrictions"): "if a tile is ever mapped into an ASB and a non-ASB simultaneously ... this
//! is an error", so a piece is in one buffer at a time: it goes back to the heaps only after
//! its mapping to NULL has run ([`send`]), and a buffer that ends maps its chunks to NULL
//! before its pieces go. "Mapping a tile into or out of an acceleration structure invalidates
//! that tile's contents": a chunk is mapped before the first build into it, and unmapped only
//! with no user, so with no structure that lies in it.
//!
//! The queue operations ([`send`], from `Host::submit` beside the layer's other sends, ahead of
//! the submission's lists and under the submission lock): every taken chunk is mapped, on the
//! graphics queue, the send marked so that every compute submission from here on goes behind
//! it; every chunk to be unmapped is mapped to NULL there, behind every compute flight in the
//! air, and its piece goes back once the submission has finished (`crate::host::retire`). All
//! of a buffer's mappings go to the one queue, so they run in the order they were decided. A
//! span taken while a list is recorded has its chunks mapped at the start of the next
//! submission, whichever it is, ahead of that submission's lists; the list is submitted then or
//! later, behind the mapping in the graphics queue's order or by the compute queue's wait for
//! the sends.
//!
//! The pieces' buffers ([`Class::Geometry`]) are written from the copy queue (a piece's bytes
//! going up, `Host::pieces_send`), which nothing above orders against the graphics queue. So
//! every send that maps a chunk of theirs is followed by a signal of a fence of its own on the
//! graphics queue (`Host::geometry_tiles_sent`), and the copy queue waits for it before the
//! copies of that submission or any later one (`Host::copies_behind_tiles`): a copy into a
//! piece runs with the piece's chunks mapped. An unmapping needs no such wait: a chunk is
//! unmapped only when no piece holds it, and one a piece takes after that is mapped anew, behind
//! the unmapping on the same queue. A copy queued for a piece released since
//! may run with its chunk unmapped, and is dropped there: such a buffer is reserved only from
//! tier 2, where "writes to NULL mappings are discarded" and reads of them give zeros (a read
//! rounded up past a piece's end may reach a chunk with no memory).
//!
//! Lock order: [`SPARSE`] is taken under any of `crate::rt`'s locks (a span dropped with a
//! structure's record, a range of the positions' pool, what a top level holds or what a heap
//! slot shows, under the lock of what held it) and under `crate::pieces`' state (a piece's
//! span taken and dropped), never before one; under it only the heaps'
//! lock is taken (a chunk's piece taken or given back), and under that the list of what was
//! made (`crate::made`, a new heap). The submission lock is held around
//! [`send`] and never taken under [`SPARSE`]; nothing is retired under it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// D3D12's tile.
const TILE: u64 = D3D12_TILED_RESOURCE_TILE_SIZE_IN_BYTES as u64;

/// Unmap grace period when VRAM is under pressure (`cardmem::auto::level() > 0`), in microseconds.
const IDLE_PRESSURE_US: u64 = 2_000_000;
/// Unmap grace period when VRAM has headroom (`cardmem::auto::level() == 0`), in microseconds.
const IDLE_CALM_US: u64 = 2_000_000;
/// Maximum idle chunks unmapped per submission when VRAM has headroom (`cardmem::auto::level() == 0`).
const IDLE_UNMAP_BATCH_DEFAULT: usize = 16;

fn parse_sparse_idle_us(raw: Option<&str>) -> Option<u64> {
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        .map(|ms| ms.clamp(500, 300_000).saturating_mul(1000))
}

fn idle_grace_for(override_us: Option<u64>, pressure: u32) -> u64 {
    override_us.unwrap_or(if pressure == 0 {
        IDLE_CALM_US
    } else {
        IDLE_PRESSURE_US
    })
}

fn idle_grace_us() -> u64 {
    static OVERRIDE: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let ov = *OVERRIDE
        .get_or_init(|| parse_sparse_idle_us(std::env::var("JAXE_SPARSE_IDLE_MS").ok().as_deref()));
    idle_grace_for(ov, u32::from(crate::cardmem::auto::level()))
}

fn parse_sparse_unmap_batch(raw: Option<&str>) -> Option<usize> {
    raw.and_then(|v| v.trim().parse::<usize>().ok())
        .map(|n| if n == 0 { usize::MAX } else { n.clamp(1, 4096) })
}

fn idle_unmap_batch_for(override_cap: Option<usize>, pressure: u32) -> usize {
    if pressure > 0 {
        usize::MAX
    } else {
        override_cap.unwrap_or(IDLE_UNMAP_BATCH_DEFAULT)
    }
}

fn idle_unmap_batch() -> usize {
    static OVERRIDE: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    let ov = *OVERRIDE.get_or_init(|| {
        parse_sparse_unmap_batch(std::env::var("JAXE_SPARSE_UNMAP_BATCH").ok().as_deref())
    });
    idle_unmap_batch_for(ov, u32::from(crate::cardmem::auto::level()))
}

/// How often the chunks are looked over for idle ones, which are then unmapped together: a
/// submission that maps or unmaps anything holds the graphics queue up, however little it is
/// (RX 9070 XT, AMD driver 32.0.32012: 0.23 to 0.31 ms for one tile, 0.5 ms for four calls),
/// and an unmapping puts it behind every compute flight besides. One by one, as each got idle,
/// the structures' chunks alone went at 100 to 200 a second.
const LOOK_US: u64 = 1_000_000;

/// The card's room under the layer's target ([`crate::cardmem::room`]) from which idle chunks
/// stay mapped: the title comes back to the same memory and finds it there.
const ROOM: u64 = 2 << 30;

/// Whether idle chunks are unmapped with `room` bytes of the card free (`None`: not known).
fn unmaps_idle(room: Option<u64>) -> bool {
    room.is_none_or(|r| r < ROOM)
}

/// What a buffer is for, for the counts.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// The positions' pool.
    Positions = 0,
    /// The title's structure memory.
    Structures = 1,
    /// The buffers of streamed geometry's pieces.
    Geometry = 2,
}

/// How many [`Class`]es there are.
const CLASSES: usize = 3;

impl Class {
    /// The pool of the memory account its chunks' memory is counted in.
    fn pool(self) -> crate::hostmem::Pool {
        match self {
            Class::Positions | Class::Structures => crate::hostmem::Pool::RayTracing,
            Class::Geometry => crate::hostmem::Pool::Geometry,
        }
    }

    /// The least tiled resources tier a buffer of it is reserved at: where nothing touches a
    /// chunk that is not mapped, the first; where a read or a late write may (module comment,
    /// the pieces' buffers), the second.
    fn tier(self) -> i32 {
        match self {
            Class::Positions | Class::Structures => D3D12_TILED_RESOURCES_TIER_1.0,
            Class::Geometry => D3D12_TILED_RESOURCES_TIER_2.0,
        }
    }
}

/// A reserved buffer, mapped where it is used. Its memory is let go when the last holder drops
/// it: the owner and every [`Span`] of it.
pub(crate) struct Sparse {
    id: u64,
    resource: ID3D12Resource,
    width: u64,
    /// A chunk's bytes: whole tiles.
    chunk: u64,
    class: Class,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Sparse {}
// SAFETY: as above.
unsafe impl Sync for Sparse {}

/// Chunks `first` to `last` of a [`Sparse`] in use: mapped from the next submission on, and not
/// unmapped while the span is held.
pub(crate) struct Span {
    sparse: Arc<Sparse>,
    first: u32,
    last: u32,
}

/// A chunk with memory: its users, its piece, whether its mapping was sent, and since when it
/// has had no user (the time its last user went, in [`crate::host::now_us`]'s microseconds).
struct Chunk {
    users: u32,
    tiles: crate::heaps::Tiles,
    mapped: bool,
    idle_at: Option<u64>,
}

/// A buffer alive, by its id: its chunks with memory, by index. `dead`: its owner and spans are
/// gone; its mapped chunks are mapped to NULL at the next [`send`], then it goes.
struct Entry {
    resource: ID3D12Resource,
    chunk: u64,
    width: u64,
    class: Class,
    chunks: BTreeMap<u32, Chunk>,
    dead: bool,
    last_unmap_fence: u64,
}

/// The buffers alive and the work for the next [`send`]: chunks taken (to be mapped) and
/// buffers ended with chunks mapped.
struct Registry {
    buffers: BTreeMap<u64, Entry>,
    next: u64,
    to_map: BTreeSet<(u64, u32)>,
    dead: VecDeque<u64>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Registry {}

static SPARSE: Mutex<Registry> = Mutex::new(Registry {
    buffers: BTreeMap::new(),
    next: 0,
    to_map: BTreeSet::new(),
    dead: VecDeque::new(),
});

fn registry() -> std::sync::MutexGuard<'static, Registry> {
    SPARSE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether [`send`] has work but for idle chunks: set under [`SPARSE`]'s lock, read without it.
static PENDING: AtomicBool = AtomicBool::new(false);
/// When [`send`] looks for idle chunks next, in [`crate::host::now_us`]'s microseconds.
static LOOK_AT: AtomicU64 = AtomicU64::new(0);

/// The device's tiled resources tier, asked once (-1: not yet).
static TIER: AtomicI32 = AtomicI32::new(-1);

/// Per [`Class`]: reserved buffers alive, their bytes, bytes of chunks with memory, chunks
/// mapped; buffers made whole in place of reserved ones and spans refused for want of heap
/// memory, since the start; chunks mapped and unmapped since the last report.
static BUFFERS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static RESERVED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static HELD: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static MAPPED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static WHOLE: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static REFUSED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static MAPS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static UNMAPS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
/// Submissions that mapped or unmapped anything, of any class, since the start.
static SENDS: AtomicU64 = AtomicU64::new(0);
static UNMAP_SENDS: AtomicU64 = AtomicU64::new(0);
static UNMAPS_PER_SEND_MAX: AtomicU64 = AtomicU64::new(0);
static UNMAPS_DEAD_TOTAL: AtomicU64 = AtomicU64::new(0);
static UNMAPS_IDLE_TOTAL: AtomicU64 = AtomicU64::new(0);
static UNMAP_BATCH_LIMIT_HITS: AtomicU64 = AtomicU64::new(0);
static COPY_QUEUE_MAP_OPS: AtomicU64 = AtomicU64::new(0);
static COPY_QUEUE_FALLBACK_OPS: AtomicU64 = AtomicU64::new(0);
static GFX_QUEUE_MAP_OPS: AtomicU64 = AtomicU64::new(0);
static TILES_BEHIND_COPIES_WAITS: AtomicU64 = AtomicU64::new(0);
static COPY_WAIT_FOR_TILES_WAITS: AtomicU64 = AtomicU64::new(0);
static REMAP_SAME_SUBMISSION: AtomicU64 = AtomicU64::new(0);
static REMAP_CROSS_SUBMISSION: AtomicU64 = AtomicU64::new(0);
static DIAG_LOOK_TICKS: AtomicU64 = AtomicU64::new(0);

/// The device's tiled resources tier (0 where it is not known).
pub(crate) fn tier(device: &ID3D12Device) -> i32 {
    let known = TIER.load(Ordering::Relaxed);
    if known >= 0 {
        return known;
    }
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS,
            (&raw mut options).cast(),
            size_of_val(&options) as u32,
        )
    };
    let tier = if asked.is_ok() {
        options.TiledResourcesTier.0
    } else {
        0
    };
    TIER.store(tier, Ordering::Relaxed);
    if tier >= D3D12_TILED_RESOURCES_TIER_1.0 && rt_whole() {
        tracing::info!(
            tier,
            "JAXE_RT_WHOLE: ray tracing's structure memory and positions' pool are made whole although the host \
             device has tiled resources; streamed geometry follows its own policy"
        );
    } else if tier < D3D12_TILED_RESOURCES_TIER_1.0 {
        tracing::warn!(
            tier,
            "no tiled resources on the host device: ray tracing's structure memory and positions' pool and the buffers of \
             streamed geometry are made whole"
        );
    } else {
        tracing::info!(
            tier,
            "tiled resources on the host device: ray tracing's structure memory and positions' pool are reserved buffers, \
             mapped where they are used; streamed geometry eligible from tier 2"
        );
    }
    tier
}

/// `JAXE_RT_WHOLE`: ray tracing's buffers ([`Class::Positions`], [`Class::Structures`]) are made
/// whole whatever the device has. For a frame capture: a replay builds the structures again in
/// buffers it maps itself, and one of a capture with reserved buffers stopped the card in a
/// structure build (NVIDIA Nsight Graphics 2026.4 under Proton; whether the mappings are why is
/// not shown). And as a test where structure builds stop the card (issue 3: RX 6800 XT, two
/// removals in the builds of a list, no page fault). The buffers of streamed geometry are not
/// ray tracing's and stay as the tier has them: up to 09.3 the switch made them whole too (four
/// of 256 MB on a Series S run), which a test of the structures' memory must not change.
fn rt_whole() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("JAXE_RT_WHOLE").is_some())
}

// Avoid reserved geometry copies on legacy AMD drivers. This
// decision is independent of the tile tier used for textures and RT.
fn whole_geometry(class: Class) -> bool {
    if class != Class::Geometry || !crate::barriers::legacy::enabled() {
        return false;
    }
    static WHOLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WHOLE.get_or_init(|| {
        let whole = !matches!(
            std::env::var("JAXE_POLARIS_WHOLE_GEOMETRY").as_deref(),
            Ok("0" | "off")
        );
        tracing::info!(whole, "Polaris streamed geometry: force committed buffers");
        whole
    })
}

/// Whether a buffer of `class` is a reserved one on a device of tiled resources `tier`, with
/// `JAXE_RT_WHOLE` ([`rt_whole`]) as `rt_whole`.
fn reserved_at(class: Class, tier: i32, rt_whole: bool) -> bool {
    tier >= class.tier() && !(rt_whole && class != Class::Geometry)
}

/// A buffer of `class` was made whole where a reserved one was asked for (counted).
pub(crate) fn whole(class: Class) {
    WHOLE[class as usize].fetch_add(1, Ordering::Relaxed);
}

/// Round a non-empty byte width up to whole chunks without overflowing.
fn round_up_to_chunk(size: u64, chunk: u64) -> Option<u64> {
    if chunk == 0 {
        return None;
    }
    let size = size.max(1);
    let remainder = size % chunk;
    if remainder == 0 {
        Some(size)
    } else {
        size.checked_add(chunk - remainder)
    }
}

/// The inclusive chunk range touched by a byte span, clamped to the buffer.
fn span_chunks(width: u64, chunk: u64, at: u64, len: u64) -> Option<(u32, u32)> {
    if chunk == 0 || at >= width {
        return None;
    }
    // A zero-length use still holds the byte at `at`. Saturation makes an
    // oversized range cover the remaining buffer instead of wrapping back
    // to an earlier chunk.
    let end = at.saturating_add(len.max(1)).min(width);
    Some(((at / chunk) as u32, ((end - 1) / chunk) as u32))
}

impl Sparse {
    /// A reserved buffer of `size` bytes (on `chunk`, whole tiles) starting in `state`, with
    /// unordered access, nothing mapped. `None` below the tiled resources tier its class needs
    /// ([`Class::tier`]) or where it cannot be made (said once): the caller makes the buffer
    /// whole.
    pub(crate) fn new(
        size: u64,
        chunk: u64,
        state: D3D12_RESOURCE_STATES,
        class: Class,
    ) -> Option<Arc<Sparse>> {
        let host = crate::host::host()?;
        if whole_geometry(class)
            || !reserved_at(class, tier(&host.device), rt_whole())
            || chunk == 0
            || !chunk.is_multiple_of(TILE)
        {
            return None;
        }
        let width = round_up_to_chunk(size, chunk)?;
        if width / chunk > u64::from(u32::MAX) {
            return None;
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: width,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer.
        let r = unsafe {
            host.device
                .CreateReservedResource(&desc, state, None, &mut made)
        };
        let Some(resource) = r.as_ref().ok().and(made) else {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(error = ?r.err(), size, "a reserved buffer could not be made: made whole instead (said once)");
            });
            return None;
        };
        let id = {
            let mut r = registry();
            let id = r.next;
            r.next += 1;
            r.buffers.insert(
                id,
                Entry {
                    resource: resource.clone(),
                    chunk,
                    width,
                    class,
                    chunks: BTreeMap::new(),
                    dead: false,
                    last_unmap_fence: 0,
                },
            );
            id
        };
        BUFFERS[class as usize].fetch_add(1, Ordering::Relaxed);
        RESERVED[class as usize].fetch_add(width, Ordering::Relaxed);
        Some(Arc::new(Sparse {
            id,
            resource,
            width,
            chunk,
            class,
        }))
    }

    /// The buffer (its width the size asked for, on its chunk).
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// A span of the `len` bytes at `at` (from its start): every chunk they touch counts a user
    /// more, and one with no memory takes a piece of a heap now. `None` (counted, said once)
    /// where a piece cannot be had: nothing is taken. `None` too for bytes past its end (not
    /// reached: its users' ranges lie in it).
    pub(crate) fn span(self: &Arc<Self>, at: u64, len: u64) -> Option<Span> {
        let (first, last) = span_chunks(self.width, self.chunk, at, len)?;
        let host = crate::host::host()?;
        let mut r = registry();
        let Registry {
            buffers, to_map, ..
        } = &mut *r;
        let entry = buffers.get_mut(&self.id)?;
        for c in first..=last {
            if let Some(k) = entry.chunks.get_mut(&c) {
                k.users += 1;
                k.idle_at = None;
                continue;
            }
            match crate::heaps::tiles(
                &host.device,
                crate::heaps::Kind::Card,
                self.class.pool(),
                self.chunk,
            ) {
                Some(tiles) => {
                    entry.chunks.insert(
                        c,
                        Chunk {
                            users: 1,
                            tiles,
                            mapped: false,
                            idle_at: None,
                        },
                    );
                    to_map.insert((self.id, c));
                    HELD[self.class as usize].fetch_add(self.chunk, Ordering::Relaxed);
                }
                None => {
                    if c > first {
                        release(&mut r, self.id, first, c - 1);
                    }
                    REFUSED[self.class as usize].fetch_add(1, Ordering::Relaxed);
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| {
                        tracing::warn!(
                            bytes = self.chunk,
                            "no heap memory for a chunk of a reserved buffer: what would use it is refused (said once, \
                             counted)"
                        );
                    });
                    return None;
                }
            }
        }
        if !r.to_map.is_empty() {
            PENDING.store(true, Ordering::Release);
        }
        Some(Span {
            sparse: self.clone(),
            first,
            last,
        })
    }
}

impl Drop for Sparse {
    /// Its chunks that are not mapped give their pieces back now; those mapped are mapped to
    /// NULL at the next [`send`], and the buffer goes then. (No span of it is left: each holds
    /// it.)
    fn drop(&mut self) {
        let ended = {
            let mut r = registry();
            let Some(entry) = r.buffers.get_mut(&self.id) else {
                return;
            };
            let before = entry.chunks.len() as u64;
            entry.chunks.retain(|_, k| k.mapped);
            let freed = before - entry.chunks.len() as u64;
            HELD[self.class as usize].fetch_sub(freed * self.chunk, Ordering::Relaxed);
            if entry.chunks.is_empty() {
                RESERVED[self.class as usize].fetch_sub(self.width, Ordering::Relaxed);
                BUFFERS[self.class as usize].fetch_sub(1, Ordering::Relaxed);
                r.buffers.remove(&self.id).map(|e| e.resource)
            } else {
                entry.dead = true;
                r.dead.push_back(self.id);
                PENDING.store(true, Ordering::Release);
                None
            }
        };
        // (a submission running now may have used it)
        if let Some(resource) = ended {
            crate::host::retire(resource);
        }
    }
}

impl Span {
    /// Its chunks: the buffer's id, the first and the last.
    pub(crate) fn chunks(&self) -> (u64, u32, u32) {
        (self.sparse.id, self.first, self.last)
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        release(&mut registry(), self.sparse.id, self.first, self.last);
    }
}

/// Chunks `first` to `last` of buffer `id` count a user less (under [`SPARSE`]'s lock). One
/// left with none gives its piece back if it is not mapped (nothing on a queue maps it), else
/// stands idle from now.
fn release(r: &mut Registry, id: u64, first: u32, last: u32) {
    let Registry {
        buffers, to_map, ..
    } = r;
    let Some(entry) = buffers.get_mut(&id) else {
        return;
    };
    let now = crate::host::now_us();
    for c in first..=last {
        let Some(k) = entry.chunks.get_mut(&c) else {
            continue;
        };
        k.users = k.users.saturating_sub(1);
        if k.users > 0 {
            continue;
        }
        if k.mapped {
            k.idle_at = Some(now);
        } else {
            entry.chunks.remove(&c);
            to_map.remove(&(id, c));
            HELD[entry.class as usize].fetch_sub(entry.chunk, Ordering::Relaxed);
        }
    }
}

/// A mapping to send: tiles of `resource` from `tile`, `tiles` of them, to a heap's tiles from
/// the second of `heap`, or to NULL.
struct Op {
    resource: ID3D12Resource,
    tile: u32,
    tiles: u32,
    heap: Option<(ID3D12Heap, u32)>,
}

fn drain_dead_budgeted(
    dead: &mut VecDeque<u64>,
    limit: usize,
    mut drain_entry: impl FnMut(u64, usize) -> (usize, bool),
) -> usize {
    let mut unmapped = 0usize;
    while unmapped < limit
        && let Some(&id) = dead.front()
    {
        let (drained, empty) = drain_entry(id, limit - unmapped);
        unmapped += drained;
        if empty {
            dead.pop_front();
        } else {
            break;
        }
    }
    unmapped
}

fn use_copy_queue_for_class(copy_tiles: bool, class: Class) -> bool {
    copy_tiles && class == Class::Geometry
}

/// The buffers' queue operations, ahead of the lists of the submission being prepared
/// (`Host::submit`, under the submission lock): every taken chunk mapped; at a look
/// ([`LOOK_US`]) with the card short of room ([`ROOM`]) every chunk idle for
/// [`idle_grace_us`], and every mapped chunk of an ended buffer (bounded by
/// [`idle_unmap_batch`] when VRAM is calm), mapped to NULL, its piece going back once this
/// submission has finished (and an ended buffer with it once its last chunk unmaps).
pub(crate) fn send(host: &crate::host::Host) {
    let now = crate::host::now_us();
    let look = now >= LOOK_AT.load(Ordering::Relaxed);
    if !look && !PENDING.load(Ordering::Acquire) {
        return;
    }
    if look {
        LOOK_AT.store(now + LOOK_US, Ordering::Relaxed);
    }
    let grace = idle_grace_us();
    let unmap_limit = idle_unmap_batch();
    let copy_tiles = crate::host::copy_queue_tiles();
    let (mut gfx_maps, mut copy_maps, mut unmaps) = (Vec::new(), Vec::new(), Vec::new());
    let mut copy_map_ids: Vec<u64> = Vec::new();
    let mut unmapped_alive_ids: Vec<u64> = Vec::new();
    let mut copy_wait_fence = 0u64;
    let mut cross_remap_count = 0u64;
    let mut hit_idle_limit = false;
    let mut dead_unmaps = 0u64;
    let mut idle_unmaps = 0u64;
    // Whether a chunk of the pieces' buffers is among those mapped on the graphics queue.
    let mut geometry = false;
    // Whether any graphics-queue mapping or unmapping is of the pieces' buffers.
    let mut geometry_gfx_any = false;
    let mut back: Vec<crate::heaps::Tiles> = Vec::new();
    let mut ended: Vec<ID3D12Resource> = Vec::new();
    {
        let mut r = registry();
        let Registry {
            buffers,
            to_map,
            dead,
            ..
        } = &mut *r;
        for (id, c) in std::mem::take(to_map) {
            let Some(e) = buffers.get_mut(&id) else {
                continue;
            };
            let Some(k) = e.chunks.get_mut(&c) else {
                continue;
            };
            if k.mapped {
                continue;
            }
            k.mapped = true;
            let tiles = (e.chunk / TILE) as u32;
            let op = Op {
                resource: e.resource.clone(),
                tile: c * tiles,
                tiles,
                heap: Some((k.tiles.heap().clone(), (k.tiles.at() / TILE) as u32)),
            };
            if use_copy_queue_for_class(copy_tiles, e.class) {
                if e.last_unmap_fence > 0 {
                    cross_remap_count += 1;
                }
                copy_wait_fence = copy_wait_fence.max(e.last_unmap_fence);
                if !copy_map_ids.contains(&id) {
                    copy_map_ids.push(id);
                }
                copy_maps.push(op);
            } else {
                geometry |= e.class == Class::Geometry;
                geometry_gfx_any |= e.class == Class::Geometry;
                gfx_maps.push(op);
            }
            MAPPED[e.class as usize].fetch_add(1, Ordering::Relaxed);
            MAPS[e.class as usize].fetch_add(1, Ordering::Relaxed);
        }
        let mut unmapped = drain_dead_budgeted(dead, unmap_limit, |id, budget| {
            let Some(e) = buffers.get_mut(&id) else {
                return (0, true);
            };
            geometry_gfx_any |= e.class == Class::Geometry;
            let (tiles, class) = ((e.chunk / TILE) as u32, e.class as usize);
            let mut drained = 0usize;
            while drained < budget
                && let Some((c, k)) = e.chunks.pop_first()
            {
                unmaps.push(Op {
                    resource: e.resource.clone(),
                    tile: c * tiles,
                    tiles,
                    heap: None,
                });
                back.push(k.tiles);
                drained += 1;
                dead_unmaps += 1;
                MAPPED[class].fetch_sub(1, Ordering::Relaxed);
                UNMAPS[class].fetch_add(1, Ordering::Relaxed);
                HELD[class].fetch_sub(e.chunk, Ordering::Relaxed);
            }
            if e.chunks.is_empty() {
                if let Some(e) = buffers.remove(&id) {
                    RESERVED[class].fetch_sub(e.width, Ordering::Relaxed);
                    BUFFERS[class].fetch_sub(1, Ordering::Relaxed);
                    ended.push(e.resource);
                }
                (drained, true)
            } else {
                (drained, false)
            }
        });
        if look && unmaps_idle(crate::cardmem::room().1) {
            'entries: for (&id, e) in buffers.iter_mut().filter(|(_, e)| !e.dead) {
                let idle: Vec<u32> = (e.chunks.iter())
                    .filter(|(_, k)| k.mapped && k.users == 0)
                    .filter(|(_, k)| k.idle_at.is_some_and(|at| at.saturating_add(grace) <= now))
                    .map(|(&c, _)| c)
                    .collect();
                let (tiles, class) = ((e.chunk / TILE) as u32, e.class as usize);
                for c in idle {
                    if unmapped >= unmap_limit {
                        hit_idle_limit = true;
                        break 'entries;
                    }
                    let Some(k) = e.chunks.remove(&c) else {
                        continue;
                    };
                    geometry_gfx_any |= e.class == Class::Geometry;
                    unmaps.push(Op {
                        resource: e.resource.clone(),
                        tile: c * tiles,
                        tiles,
                        heap: None,
                    });
                    unmapped += 1;
                    idle_unmaps += 1;
                    if use_copy_queue_for_class(copy_tiles, e.class)
                        && !unmapped_alive_ids.contains(&id)
                    {
                        unmapped_alive_ids.push(id);
                    }
                    back.push(k.tiles);
                    MAPPED[class].fetch_sub(1, Ordering::Relaxed);
                    UNMAPS[class].fetch_add(1, Ordering::Relaxed);
                    HELD[class].fetch_sub(e.chunk, Ordering::Relaxed);
                }
            }
        }
        if hit_idle_limit {
            LOOK_AT.store(now, Ordering::Relaxed);
        }
        PENDING.store(
            !to_map.is_empty() || !dead.is_empty(),
            Ordering::Release,
        );
    }
    // The copy queue writes other chunks of the pieces' buffers while the graphics queue maps
    // or unmaps theirs. D3D12's debug layer calls a mapping of a resource while another queue
    // has writes to it in the air a race (message 1047; issue 698 saw 41 of them before a
    // page fault on an RX 9070 XT): the graphics queue goes behind the copies sent so far
    // first. The copy queue only waits for mappings signalled before this, so neither waits
    // for the other. `JAXE_TILES_AFTER_COPIES=0` leaves it out.
    if !unmaps.is_empty() || !gfx_maps.is_empty() || !copy_maps.is_empty() {
        SENDS.fetch_add(1, Ordering::Relaxed);
    }
    if hit_idle_limit {
        UNMAP_BATCH_LIMIT_HITS.fetch_add(1, Ordering::Relaxed);
    }
    if !unmaps.is_empty() {
        let total_unmaps = unmaps.len() as u64;
        UNMAP_SENDS.fetch_add(1, Ordering::Relaxed);
        UNMAPS_PER_SEND_MAX.fetch_max(total_unmaps, Ordering::Relaxed);
        UNMAPS_DEAD_TOTAL.fetch_add(dead_unmaps, Ordering::Relaxed);
        UNMAPS_IDLE_TOTAL.fetch_add(idle_unmaps, Ordering::Relaxed);
    }
    if cross_remap_count > 0 {
        let prev = REMAP_CROSS_SUBMISSION.fetch_add(cross_remap_count, Ordering::Relaxed);
        if prev == 0 {
            tracing::info!(
                count = cross_remap_count,
                wait_fence = copy_wait_fence,
                "sparse: cross-submission alive geometry buffer unmap->remap on copy queue"
            );
        }
    }
    if geometry_gfx_any && (!unmaps.is_empty() || !gfx_maps.is_empty()) && tiles_after_copies() {
        TILES_BEHIND_COPIES_WAITS.fetch_add(1, Ordering::Relaxed);
        host.tiles_behind_copies();
    }
    if !unmaps.is_empty() {
        host.tiles_send(true, |queue| update(queue, &mut unmaps));
        if copy_tiles && !unmapped_alive_ids.is_empty() {
            let fence_val = host.signal_tiles_fence();
            let mut r = registry();
            for &id in &unmapped_alive_ids {
                if let Some(e) = r.buffers.get_mut(&id) {
                    e.last_unmap_fence = e.last_unmap_fence.max(fence_val);
                }
            }
            if copy_map_ids.iter().any(|id| unmapped_alive_ids.contains(id)) {
                let prev = REMAP_SAME_SUBMISSION.fetch_add(1, Ordering::Relaxed);
                if prev == 0 {
                    tracing::info!(
                        fence_val,
                        "sparse: same-submission alive geometry buffer unmap->remap guarded by tiles_fence"
                    );
                }
                copy_wait_fence = copy_wait_fence.max(fence_val);
            }
        }
    }
    if !gfx_maps.is_empty() {
        GFX_QUEUE_MAP_OPS.fetch_add(gfx_maps.len() as u64, Ordering::Relaxed);
        host.tiles_send(false, |queue| update(queue, &mut gfx_maps));
        if !copy_tiles && geometry {
            host.geometry_tiles_sent();
        }
    }
    if !copy_maps.is_empty() {
        let n = copy_maps.len() as u64;
        let (used_copy, waited) =
            host.copy_tiles_send(copy_wait_fence, |queue| update(queue, &mut copy_maps));
        if used_copy {
            COPY_QUEUE_MAP_OPS.fetch_add(n, Ordering::Relaxed);
        } else {
            COPY_QUEUE_FALLBACK_OPS.fetch_add(n, Ordering::Relaxed);
        }
        if waited {
            COPY_WAIT_FOR_TILES_WAITS.fetch_add(1, Ordering::Relaxed);
        }
    }
    if look {
        let tick = DIAG_LOOK_TICKS.fetch_add(1, Ordering::Relaxed) + 1;
        if tick % 10 == 0 && SENDS.load(Ordering::Relaxed) > 0 {
            tracing::info!(
                sends = SENDS.load(Ordering::Relaxed),
                unmap_sends = UNMAP_SENDS.load(Ordering::Relaxed),
                unmaps_max = UNMAPS_PER_SEND_MAX.load(Ordering::Relaxed),
                unmaps_dead = UNMAPS_DEAD_TOTAL.load(Ordering::Relaxed),
                unmaps_idle = UNMAPS_IDLE_TOTAL.load(Ordering::Relaxed),
                batch_limit_hits = UNMAP_BATCH_LIMIT_HITS.load(Ordering::Relaxed),
                copy_map_ops = COPY_QUEUE_MAP_OPS.load(Ordering::Relaxed),
                copy_fallback_ops = COPY_QUEUE_FALLBACK_OPS.load(Ordering::Relaxed),
                gfx_map_ops = GFX_QUEUE_MAP_OPS.load(Ordering::Relaxed),
                tiles_behind_copies = TILES_BEHIND_COPIES_WAITS.load(Ordering::Relaxed),
                copy_wait_for_tiles = COPY_WAIT_FOR_TILES_WAITS.load(Ordering::Relaxed),
                remap_same_sub = REMAP_SAME_SUBMISSION.load(Ordering::Relaxed),
                remap_cross_sub = REMAP_CROSS_SUBMISSION.load(Ordering::Relaxed),
                pressure = u32::from(crate::cardmem::auto::level()),
                "sparse: queue/unmap diagnostics"
            );
        }
    }
    // The buffers before their pieces: no buffer left maps a piece given back.
    if !back.is_empty() || !ended.is_empty() {
        crate::host::retire((ended, back));
    }
}

/// Whether the pieces' mappings go behind the copy queue's writes ([`send`]): on unless
/// `JAXE_TILES_AFTER_COPIES=0`.
fn tiles_after_copies() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_TILES_AFTER_COPIES").map_or(true, |v| v.trim() != "0"))
}

/// `ops` on `queue`: one `UpdateTileMappings` a buffer and heap (to NULL: a buffer).
fn update(queue: &ID3D12CommandQueue, ops: &mut [Op]) {
    let key = |o: &Op| {
        (
            o.resource.as_raw() as usize,
            o.heap.as_ref().map_or(0, |h| h.0.as_raw() as usize),
        )
    };
    ops.sort_unstable_by_key(key);
    thread_local! {
        static SCRATCH: std::cell::RefCell<(
            Vec<D3D12_TILED_RESOURCE_COORDINATE>,
            Vec<D3D12_TILE_REGION_SIZE>,
            Vec<D3D12_TILE_RANGE_FLAGS>,
            Vec<u32>,
            Vec<u32>,
        )> = const { std::cell::RefCell::new((Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new())) };
    }
    SCRATCH.with_borrow_mut(|(coords, sizes, flags, offsets, counts)| {
        for group in ops.chunk_by(|a, b| key(a) == key(b)) {
            coords.clear();
            sizes.clear();
            flags.clear();
            offsets.clear();
            counts.clear();
            for o in group {
                coords.push(D3D12_TILED_RESOURCE_COORDINATE {
                    X: o.tile,
                    Y: 0,
                    Z: 0,
                    Subresource: 0,
                });
                sizes.push(D3D12_TILE_REGION_SIZE {
                    NumTiles: o.tiles,
                    UseBox: false.into(),
                    ..Default::default()
                });
                flags.push(if o.heap.is_some() {
                    D3D12_TILE_RANGE_FLAG_NONE
                } else {
                    D3D12_TILE_RANGE_FLAG_NULL
                });
                offsets.push(o.heap.as_ref().map_or(0, |h| h.1));
                counts.push(o.tiles);
            }
            let n = group.len() as u32;
            // SAFETY: our queue, a live reserved buffer and heap; arrays of `n` each; the regions lie
            // in the buffer and the heap ranges in the heap (pieces of it).
            unsafe {
                queue.UpdateTileMappings(
                    &group[0].resource,
                    n,
                    Some(coords.as_ptr()),
                    Some(sizes.as_ptr()),
                    group[0].heap.as_ref().map(|h| &h.0),
                    n,
                    Some(flags.as_ptr()),
                    Some(offsets.as_ptr()),
                    Some(counts.as_ptr()),
                    D3D12_TILE_MAPPING_FLAG_NONE,
                );
            }
        }
    });
}

/// A class's counts for the ray-tracing report.
#[cfg(feature = "diagnostics")]
pub(crate) struct Counts {
    /// The device's tiled resources tier (0: none, or not asked yet).
    pub(crate) tier: i32,
    /// Reserved buffers alive, their bytes, bytes with memory (chunks taken or mapped), chunks
    /// mapped.
    pub(crate) buffers: u64,
    pub(crate) reserved: u64,
    pub(crate) held: u64,
    pub(crate) mapped: u64,
    /// Since the start: buffers made whole in place of reserved ones, spans refused for want
    /// of heap memory.
    pub(crate) whole: u64,
    pub(crate) refused: u64,
    /// Since the last report: chunks mapped, unmapped.
    pub(crate) maps: u64,
    pub(crate) unmaps: u64,
}

/// [`Counts`] of `class` (the report takes those since the last).
#[cfg(feature = "diagnostics")]
pub(crate) fn counts(class: Class) -> Counts {
    let i = class as usize;
    let get = |a: &[AtomicU64; CLASSES]| a[i].load(Ordering::Relaxed);
    Counts {
        tier: TIER.load(Ordering::Relaxed).max(0),
        buffers: get(&BUFFERS),
        reserved: get(&RESERVED),
        held: get(&HELD),
        mapped: get(&MAPPED),
        whole: get(&WHOLE),
        refused: get(&REFUSED),
        maps: MAPS[i].swap(0, Ordering::Relaxed),
        unmaps: UNMAPS[i].swap(0, Ordering::Relaxed),
    }
}

/// A class's state for the ray-tracing line of a build without diagnostics (`crate::rt`, whose
/// report there is only in diagnostics builds): bytes reserved, bytes with memory, chunks
/// mapped, spans refused for want of heap memory, and chunks mapped and unmapped, all since the
/// start (nothing takes them back to 0 in such a build); and [`SENDS`].
#[cfg(not(feature = "diagnostics"))]
pub(crate) fn totals(class: Class) -> ([u64; 6], u64) {
    let i = class as usize;
    (
        [&RESERVED, &HELD, &MAPPED, &REFUSED, &MAPS, &UNMAPS].map(|a| a[i].load(Ordering::Relaxed)),
        SENDS.load(Ordering::Relaxed),
    )
}

#[cfg(test)]
mod span_tests {
    use super::{round_up_to_chunk, span_chunks};

    #[test]
    fn rounds_nonempty_width_without_overflow() {
        assert_eq!(round_up_to_chunk(0, 4), Some(4));
        assert_eq!(round_up_to_chunk(4, 4), Some(4));
        assert_eq!(round_up_to_chunk(5, 4), Some(8));
        assert_eq!(round_up_to_chunk(u64::MAX, 4), None);
        assert_eq!(round_up_to_chunk(1, 0), None);
    }

    #[test]
    fn span_uses_one_byte_for_zero_length_and_clamps_to_width() {
        assert_eq!(span_chunks(16, 4, 3, 0), Some((0, 0)));
        assert_eq!(span_chunks(16, 4, 3, 2), Some((0, 1)));
        assert_eq!(span_chunks(16, 4, 12, 100), Some((3, 3)));
        assert_eq!(span_chunks(16, 4, 16, 1), None);
    }

    #[test]
    fn overflowing_span_end_saturates_at_buffer_end() {
        assert_eq!(span_chunks(16, 4, 15, u64::MAX), Some((3, 3)));
        assert_eq!(span_chunks(16, 4, 8, u64::MAX), Some((2, 3)));
    }
}

#[test]
fn idle_chunks_are_unmapped_only_when_the_card_is_short_of_room() {
    assert!(unmaps_idle(None));
    assert!(unmaps_idle(Some(ROOM - 1)));
    assert!(!unmaps_idle(Some(ROOM)));
}

#[cfg(test)]
mod whole_tests {
    use super::{Class, reserved_at};
    use windows::Win32::Graphics::Direct3D12::*;

    #[test]
    fn rt_whole_makes_only_ray_tracing_buffers_whole() {
        let t4 = D3D12_TILED_RESOURCES_TIER_4.0;
        for class in [Class::Positions, Class::Structures, Class::Geometry] {
            assert!(reserved_at(class, t4, false));
        }
        assert!(!reserved_at(Class::Positions, t4, true));
        assert!(!reserved_at(Class::Structures, t4, true));
        assert!(reserved_at(Class::Geometry, t4, true));
    }

    #[test]
    fn each_class_needs_its_tier() {
        let (t1, t2) = (
            D3D12_TILED_RESOURCES_TIER_1.0,
            D3D12_TILED_RESOURCES_TIER_2.0,
        );
        assert!(reserved_at(Class::Structures, t1, false));
        assert!(reserved_at(Class::Positions, t1, false));
        assert!(!reserved_at(Class::Geometry, t1, false));
        assert!(reserved_at(Class::Geometry, t2, false));
        for class in [Class::Positions, Class::Structures, Class::Geometry] {
            assert!(!reserved_at(class, 0, false));
            assert!(!reserved_at(class, 0, true));
        }
    }
}

#[test]
#[ignore = "isolated D3D12 device with tiled buffers tier 2 or higher"]
fn polaris_whole_geometry_only_bypasses_legacy_geometry() {
    let h = crate::host::host().unwrap();
    assert!(tier(&h.device) >= D3D12_TILED_RESOURCES_TIER_2.0);
    let whole = crate::barriers::legacy::enabled()
        && !matches!(std::env::var("JAXE_POLARIS_WHOLE_GEOMETRY").as_deref(), Ok("0" | "off"));
    let make = |class| Sparse::new(4 * TILE, TILE, D3D12_RESOURCE_STATE_COMMON, class);
    assert_eq!(make(Class::Geometry).is_none(), whole);
    assert!(make(Class::Positions).is_some());
    assert_eq!(h.log_messages(), None);
}

#[cfg(test)]
mod copy_queue_tests {
    use super::{
        Class, IDLE_CALM_US, IDLE_PRESSURE_US, IDLE_UNMAP_BATCH_DEFAULT, drain_dead_budgeted,
        idle_grace_for, idle_unmap_batch_for, parse_sparse_idle_us, parse_sparse_unmap_batch,
        use_copy_queue_for_class,
    };
    use std::collections::{BTreeMap, VecDeque};

    #[test]
    fn sparse_idle_grace_respects_pressure_and_override() {
        assert_eq!(parse_sparse_idle_us(None), None);
        assert_eq!(parse_sparse_idle_us(Some("bad")), None);
        assert_eq!(parse_sparse_idle_us(Some("100")), Some(500_000));
        assert_eq!(parse_sparse_idle_us(Some("999999")), Some(300_000_000));
        assert_eq!(parse_sparse_idle_us(Some("15000")), Some(15_000_000));

        assert_eq!(IDLE_CALM_US, 2_000_000);
        assert_eq!(idle_grace_for(None, 0), IDLE_CALM_US);
        assert_eq!(idle_grace_for(None, 1), IDLE_PRESSURE_US);
        assert_eq!(idle_grace_for(None, 4), IDLE_PRESSURE_US);
        assert_eq!(idle_grace_for(Some(7_000_000), 0), 7_000_000);
        assert_eq!(idle_grace_for(Some(7_000_000), 3), 7_000_000);
    }

    #[test]
    fn sparse_unmap_batch_respects_pressure_and_override() {
        assert_eq!(parse_sparse_unmap_batch(None), None);
        assert_eq!(parse_sparse_unmap_batch(Some("bad")), None);
        assert_eq!(parse_sparse_unmap_batch(Some("0")), Some(usize::MAX));
        assert_eq!(parse_sparse_unmap_batch(Some("99999")), Some(4096));
        assert_eq!(parse_sparse_unmap_batch(Some("32")), Some(32));

        assert_eq!(idle_unmap_batch_for(None, 0), IDLE_UNMAP_BATCH_DEFAULT);
        assert_eq!(idle_unmap_batch_for(None, 1), usize::MAX);
        assert_eq!(idle_unmap_batch_for(None, 3), usize::MAX);
        assert_eq!(idle_unmap_batch_for(Some(8), 0), 8);
        assert_eq!(idle_unmap_batch_for(Some(8), 2), usize::MAX);
        assert_eq!(idle_unmap_batch_for(Some(usize::MAX), 0), usize::MAX);
    }

    #[test]
    fn dead_buffer_dribble_keeps_entry_until_empty_and_drains_all_under_pressure() {
        let mut buffers: BTreeMap<u64, BTreeMap<u32, ()>> = BTreeMap::new();
        buffers.insert(1, (0..20).map(|c| (c, ())).collect());
        buffers.insert(2, (0..10).map(|c| (c, ())).collect());
        let mut dead = VecDeque::from([1u64, 2u64]);
        let mut ended = Vec::new();

        let drain_test = |buffers: &mut BTreeMap<u64, BTreeMap<u32, ()>>,
                          ended: &mut Vec<u64>,
                          id: u64,
                          budget: usize| {
            let Some(chunks) = buffers.get_mut(&id) else {
                return (0, true);
            };
            let mut drained = 0usize;
            while drained < budget && chunks.pop_first().is_some() {
                drained += 1;
            }
            if chunks.is_empty() {
                buffers.remove(&id);
                ended.push(id);
                (drained, true)
            } else {
                (drained, false)
            }
        };

        let n1 = drain_dead_budgeted(&mut dead, 16, |id, b| {
            drain_test(&mut buffers, &mut ended, id, b)
        });
        assert_eq!(n1, 16);
        assert_eq!(dead, VecDeque::from([1u64, 2u64]));
        assert_eq!(buffers.get(&1).map(BTreeMap::len), Some(4));
        assert_eq!(buffers.get(&2).map(BTreeMap::len), Some(10));
        assert!(ended.is_empty());

        let n2 = drain_dead_budgeted(&mut dead, 16, |id, b| {
            drain_test(&mut buffers, &mut ended, id, b)
        });
        assert_eq!(n2, 14);
        assert!(dead.is_empty());
        assert!(buffers.is_empty());
        assert_eq!(ended, vec![1, 2]);

        buffers.insert(3, (0..50).map(|c| (c, ())).collect());
        dead.push_back(3);
        let mut ended_p = Vec::new();
        let np = drain_dead_budgeted(&mut dead, usize::MAX, |id, b| {
            drain_test(&mut buffers, &mut ended_p, id, b)
        });
        assert_eq!(np, 50);
        assert!(dead.is_empty());
        assert!(buffers.is_empty());
        assert_eq!(ended_p, vec![3]);
    }

    #[test]
    fn copy_queue_tiles_only_routes_geometry_class() {
        assert!(use_copy_queue_for_class(true, Class::Geometry));
        assert!(!use_copy_queue_for_class(true, Class::Structures));
        assert!(!use_copy_queue_for_class(true, Class::Positions));
        assert!(!use_copy_queue_for_class(false, Class::Geometry));
        assert!(!use_copy_queue_for_class(false, Class::Structures));
        assert!(!use_copy_queue_for_class(false, Class::Positions));
    }

    #[test]
    fn copy_queue_tiles_env_parsing() {
        use crate::host::parse_copy_queue_tiles;
        assert!(parse_copy_queue_tiles(None));
        assert!(parse_copy_queue_tiles(Some("1")));
        assert!(parse_copy_queue_tiles(Some("on")));
        assert!(parse_copy_queue_tiles(Some("true")));
        assert!(!parse_copy_queue_tiles(Some("0")));
        assert!(!parse_copy_queue_tiles(Some("off")));
        assert!(!parse_copy_queue_tiles(Some("FALSE")));
        assert!(!parse_copy_queue_tiles(Some("no")));
        assert!(!parse_copy_queue_tiles(Some("  0 ")));
    }
}
