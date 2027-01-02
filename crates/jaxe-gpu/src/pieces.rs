//! Buffers of streamed memory on the card: pieces of the layer's own
//! buffers, named by addresses of the layer's.
//!
//! **What the title does.** A buffer object (`rage_gpu_buffer`) holds its
//! CPU memory at +0x18 and the address the GPU reads at +0x38 (for bind & 4
//! a constant-view record made from it). The title's `gbuf_create_resource`
//! is the one writer of both for the buffers it creates and those placed in
//! a streamed resource; on the console the two are the same bytes. The
//! streaming allocator's arena (`crate::pager`) holds the system copy of
//! every streamed buffer: the bytes the loader read, final from the place
//! to the release (`crate::streamed`), and a vertex copy's bytes, written
//! at each of its fills.
//!
//! **What is done with it.** The front end replaces `gbuf_create_resource`
//! (`apps/jaxe` `pieces.rs`): a buffer whose memory lies in the arena
//! gets a piece here ([`make`]), its +0x18 stays the system copy and its
//! +0x38 is the piece's address, and the title's readers of +0x38 as a GPU
//! address (the root view setters, the ray-tracing geometry, its views and
//! resource objects, made from it by the title's own callers) name the
//! piece. Its readers of +0x18 as one are rewritten to read +0x38.
//!
//! - **The address.** A range the front end reserves beside the arena at
//!   start-up, by the same call, and never backs with memory ([`open`]): a
//!   piece's address is a number under the title's 40 bits, held wherever
//!   the title and the layer hold a title address (views, records, the
//!   raw-view directory), told apart by a range test ([`holds`]), and a CPU
//!   access through one faults at once. Each [`LARGE`] bytes of the range
//!   is a slot: a large buffer's, or one of an own buffer's.
//! - **The buffers.** Large buffers: buffers on the card of [`LARGE`]
//!   bytes (one raw-view section, `crate::memory`), which shaders may write
//!   (the compute graph's constants are written by programs). RDNA 4 can
//!   prepare direct buffers at [`open`]. Other buffers grow on demand.
//!   If legacy committed geometry runs out of memory, a smaller buffer can
//!   occupy the same slot. Pieces leave [`TAIL`] bytes unused, so a
//!   read rounded up past a piece at the end (a constant view's size to
//!   256, the packed indices' estimate) stays inside the buffer. A piece
//!   over half of one gets a committed buffer of its own, of its size and
//!   the tail.
//! - **Direct buffers** allow initial writes straight into mapped card
//!   memory. Refills still copy. On RDNA 4, once the startup supply runs
//!   out, all further growth uses the copy path below.
//! - **A large copy destination** is where its pieces lie. The buffer is a
//!   reserved one (`crate::sparse`, class `Geometry`), its memory mapped in
//!   chunks of [`CHUNK`]: a piece holds the chunks it lies on from its
//!   making until its space is free again, and a chunk no piece holds is
//!   unmapped after the reserved buffers' idle time. So the card holds the
//!   pieces' bytes on [`CHUNK`], not [`LARGE`] bytes a buffer: a drive as a
//!   Series S had 611 MB of pieces in four large buffers, 1,024 MB. Pieces
//!   are placed first fit, which keeps them low and the chunks few. Where
//!   the host cannot do it (`crate::sparse` has from which tier and why)
//!   the buffer is committed whole.
//! - **A piece** is a range of one: on 256 bytes (a constant view's
//!   alignment), its length the buffer's count times stride rounded up to
//!   256. Free space per large buffer: a first-fit list in 256-byte units.
//! - **Bytes up.** At the making the system copy's bytes are read into
//!   upload memory on the making thread (a placed buffer's are final then);
//!   a vertex copy's go up again at each fill ([`filled`]). The copies go
//!   to the copy queue ahead of the next host submission, which runs behind
//!   them (`Host::pieces_send`, [`take`]). Upload bytes waiting are bounded
//!   ([`MOST`]): a making past the bound waits for a submission to take
//!   them, at most a second. The table's lock protects the table: upload
//!   memory is made with no lock held and installed under the lock
//!   afterwards ([`upload`]).
//! - **A piece lives as long as its buffer object.** It is made where the
//!   title makes the object's resource (`gbuf_create_resource`) and
//!   released where the title ends it: `gbuf_release`, which every buffer
//!   class's destructor reaches while the object has memory or a resource,
//!   and which the title also calls on an object it will make again
//!   ([`ended`], told by the front end's detour). Some placed objects the
//!   title never ends: their headers are file data in a chunk, gone when
//!   the chunk is used again.
//!   Those are released
//!   with the system copy: every piece whose system range meets memory the
//!   streaming allocator takes back, a block or a small page's slots
//!   (`crate::pager`, [`released`]), whatever the memory was handed out
//!   for. A released piece's space, and an own buffer's slots, are free
//!   again once the host submissions started before the release have
//!   finished. The title releases memory and waits for no GPU work, and
//!   nothing of its ties a release to the lists that name the buffer:
//!   a list it recorded before a release and sends after the rest reads
//!   what the space holds by then, as the console's card reads memory the
//!   title has freed.
//! - **Several buffer objects over the same bytes.** The title makes more
//!   than one buffer object over one range, or over a part of another's (a
//!   geometry's vertex buffer and its meshlet descriptors' buffers; the
//!   instance lists of map data, each a part of the data another object
//!   holds). Each object has a piece of its own, with the bytes as they
//!   are at its making: nothing is concluded from two objects' addresses
//!   meeting, as nothing tells whether the earlier one is still the
//!   title's. The title's CPU code writes no placed buffer's bytes after
//!   the load, so the copies are equal; a program's write through one
//!   object is not seen through another (the compute graph's constants,
//!   the one place the title does that, name their source's piece:
//!   [`alias_source`]). The makings over bytes a live piece has are
//!   counted, with those bytes.
//! - **Found** by address (a bind; the layer's reads, [`system`]), by
//!   system range (the release, the fills) and by buffer object (the
//!   compute graph's constants, [`alias_source`]).
//!
//! **A bind.** Each large or own buffer has one host copy object
//! (`Shadow::pieces`), owned (the card's memory is the only holder) and
//! never refreshed; `crate::shadow` `found` answers an address in the range
//! with it ([`answer`]) before anything else, so every path that reaches
//! the card through a title address serves pieces with no change. Shader
//! writes declared into one mark the piece ([`gpu_written`]): it is the
//! GPU's from then on, and nothing is copied back.
//!
//! **Where the layer itself reads or writes memory at an address it was
//! given**, a piece's address is not memory. A read goes to the piece's
//! system copy ([`readable`]), counted when a program was declared to
//! write the piece; a write is refused and counted ([`refused`]); none is
//! expected. A copy to or from a piece is made on the card (`crate::list`
//! `copy_owned`).
//!
//! Diagnostics builds count it in the frame lines ([`report`]), with the
//! title's premises the design rests on.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use crate::shadow::Shadow;

mod ready;
#[cfg(feature = "bench")]
pub(crate) use ready::report as report_queue;

/// A large buffer's bytes, and a slot of the address range.
pub(crate) const LARGE: u64 = 256 << 20;
/// The bytes at the end of every buffer no piece takes.
const TAIL: u64 = 1 << 20;
/// A piece's alignment and unit.
const UNIT: u64 = 256;
/// A piece over this many bytes gets a buffer of its own.
const OWN: u64 = LARGE / 2;
/// The bytes of a large buffer that get their memory together: large enough
/// that the pieces made and released each frame map and unmap few of them
/// (a mapping is an operation on the graphics queue, which the copy queue
/// then waits for: `Host::copies_behind_tiles`), small against what a
/// buffer holds.
const CHUNK: u64 = 4 << 20;

/// The chunk of this run: `JAXE_GEOMETRY_CHUNK_MB` (1, 2 or 4), or 1 MiB on
/// the NVIDIA 4 GB trial and [`CHUNK`] on any other. A smaller one holds less of the
/// card's memory beyond the live pieces, for more mappings. From
/// nerr-kodachrome (kodachromez) patch 15 by way of dilih's `pieces.rs`,
/// GPL-3.0-or-later.
fn chunk() -> u64 {
    static CHOSEN: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *CHOSEN.get_or_init(|| {
        if !jaxe_shader::native::nvidia_4gb() { return CHUNK; }
        let asked = std::env::var("JAXE_GEOMETRY_CHUNK_MB").ok();
        let chunk = chunk_of(asked.as_deref(), true);
        tracing::info!(
            mib = chunk >> 20,
            "pieces: the large buffers' memory mapped in chunks of this size (JAXE_GEOMETRY_CHUNK_MB)"
        );
        chunk
    })
}

fn chunk_of(asked: Option<&str>, nvidia: bool) -> u64 {
    match asked.map(str::trim) {
        Some("1") => 1 << 20,
        Some("2") => 2 << 20,
        Some("4") => CHUNK,
        _ if nvidia => 1 << 20,
        _ => CHUNK,
    }
}

#[cfg(test)]
#[test]
fn the_geometry_chunk_is_small_on_nvidia_and_as_asked() {
    assert_eq!((chunk_of(None, true), chunk_of(None, false)), (1 << 20, CHUNK));
    assert_eq!((chunk_of(Some("4"), true), chunk_of(Some(" 2 "), false)), (CHUNK, 2 << 20));
    assert_eq!(chunk_of(Some("3"), false), CHUNK);
}
/// Upload memory is cut from buffers of this size; a request over
/// [`OWN_UPLOAD`] gets a buffer of its own.
const UPLOAD: u64 = 32 << 20;
const OWN_UPLOAD: u64 = 8 << 20;
/// The most upload bytes that wait for a submission before a making waits.
const MOST: u64 = 256 << 20;
/// The arena's bytes one entry of the index by system copy stands for.
const REACH: usize = 1 << 16;

/// The reserved range: start and length (0 before [`open`]).
static RANGE: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// The address range `[base, base + len)` was reserved for pieces (by the
/// front end, beside the arena, before the title runs).
pub fn open(base: usize, len: usize) {
    let slots = len as u64 / LARGE;
    // The pager has not published the window yet. Do any slow driver work
    // here, before taking the piece registry or exposing its address range.
    let mappings = Mappings::prepare(slots);
    state().get_or_insert_with(State::default).mappings = mappings;
    *SHADOWS.write() = vec![None; slots as usize];
    RANGE[0].store(base as u64, Relaxed);
    RANGE[1].store(slots * LARGE, Relaxed);
    tracing::debug!(
        base = format_args!("{base:#x}"),
        len = format_args!("{:#x}", slots * LARGE),
        slots,
        "pieces: buffers of streamed memory are named by addresses in this range"
    );
}

/// The address range could not be reserved: no buffer gets a piece (said).
pub fn not_reserved(len: usize) {
    tracing::warn!(
        len = format_args!("{len:#x}"),
        "pieces: their address range could not be reserved; streamed buffers are served from title memory"
    );
}

/// Whether `[at, at + len)` starts in the range of pieces' addresses.
#[inline]
pub fn holds(at: u64, len: u64) -> bool {
    let _ = len;
    let (base, size) = (RANGE[0].load(Relaxed), RANGE[1].load(Relaxed));
    at.wrapping_sub(base) < size
}

/// The classes of buffer objects a piece is counted by: the vtables of a
/// buffer placed in a streamed resource (`gbuf_place_from_resource`) and of
/// a vertex buffer (`gbuf_vertex_buffer_create`; in the arena, a vertex
/// copy's). Set by the front end before the title runs.
static CLASSES: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

pub fn classes(placed: usize, vertex: usize) {
    CLASSES[0].store(placed, Relaxed);
    CLASSES[1].store(vertex, Relaxed);
}

/// A piece's kind, by its buffer object's class; for the report only.
/// The class of placed buffers is also that of the title's plain buffer
/// objects whose bind has no vertex, index or constant bit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Placed = 0,
    VertexCopy = 1,
    Other = 2,
}

#[cfg(feature = "diagnostics")]
const KINDS: [&str; 3] = ["placed", "vertex copy", "other"];

fn kind_of(vtable: usize) -> Kind {
    if vtable != 0 && vtable == CLASSES[0].load(Relaxed) {
        Kind::Placed
    } else if vtable != 0 && vtable == CLASSES[1].load(Relaxed) {
        Kind::VertexCopy
    } else {
        Kind::Other
    }
}

mod packed;

struct Piece {
    /// Which making this is (a copy queued for an older one is dropped).
    id: u64,
    /// The slot of its buffer, its offset there and its bytes (on 256).
    slot: u32,
    offset: u64,
    len: u64,
    /// The system copy: the buffer object's memory, and the bytes it uses
    /// (count x stride).
    system: usize,
    used: usize,
    object: usize,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    bind: u16,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    kind: Kind,
    /// A program was declared to write it.
    written: bool,
    // Eligibility for immutable geometry ends permanently on the first refill.
    initial_upload: bool,
    // All format 53 decoder reads at offset zero fit the initial upload.
    packed_verified: bool,
    refilled: bool,
    /// The chunks of its buffer it lies on, where the buffer is a reserved
    /// one: they keep their memory while this is held.
    span: Option<crate::sparse::Span>,
    /// A bind was answered from it (diagnostics).
    #[cfg(feature = "diagnostics")]
    bound: bool,
}

// Only a single, fully uploaded, immutable piece qualifies. Padding belongs
// to the allocator and the whole slot can contain many unrelated meshes.
pub(crate) fn static_input(
    at: u64,
    len: u64,
    packed_index: impl FnOnce() -> bool,
) -> Result<(u64, bool), crate::rt::SourceMiss> {
    let g = STATE.try_lock().map_err(|_| crate::rt::SourceMiss::PieceBusy)?;
    checked_input(g.as_ref(), at, len, packed_index)
}

type InputProof = Result<(u64, bool), crate::rt::SourceMiss>;

/// Cheap rejection at retirement, never authorization for reuse. The pager
/// releases pieces first, and a replacement at the same address gets a new
/// ID. Check all inputs under one try-lock, outside the RT map/cache locks.
pub(crate) fn retained_sources_live(inputs: &[(u64, u64, u64)]) -> Option<bool> {
    let g = STATE.try_lock().ok()?;
    Some(!inputs.is_empty() && inputs.iter().all(|&(id, at, _)| {
        g.as_ref().and_then(|s| s.at(at)).is_some_and(|(_, p)| {
            p.id == id && matches!(p.kind, Kind::Placed) && p.initial_upload
                && !p.written && !p.refilled
        })
    }))
}

/// A vertex and index pair from the same piece registry. Hold one try-lock
/// only for the two lookups. The caller handles the first error in order.
pub(crate) fn static_pair(
    [(a, na), (b, nb)]: [(u64, u64); 2],
    packed: impl Fn(usize) -> bool,
) -> [InputProof; 2] {
    use crate::gpu_cost::gates;
    let check = |s: Option<&State>, precomputed: Option<[bool; 2]>| {
        let proof = |slot: usize| precomputed.map_or_else(|| packed(slot), |p| p[slot]);
        let first = checked_input(s, a, na, || proof(0));
        if first.is_err() {
            return [first; 2];
        }
        [first, checked_input(s, b, nb, || proof(1))]
    };
    if let Ok(g) = STATE.try_lock() {
        return check(g.as_ref(), None);
    }
    // On contention, move decoder-slot classification outside the lock and
    // make just one more nonblocking attempt. Never reuse an earlier ID.
    gates::note(&gates::PAIR_BUSY);
    let slots = [packed(0), packed(1)];
    let Ok(g) = STATE.try_lock() else {
        return [Err(crate::rt::SourceMiss::PieceBusy); 2];
    };
    let result = check(g.as_ref(), Some(slots));
    drop(g);
    if matches!(result, [Ok(_), Ok(_)]) {
        gates::note(&gates::PAIR_RECOVERED);
    }
    result
}

// Keep all source identities for a small static geometry under a single
// registry read. Never wait for a streaming thread or take the RT map lock
// here. The guard must be dropped before constructing or comparing a recipe.
pub(crate) struct StaticInputs(std::sync::MutexGuard<'static, Option<State>>);

impl StaticInputs {
    pub(crate) fn acquire() -> Option<Self> {
        for _ in 0..3 {
            match STATE.try_lock() {
                Ok(g) => return Some(Self(g)),
                Err(std::sync::TryLockError::WouldBlock) => std::hint::spin_loop(),
                Err(std::sync::TryLockError::Poisoned(_)) => break,
            }
        }
        None
    }

    pub(crate) fn check(
        &self,
        at: u64,
        len: u64,
        packed_index: impl FnOnce() -> bool,
    ) -> InputProof {
        checked_input(self.0.as_ref(), at, len, packed_index)
    }
}

fn checked_input(
    state: Option<&State>,
    at: u64,
    len: u64,
    packed_index: impl FnOnce() -> bool,
) -> InputProof {
    use crate::rt::SourceMiss::*;
    let (&base, p) = state.and_then(|s| s.at(at)).ok_or(PieceMissing)?;
    match p.kind {
        Kind::Placed => {}
        Kind::VertexCopy => return Err(PieceVertex),
        Kind::Other => return Err(PieceOther),
    }
    if !p.initial_upload {
        Err(PieceUnuploaded)
    } else if p.written {
        Err(PieceWritten)
    } else if p.refilled {
        Err(PieceRefilled)
    } else if len == 0 {
        Err(PieceRange)
    } else if (at - base).checked_add(len).is_some_and(|end| end <= p.used as u64) {
        Ok((p.id, false))
    } else if at == base && p.packed_verified && packed_index() {
        // Only the static recipe may use this proof. Never change the copy
        // range, physical allocation, or the bounds of an ordinary input.
        Ok((p.id, true))
    } else {
        Err(PieceRange)
    }
}

#[test]
#[ignore = "isolated piece registry"]
fn paired_static_inputs_reject_busy_and_changed_sources_without_waiting() {
    use crate::rt::SourceMiss::{PieceBusy, PieceRange, PieceWritten};
    let pair = [(0x20000, 36), (0x20100, 36)];
    test_static_piece(pair[0].0, 7, None);
    test_static_piece(pair[1].0, 8, None);
    let inputs = [(7, pair[0].0, 36), (8, pair[1].0, 36)];
    assert_eq!(retained_sources_live(&inputs), Some(true));
    assert_eq!(retained_sources_live(&[(6, pair[0].0, 36)]), Some(false));
    assert_eq!(retained_sources_live(&[]), Some(false));
    let held = state();
    assert_eq!(retained_sources_live(&inputs), None);
    assert_eq!(static_pair(pair, |_| false), [Err(PieceBusy); 2]);
    drop(held);
    let transient = std::cell::RefCell::new(Some(state()));
    assert_eq!(static_pair(pair, |_| {
        drop(transient.borrow_mut().take());
        false
    }), [Ok((7, false)), Ok((8, false))]);
    assert_eq!(static_pair(pair, |_| false), [Ok((7, false)), Ok((8, false))]);
    assert_eq!(static_pair([pair[0], (pair[1].0, 37)], |_| false)[1], Err(PieceRange));
    gpu_written(pair[1].0, 36);
    assert_eq!(retained_sources_live(&inputs), Some(false));
    assert_eq!(static_pair(pair, |_| false), [Ok((7, false)), Err(PieceWritten)]);
}

#[cfg(test)]
pub(crate) fn release_test_source(at: u64, system: usize) {
    // Let the real pager release path find this isolated registry fixture.
    {
        let mut guard = state();
        let s = guard.as_mut().unwrap();
        s.pieces.get_mut(&at).unwrap().system = system;
        s.by_system.entry(system / REACH).or_default().push(at);
    }
    let end = RANGE[1].swap(at + UNIT, Relaxed);
    released(system, 1);
    RANGE[1].store(end, Relaxed);
}

#[cfg(test)]
pub(crate) fn test_static_piece(at: u64, id: u64, indices: Option<&[u8]>) {
    state().get_or_insert_with(State::default).pieces.insert(at, Piece {
        id,
        slot: 0,
        offset: 0,
        len: UNIT,
        system: 0,
        used: indices.map_or(36, <[u8]>::len),
        object: 0,
        bind: 0,
        kind: Kind::Placed,
        written: false,
        initial_upload: true,
        packed_verified: indices.is_some_and(|bytes| {
            packed::snapshot(bytes.as_ptr() as usize, bytes.len()).is_some()
        }),
        refilled: false,
        span: None,
        #[cfg(feature = "diagnostics")]
        bound: false,
    });
}

impl Piece {
    fn meets(&self, a: usize, b: usize) -> bool {
        self.system < b && a < self.system + self.used.max(1)
    }
}

/// A buffer of pieces: a large one (its free units) or one of its own.
struct Buffer {
    resource: ID3D12Resource,
    /// The slots it takes.
    slots: u32,
    /// A large buffer's free units: first unit → units, apart.
    free: Option<BTreeMap<u32, u32>>,
    /// A large buffer that is a reserved one: its memory follows its
    /// pieces' spans.
    sparse: Option<Arc<crate::sparse::Sparse>>,
    /// Where the CPU writes it, a buffer in a GPU upload heap ([`Mappings`]):
    /// a making's bytes go there at once, with no copy.
    mapped: Option<*mut u8>,
}

/// What waits for the submissions started at a release to finish.
enum Rest {
    /// Units of a large buffer, with the chunks the piece held: a list
    /// started before the release may still read them.
    Units(u32, u32, u32, Option<crate::sparse::Span>),
    /// An own buffer's slots.
    Own(u32),
}

struct Upload {
    buffer: ID3D12Resource,
    data: *mut u8,
    used: u64,
}

type Mapping = (ID3D12Resource, *mut u8);

/// Mapping a committed GPU upload buffer can stall other geometry users.
/// Never replenish the RDNA 4 pool during play.
#[derive(Default)]
enum Mappings {
    #[default]
    Disabled,
    OnDemand,
    Prepared(Vec<Mapping>),
}

fn pool_blocks(slots: u64, target: u64, used: u64) -> usize {
    // At most 1 GiB and one twelfth of the effective memory target. Leave
    // the 2 GiB of free space that lets idle sparse mappings stay resident.
    let available = target.saturating_sub(used).saturating_sub(2 << 30);
    slots.min(4).min((target / 12).min(available) / LARGE) as usize
}

impl Mappings {
    fn prepare(slots: u64) -> Self {
        let asked = std::env::var("JAXE_PIECES_DIRECT")
            .is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true"));
        if slots == 0 || !asked {
            return Self::Disabled;
        }
        let Some(host) = crate::host::host().filter(|h| h.gpu_upload_supported()) else {
            tracing::warn!("JAXE_PIECES_DIRECT: GPU uploads unavailable or disabled, using the copy queue");
            return Self::Disabled;
        };
        tracing::info!("JAXE_PIECES_DIRECT: requesting direct geometry uploads where allocation and budget allow");
        if !host.is_rdna4() {
            return Self::OnDemand;
        }
        let started = std::time::Instant::now();
        let limit = crate::cardmem::figures().map_or(0, |f| pool_blocks(slots, f.target(), f.used));
        let mut blocks = Vec::with_capacity(limit);
        for _ in 0..limit {
            // card_mapped_buffer_as also checks the user's upload reserve
            // against current DXGI usage on each allocation.
            if crate::cardmem::auto::level() != 0
                || crate::cardmem::auto::block_pool_growth()
                || crate::cardmem::figures().is_none_or(|f| pool_blocks(slots, f.target(), f.used) == 0)
            {
                break;
            }
            let Some(block) = host.card_mapped_buffer_as(crate::hostmem::Pool::Geometry, LARGE, true)
            else {
                break;
            };
            blocks.push(block);
        }
        tracing::info!(
            limit,
            prepared = blocks.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "geometry startup pool"
        );
        Self::Prepared(blocks)
    }

    fn take(&mut self, host: &crate::host::Host, size: u64, large: bool) -> Option<Mapping> {
        match self {
            Self::Disabled => None,
            Self::OnDemand => host.card_mapped_buffer_as(crate::hostmem::Pool::Geometry, size, true),
            // Own buffers can exceed a block. They always take the regular
            // committed copy path, even if a spare happens to be available.
            Self::Prepared(blocks) if large && size == LARGE => {
                let block = blocks.pop();
                #[cfg(feature = "bench")]
                tracing::info!(direct = block.is_some(), remaining = blocks.len(), "geometry growth");
                block
            }
            Self::Prepared(_) => None,
        }
    }
}

/// Pressure may reclaim only unused mappings, never a published buffer.
/// A busy registry can wait until the next trim. Release COM objects outside it.
pub(crate) fn trim_unused_mappings() {
    let unused = {
        let Ok(mut guard) = STATE.try_lock() else { return };
        let Some(State { mappings: Mappings::Prepared(blocks), .. }) = guard.as_mut() else {
            return;
        };
        std::mem::take(blocks)
    };
    let bytes = unused.len() as u64 * LARGE;
    drop(unused);
    crate::cardmem::auto::released(bytes);
}

#[test]
fn geometry_pool_respects_slots_budget_and_resident_headroom() {
    const GIB: u64 = 1 << 30;
    assert_eq!(pool_blocks(0, 16 * GIB, 0), 0);
    assert_eq!(pool_blocks(1, 16 * GIB, 0), 1);
    assert_eq!(pool_blocks(32, 24 * GIB, 0), 4);
    assert_eq!(pool_blocks(32, 6 * GIB, 0), 2);
    assert_eq!(pool_blocks(32, 6 * GIB, 4 * GIB - LARGE), 1);
    assert_eq!(pool_blocks(32, 6 * GIB, 4 * GIB - LARGE + 1), 0);
    assert_eq!(pool_blocks(32, GIB, 2 * GIB), 0);
    assert_eq!(pool_blocks(32, 0, 0), 0);
}

#[derive(Default)]
struct State {
    mappings: Mappings,
    /// By first slot.
    buffers: BTreeMap<u32, Buffer>,
    /// Slots taken, by any buffer.
    taken: Vec<bool>,
    /// By address.
    pieces: BTreeMap<u64, Piece>,
    /// By each [`REACH`] bytes of the arena its system copy meets (pieces'
    /// system ranges may meet each other's).
    by_system: HashMap<usize, Vec<u64>>,
    /// A buffer object's piece.
    by_object: HashMap<usize, u64>,
    resting: VecDeque<(u64, Rest)>,
    /// Copies waiting for the next submission, and their bytes.
    copies: Vec<crate::host::CopyUp>,
    bytes: u64,
    upload: Option<Upload>,
    next_id: u64,
    large_made: u64,
    own_made: u64,
}
// SAFETY: D3D12 objects are free-threaded; the upload mapping is written
// only by the thread that cut its range.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Signalled when a submission took what waited.
static DRAINED: Condvar = Condvar::new();

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The host copy object of each slot (an own buffer's in each of its
/// slots), read at every bind without the state's lock.
static SHADOWS: crate::readers::Table<Vec<Option<Arc<Shadow>>>> =
    crate::readers::Table::new(Vec::new());

fn slot_of(address: u64) -> u32 {
    ((address - RANGE[0].load(Relaxed)) / LARGE) as u32
}

fn slot_address(slot: u32) -> u64 {
    RANGE[0].load(Relaxed) + u64::from(slot) * LARGE
}

impl State {
    /// The piece holding `address`.
    fn at(&self, address: u64) -> Option<(&u64, &Piece)> {
        self.pieces
            .range(..=address)
            .next_back()
            .filter(|(a, p)| address < **a + p.len.max(UNIT))
    }

    /// Live pieces whose system range meets `[a, b)`, by address.
    fn meeting(&self, a: usize, b: usize) -> Vec<u64> {
        let mut found = Vec::new();
        for part in a / REACH..=(b.max(a + 1) - 1) / REACH {
            let Some(there) = self.by_system.get(&part) else {
                continue;
            };
            found.extend(
                there
                    .iter()
                    .copied()
                    .filter(|address| self.pieces.get(address).is_some_and(|p| p.meets(a, b))),
            );
        }
        found.sort_unstable();
        found.dedup();
        found
    }

    /// What waited for submissions that have now finished is free again.
    fn settle(&mut self) {
        let finished = crate::host::submissions().1;
        while self.resting.front().is_some_and(|r| r.0 <= finished) {
            let Some((_, rest)) = self.resting.pop_front() else {
                break;
            };
            add(SETTLED, 1);
            match rest {
                Rest::Units(slot, first, n, span) => {
                    if let Some(free) = self.buffers.get_mut(&slot).and_then(|b| b.free.as_mut()) {
                        give(free, first, n);
                    }
                    drop(span);
                }
                Rest::Own(slot) => {
                    if let Some(b) = self.buffers.remove(&slot) {
                        let mut shadows = SHADOWS.write();
                        for s in slot..slot + b.slots {
                            self.taken[s as usize] = false;
                            if let Some(e) = shadows.get_mut(s as usize) {
                                *e = None;
                            }
                        }
                        // Views staged there answer no more.
                        let start = slot_address(slot);
                        crate::descriptor::stage::changed(
                            start,
                            start + u64::from(b.slots) * LARGE,
                        );
                        // Lists not yet run that still hold the host copy
                        // keep the buffer.
                        drop(b);
                    }
                }
            }
        }
    }

    /// The first run of `n` free slots.
    fn free_slots(&self, n: u32) -> Option<u32> {
        let mut run = 0;
        for (i, &t) in self.taken.iter().enumerate() {
            run = if t { 0 } else { run + 1 };
            if run == n {
                return Some(i as u32 + 1 - n);
            }
        }
        None
    }

    /// A buffer of `slots` slots, `size` bytes, its host copy over its
    /// slots' addresses. A shared buffer must fit its first piece and the tail.
    fn new_buffer(&mut self, slots: u32, mut size: u64, first_piece: Option<u64>) -> Option<u32> {
        let large = first_piece.is_some();
        if self.taken.is_empty() {
            self.taken = vec![false; (RANGE[1].load(Relaxed) / LARGE) as usize];
        }
        let Some(slot) = self.free_slots(slots) else {
            add(NO_SLOT, 1);
            said_once(
                &SAID_SLOTS,
                "pieces: their address range is full; buffers made from now on are served from title memory (said once; counted)",
            );
            return None;
        };
        let host = crate::host::host()?;
        // A large buffer is a reserved one where the host can (module
        // comment): in the common state, as a committed one is.
        let mapped = self.mappings.take(host, size, large);
        let sparse = if large && mapped.is_none() {
            let sparse = crate::sparse::Sparse::new(
                size,
                chunk(),
                windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON,
                crate::sparse::Class::Geometry,
            );
            if sparse.is_none() {
                crate::sparse::whole(crate::sparse::Class::Geometry);
            }
            sparse
        } else {
            None
        };
        let resource = match (&sparse, &mapped) {
            (_, Some((r, _))) => {
                crate::host::note_buffer(
                    "streamed geometry's pieces, in a GPU upload heap",
                    r,
                    size,
                );
                Some(r.clone())
            }
            (Some(s), None) => {
                crate::host::note_buffer(
                    "streamed geometry's pieces, reserved",
                    s.resource(),
                    size,
                );
                Some(s.resource().clone())
            }
            (None, None) => {
                let allocate = |bytes| host.try_uav_buffer(crate::hostmem::Pool::Geometry, bytes);
                match allocate(size) {
                    Ok(buffer) => Some(buffer),
                    Err(error) => first_piece.and_then(|len| {
                        let (buffer, bytes) = retry_geometry(
                            error,
                            len,
                            crate::barriers::legacy::enabled(),
                            allocate,
                        )?;
                        tracing::info!(size, bytes, "pieces: using smaller committed geometry buffer");
                        size = bytes;
                        Some(buffer)
                    }),
                }
            }
        };
        let mapped = mapped.map(|(_, p)| p);
        let Some(resource) = resource else {
            add(NO_BUFFER, 1);
            said_once(
                &SAID_BUFFER,
                "pieces: no buffer on the card for more pieces; buffers made from now on are served from title memory (said once; counted)",
            );
            return None;
        };
        let start = slot_address(slot);
        crate::host::name(&resource, || {
            format!(
                "pieces {start:#x}+{size:#x}, {}",
                if large { "large" } else { "a piece's own" }
            )
        });
        let shadow = Arc::new(Shadow::pieces(resource.clone(), start, size));
        {
            let mut shadows = SHADOWS.write();
            for s in slot..slot + slots {
                self.taken[s as usize] = true;
                if let Some(e) = shadows.get_mut(s as usize) {
                    *e = Some(shadow.clone());
                }
            }
            crate::descriptor::stage::changed(start, start + u64::from(slots) * LARGE);
        }
        let free = large.then(|| BTreeMap::from([(0, ((size - TAIL) / UNIT) as u32)]));
        self.buffers.insert(
            slot,
            Buffer {
                resource,
                slots,
                free,
                sparse,
                mapped,
            },
        );
        if large {
            self.large_made += 1;
            add(LARGE_MADE, 1);
        } else {
            self.own_made += 1;
            add(OWN_MADE, 1);
        }
        Some(slot)
    }

    /// Room for a piece of `len` bytes: its slot and offset, and the chunks
    /// it holds of a reserved buffer. `None` too (counted with no buffer)
    /// where the card has no memory for a chunk it needs.
    fn room(&mut self, len: u64) -> Option<(u32, u64, Option<crate::sparse::Span>)> {
        if len > OWN {
            let size = (len + TAIL).next_multiple_of(1 << 16);
            let slot = self.new_buffer(size.div_ceil(LARGE) as u32, size, None)?;
            return Some((slot, 0, None));
        }
        let n = (len / UNIT) as u32;
        let mut found = None;
        for (&slot, b) in &mut self.buffers {
            let Some(free) = b.free.as_mut() else {
                continue;
            };
            if let Some(first) = take_units(free, n) {
                found = Some((slot, first));
                break;
            }
        }
        let (slot, first) = match found {
            Some(found) => found,
            None => {
                let slot = self.new_buffer(1, LARGE, Some(len))?;
                let free = self.buffers.get_mut(&slot)?.free.as_mut()?;
                (slot, take_units(free, n)?)
            }
        };
        let offset = u64::from(first) * UNIT;
        let b = self.buffers.get_mut(&slot)?;
        let span = match &b.sparse {
            Some(sparse) => match sparse.span(offset, len) {
                Some(span) => Some(span),
                None => {
                    if let Some(free) = b.free.as_mut() {
                        give(free, first, n);
                    }
                    add(NO_BUFFER, 1);
                    return None;
                }
            },
            None => None,
        };
        Some((slot, offset, span))
    }

    /// The piece at `address` is released: its space rests until the
    /// submissions started now have finished, and the staged views' entries
    /// of the views the title made of it end
    /// (`crate::descriptor::stage::left`).
    fn release(&mut self, address: u64) {
        let Some(p) = self.pieces.remove(&address) else {
            return;
        };
        crate::descriptor::stage::left(address, address + p.len.max(1));
        for part in p.system / REACH..=(p.system + p.used.max(1) - 1) / REACH {
            if let Some(there) = self.by_system.get_mut(&part) {
                there.retain(|&a| a != address);
                if there.is_empty() {
                    self.by_system.remove(&part);
                }
            }
        }
        if self.by_object.get(&p.object) == Some(&address) {
            self.by_object.remove(&p.object);
        }
        let started = crate::host::submissions().0;
        let own = self.buffers.get(&p.slot).is_some_and(|b| b.free.is_none());
        let rest = if own {
            Rest::Own(p.slot)
        } else {
            Rest::Units(
                p.slot,
                (p.offset / UNIT) as u32,
                (p.len / UNIT) as u32,
                p.span,
            )
        };
        self.resting.push_back((started, rest));
    }

    /// `len` bytes of upload memory, cut from the current upload buffer, or
    /// what must be made first. `made`, memory made for an earlier `Want`
    /// of the same `len`: a buffer of its own is taken; an upload buffer
    /// replaces the current one only if that still lacks room. What is not
    /// used any more (the made buffer, or the one it replaced) is handed
    /// back, to be let go after the lock.
    fn cut(&mut self, len: u64, made: Option<Made>) -> Result<(Cut, Option<Made>), Want> {
        if len > OWN_UPLOAD {
            return match made {
                Some(Made::Own(buffer, data)) => Ok(((buffer, 0, data), None)),
                _ => Err(Want::Own(len)),
            };
        }
        let len16 = len.next_multiple_of(16);
        let spare = if self.upload.as_ref().is_none_or(|a| a.used + len16 > UPLOAD) {
            match made {
                Some(Made::Upload(a)) => self.upload.replace(a).map(Made::Upload),
                _ => return Err(Want::Upload),
            }
        } else {
            made
        };
        let a = self.upload.as_mut().ok_or(Want::Upload)?;
        let at = a.used;
        a.used += len16;
        // SAFETY: inside the upload buffer's mapping (`UPLOAD` bytes).
        Ok((
            (a.buffer.clone(), at, unsafe { a.data.add(at as usize) }),
            spare,
        ))
    }
}

/// Upload memory a cut lacks ([`State::cut`]): a buffer of its own of that
/// many bytes, or a new upload buffer.
enum Want {
    Own(u64),
    Upload,
}

/// Upload memory made for a [`Want`], with no lock held ([`make_upload`]).
enum Made {
    Own(ID3D12Resource, *mut u8),
    Upload(Upload),
}

/// A cut of upload memory: the buffer, the offset in it, where the CPU
/// writes the bytes.
type Cut = (ID3D12Resource, u64, *mut u8);

/// The upload memory `want` asks for. Called with no lock held: a creation
/// is a driver call.
fn make_upload(want: Want) -> Option<Made> {
    let host = crate::host::host()?;
    Some(match want {
        Want::Own(len) => {
            let (buffer, data) = host.upload_buffer(crate::hostmem::Pool::Upload, len)?;
            Made::Own(buffer, data)
        }
        Want::Upload => {
            let (buffer, data) = host.upload_buffer(crate::hostmem::Pool::Upload, UPLOAD)?;
            crate::host::name(&buffer, || "the pieces' upload memory".into());
            Made::Upload(Upload {
                buffer,
                data,
                used: 0,
            })
        }
    })
}

/// `len` bytes of upload memory: the buffer, the offset in it, where the
/// CPU writes them. `STATE` protects the table only: memory to be made (a
/// new upload buffer, or a buffer of its own over [`OWN_UPLOAD`]) is made
/// with the lock let go ([`make_upload`]), so that a submission's [`take`]
/// is not held up by a creation; then the lock is taken again and the cut
/// made with the new memory, which replaces the current buffer only if that
/// still lacks room (another cut may have made one meanwhile; the spare is
/// let go after the lock).
fn upload(len: u64) -> Option<Cut> {
    let want = {
        let mut g = state();
        match g.get_or_insert_with(State::default).cut(len, None) {
            Ok((cut, _)) => return Some(cut),
            Err(want) => want,
        }
    };
    let made = make_upload(want)?;
    let mut g = state();
    let (cut, spare) = g
        .get_or_insert_with(State::default)
        .cut(len, Some(made))
        .ok()?;
    drop(g);
    drop(spare);
    Some(cut)
}

// Only shared committed geometry can shrink. Keep its virtual slot and
// reserve the full read-ahead tail even when the first piece is large.
#[cold]
fn retry_geometry<T>(
    mut error: windows::core::Error,
    first_piece: u64,
    legacy: bool,
    mut allocate: impl FnMut(u64) -> windows::core::Result<T>,
) -> Option<(T, u64)> {
    let floor = (first_piece + TAIL).next_multiple_of(1 << 16).max(32 << 20);
    let mut bytes = LARGE;
    while legacy && error.code() == windows::Win32::Foundation::E_OUTOFMEMORY && bytes > floor {
        bytes = (bytes / 2).max(floor);
        match allocate(bytes) {
            Ok(buffer) => return Some((buffer, bytes)),
            Err(e) => error = e,
        }
    }
    None
}

#[test]
fn legacy_geometry_retries_only_oom_and_keeps_space_for_the_first_piece() {
    use windows::Win32::Foundation::E_OUTOFMEMORY;
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED;
    let mut attempts = Vec::new();
    let result = retry_geometry(E_OUTOFMEMORY.into(), UNIT, true, |bytes| {
        attempts.push(bytes >> 20);
        Err::<(), _>(E_OUTOFMEMORY.into())
    });
    assert!(result.is_none());
    assert_eq!(attempts, [128, 64, 32]);
    let result = retry_geometry(E_OUTOFMEMORY.into(), OWN, true, Ok);
    assert_eq!(result, Some((OWN + TAIL, OWN + TAIL)));
    for (error, legacy) in [(E_OUTOFMEMORY, false), (DXGI_ERROR_DEVICE_REMOVED, true)] {
        assert!(retry_geometry::<()>(error.into(), UNIT, legacy, |_| panic!()).is_none());
    }
    let mut calls = 0;
    let result = retry_geometry::<()>(E_OUTOFMEMORY.into(), UNIT, true, |_| {
        calls += 1;
        Err(DXGI_ERROR_DEVICE_REMOVED.into())
    });
    assert!(result.is_none());
    assert_eq!(calls, 1);
}

/// `n` units from the first free run that has them.
fn take_units(free: &mut BTreeMap<u32, u32>, n: u32) -> Option<u32> {
    let (&first, &len) = free.iter().find(|&(_, &len)| len >= n)?;
    free.remove(&first);
    if len > n {
        free.insert(first + n, len - n);
    }
    Some(first)
}

/// Units `[first, first + n)` free again, joined with their neighbours.
fn give(free: &mut BTreeMap<u32, u32>, mut first: u32, mut n: u32) {
    if let Some((&a, &len)) = free.range(..first).next_back()
        && a + len == first
    {
        free.remove(&a);
        first = a;
        n += len;
    }
    if let Some(&len) = free.get(&(first + n)) {
        free.remove(&(first + n));
        n += len;
    }
    free.insert(first, n);
}

static SAID_SLOTS: std::sync::Once = std::sync::Once::new();
static SAID_BUFFER: std::sync::Once = std::sync::Once::new();
static SAID_UPLOAD: std::sync::Once = std::sync::Once::new();

fn said_once(once: &'static std::sync::Once, text: &'static str) {
    once.call_once(|| tracing::warn!("{text}"));
}

/// The title creates buffer object `object` (its vtable `vtable`, bind
/// `bind`) over `len` bytes of memory at `system` (`gbuf_create_resource`,
/// replaced by the front end). Memory in the arena gets a piece: its
/// address, which the object's +0x38 holds from now on, its bytes as they
/// are now on their way up. None for memory outside the arena, and
/// (counted) when the card or the range has no room: the buffer is then
/// served from title memory as any other.
pub fn make(object: usize, vtable: usize, system: usize, len: usize, bind: u16) -> Option<u64> {
    #[cfg(feature = "bench")]
    let _producer = crate::producer_trace::time(crate::producer_trace::Kind::Geometry);
    if RANGE[1].load(Relaxed) == 0 {
        return None;
    }
    if !crate::pager::in_arena(system, len.max(1)) {
        // The object was made before, over memory in the arena, and not
        // ended since: that piece is not its any more.
        if let Some(s) = state().as_mut()
            && let Some(old) = s.by_object.get(&object).copied()
        {
            s.release(old);
            add(REMADE, 1);
        }
        return None;
    }
    let _zone = jaxe_tracy::zone!("pieces: made");
    #[cfg(feature = "diagnostics")]
    let began = std::time::Instant::now();
    let kind = kind_of(vtable);
    let plen = (len as u64).max(1).next_multiple_of(UNIT);
    let (address, id) = {
        let mut g = state();
        let s = g.get_or_insert_with(State::default);
        s.settle();
        // The same object made again with no end between: its piece is
        // not the title's any more.
        if let Some(&old) = s.by_object.get(&object) {
            s.release(old);
            add(REMADE, 1);
        }
        let meeting = s.meeting(system, system + len.max(1));
        let over = !meeting.is_empty();
        if over {
            add(OVER_LIVE, 1);
            let twice: usize = meeting
                .iter()
                .filter_map(|a| s.pieces.get(a))
                .map(|p| {
                    (system + len)
                        .min(p.system + p.used)
                        .saturating_sub(system.max(p.system))
                })
                .max()
                .unwrap_or(0);
            add(OVER_BYTES, twice as u64);
            #[cfg(feature = "diagnostics")]
            for old in &meeting {
                if let Some(p) = s.pieces.get(old) {
                    made_over(*old, p, s.next_id, object, vtable, system, len, bind);
                }
            }
        }
        let Some((slot, offset, span)) = s.room(plen) else {
            add(REFUSED, 1);
            return None;
        };
        let address = slot_address(slot) + offset;
        s.next_id += 1;
        let id = s.next_id;
        s.pieces.insert(
            address,
            Piece {
                id,
                slot,
                offset,
                len: plen,
                system,
                used: len,
                object,
                bind,
                kind,
                written: false,
                initial_upload: false,
                packed_verified: false,
                refilled: false,
                span,
                #[cfg(feature = "diagnostics")]
                bound: false,
            },
        );
        for part in system / REACH..=(system + len.max(1) - 1) / REACH {
            s.by_system.entry(part).or_default().push(address);
        }
        s.by_object.insert(object, address);
        (address, id)
    };
    add(MADE + kind as usize, 1);
    #[cfg(feature = "diagnostics")]
    made_bind(bind, kind, vtable);
    let candidate = kind == Kind::Placed && crate::rt::retaining_statics();
    let snapshot = if candidate && packed::enabled() {
        packed::snapshot(system, len)
    } else {
        None
    };
    if go_up(address, id, system, len, 0, true, snapshot.as_deref())
        && candidate
        && let Some(s) = state().as_mut()
        && let Some(p) = s.pieces.get_mut(&address).filter(|p| p.id == id)
    {
        p.initial_upload = true;
        p.packed_verified = snapshot.is_some();
    }
    add(MADE_BYTES, len as u64);
    #[cfg(feature = "diagnostics")]
    add(MADE_US, began.elapsed().as_micros() as u64);
    Some(address)
}

/// The piece made at `address` was not used after all (the title's
/// creation failed after it): released at once.
pub fn unmade(address: u64) {
    let mut g = state();
    if let Some(s) = g.as_mut() {
        s.release(address);
    }
}

/// The title ends buffer object `object`, whose memory is at `system`
/// (`gbuf_release`, before it runs): its piece is released. An object in
/// the arena with no piece is counted (one refused a piece, or one over a
/// piece's address: the compute graph's).
pub fn ended(object: usize, system: usize) {
    if RANGE[1].load(Relaxed) == 0 {
        return;
    }
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    match s.by_object.get(&object).copied() {
        Some(address) => {
            s.release(address);
            add(ENDED, 1);
        }
        None if crate::pager::in_arena(system, 1) => add(ENDED_NO_PIECE, 1),
        None => {}
    }
}

/// `len` bytes of the system copy at `system` go up to `at` bytes into the
/// piece `id` at `address`, queued for the next submission; dropped if the
/// piece is gone by then.
fn go_up(
    address: u64,
    id: u64,
    system: usize,
    len: usize,
    at: u64,
    making: bool,
    snapshot: Option<&[u8]>,
) -> bool {
    if len == 0 {
        return false;
    }
    let transfer = |into: &mut [u8]| {
        if let Some(bytes) = snapshot {
            into.copy_from_slice(bytes);
            true
        } else {
            crate::host::read_title(system as *const u8, into)
        }
    };
    // A making into a buffer the CPU writes ([`Mappings`]): the bytes go there
    // now. Its space is fresh (free again only once the submissions started
    // at its release finished), and the lists that read it are sent after
    // this returns. A fill goes by the copy queue, which is ordered against
    // the lists that may still read the bytes it replaces.
    if making {
        let into = {
            let g = state();
            g.as_ref().and_then(|s| {
                let p = s.pieces.get(&address).filter(|p| p.id == id)?;
                let base = s.buffers.get(&p.slot)?.mapped?;
                // SAFETY: inside the buffer's mapping: the piece's range.
                Some(unsafe { base.add((p.offset + at) as usize) })
            })
        };
        if let Some(into) = into {
            // SAFETY: the piece's `len` bytes of the mapping, which only this
            // making writes.
            let into = unsafe { std::slice::from_raw_parts_mut(into, len) };
            let ok = transfer(into);
            if !ok {
                add(UNREADABLE, 1);
            }
            add(DIRECT_MADE, 1);
            return ok;
        }
    }
    wait_for_room(len as u64);
    let upload = upload(len as u64);
    let Some((buffer, offset, data)) = upload else {
        add(NO_UPLOAD, 1);
        said_once(
            &SAID_UPLOAD,
            "pieces: no upload memory; a piece's bytes did not go up (said once; counted)",
        );
        release_room(len as u64);
        return false;
    };
    // SAFETY: the upload memory cut for these `len` bytes.
    let into = unsafe { std::slice::from_raw_parts_mut(data, len) };
    let ok = transfer(into);
    if !ok {
        add(UNREADABLE, 1);
    }
    let mut g = state();
    let s = g.get_or_insert_with(State::default);
    let Some(to) = s
        .pieces
        .get(&address)
        .filter(|p| p.id == id)
        .and_then(|p| Some((s.buffers.get(&p.slot)?.resource.clone(), p.offset)))
    else {
        if let Some(queue) = ready::queue() {
            queue.cancel(len as u64);
        } else {
            s.bytes = s.bytes.saturating_sub(len as u64);
        }
        return false;
    };
    let (to, offset_in) = to;
    let copy = crate::host::CopyUp {
        class: crate::host::CopyClass::Pieces,
        to,
        from: buffer,
        offset,
        at: offset_in + at,
        len: len as u64,
    };
    // Keep the registry guard through publication: release and reuse must
    // not slip between the live ID check and the copy becoming visible.
    if let Some(queue) = ready::queue() {
        queue.publish(copy, len as u64);
    } else {
        s.copies.push(copy);
    }
    ok
}

/// Waits, if upload bytes over the bound wait for a submission, until one
/// took them (at most a second, counted); then counts `len` with them.
fn wait_for_room(len: u64) {
    if let Some(queue) = ready::queue() {
        queue.reserve(len);
        return;
    }
    let mut g = state();
    let busy = |g: &Option<State>| {
        g.as_ref()
            .is_some_and(|s| s.bytes > 0 && s.bytes + len > MOST)
    };
    if busy(&g) {
        add(WAITS, 1);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while busy(&g) {
            let left = until.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                add(WAIT_TIMEOUTS, 1);
                break;
            }
            g = DRAINED
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
    g.get_or_insert_with(State::default).bytes += len;
}

fn release_room(len: u64) {
    if let Some(queue) = ready::queue() {
        queue.cancel(len);
    } else if let Some(s) = state().as_mut() {
        s.bytes = s.bytes.saturating_sub(len);
    }
}

/// The resources and byte ranges of one upload, used to order and join copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CopyPlace {
    to: usize,
    from: usize,
    offset: u64,
    at: u64,
    len: u64,
}

impl CopyPlace {
    fn of(copy: &crate::host::CopyUp) -> Self {
        Self {
            to: copy.to.as_raw() as usize,
            from: copy.from.as_raw() as usize,
            offset: copy.offset,
            at: copy.at,
            len: copy.len,
        }
    }
}

/// Orders uploads by destination buffer and offset. Copies to different
/// buffers commute. Within a buffer, disjoint copies commute too; if any of
/// its ranges overlap, keep that buffer's original order so the last writer
/// still wins.
fn sort_for_merge<T>(copies: &mut [(usize, T)], place: impl Fn(&T) -> CopyPlace + Copy) {
    copies.sort_unstable_by(|(ai, a), (bi, b)| {
        let (a, b) = (place(a), place(b));
        (a.to, a.at, *ai).cmp(&(b.to, b.at, *bi))
    });
    let mut start = 0;
    while start < copies.len() {
        let to = place(&copies[start].1).to;
        let mut end = start + 1;
        while end < copies.len() && place(&copies[end].1).to == to {
            end += 1;
        }
        let overlaps = copies[start..end].windows(2).any(|pair| {
            let (a, b) = (place(&pair[0].1), place(&pair[1].1));
            a.at.checked_add(a.len).is_none_or(|end| end > b.at)
        });
        if overlaps {
            copies[start..end].sort_unstable_by_key(|(original, _)| *original);
        }
        start = end;
    }
}

/// Two copies can be one only when both ends of the copy are contiguous in
/// the same direction. In particular, destination adjacency alone is not
/// enough: upload cuts are rounded up, so their sources can have padding.
fn can_merge(a: CopyPlace, b: CopyPlace) -> bool {
    a.to == b.to
        && a.from == b.from
        && a.at.checked_add(a.len) == Some(b.at)
        && a.offset.checked_add(a.len) == Some(b.offset)
        && a.len.checked_add(b.len).is_some()
        && b.at.checked_add(b.len).is_some()
        && b.offset.checked_add(b.len).is_some()
}

/// Sorts `(original position, copy)` pairs and joins every contiguous run.
fn merge_runs<T>(
    mut copies: Vec<(usize, T)>,
    place: impl Fn(&T) -> CopyPlace + Copy,
    join: impl Fn(&mut T, &T),
) -> Vec<T> {
    sort_for_merge(&mut copies, place);
    let mut merged = Vec::with_capacity(copies.len());
    for (_, copy) in copies {
        if merged.last().is_some_and(|last| {
            can_merge(place(last), place(&copy))
        }) {
            let last = merged.last_mut().expect("a copy was just found");
            join(last, &copy);
        } else {
            merged.push(copy);
        }
    }
    merged
}

/// `JAXE_PIECE_MERGE`: merge adjacent piece uploads into one copy. Default ON.
fn piece_merge() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("JAXE_PIECE_MERGE").is_ok_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "off" | "false" | "no"
            )
        })
    })
}

fn merge_uploads(copies: Vec<crate::host::CopyUp>) -> Vec<crate::host::CopyUp> {
    if copies.len() < 2 || !piece_merge() {
        return copies;
    }
    let before = copies.len();
    let merged = merge_runs(
        copies.into_iter().enumerate().collect(),
        CopyPlace::of,
        |last, copy| last.len += copy.len,
    );
    add(UPLOAD_BEFORE_MERGE, before as u64);
    add(UPLOADS_MERGED, (before - merged.len()) as u64);
    merged
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    fn place(to: usize, from: usize, offset: u64, at: u64, len: u64) -> CopyPlace {
        CopyPlace {
            to,
            from,
            offset,
            at,
            len,
        }
    }

    fn merged(copies: Vec<CopyPlace>) -> Vec<CopyPlace> {
        merge_runs(
            copies.into_iter().enumerate().collect(),
            |copy| *copy,
            |last, copy| last.len += copy.len,
        )
    }

    #[test]
    fn adjacent_uploads_are_sorted_and_joined() {
        let got = merged(vec![
            place(1, 7, 64, 64, 64),
            place(1, 7, 256, 256, 32),
            place(1, 7, 0, 0, 64),
        ]);
        assert_eq!(
            got,
            vec![place(1, 7, 0, 0, 128), place(1, 7, 256, 256, 32)]
        );
    }

    #[test]
    fn source_padding_or_a_resource_change_stops_a_run() {
        let got = merged(vec![
            place(1, 7, 0, 0, 3),
            place(1, 7, 16, 3, 3),
            place(1, 8, 32, 6, 3),
            place(2, 8, 48, 0, 3),
        ]);
        assert_eq!(got.len(), 4);
    }

    #[test]
    fn gaps_and_overflow_are_not_joined() {
        let got = merged(vec![
            place(1, 7, 0, 0, 64),
            place(1, 7, 64, 65, 64),
            place(1, 7, 128, u64::MAX - 3, 4),
            place(1, 7, 132, 0, 1),
        ]);
        assert_eq!(got.len(), 4);
    }

    #[test]
    fn overlapping_destinations_keep_their_original_order() {
        let got = merged(vec![
            place(1, 7, 0, 100, 100),
            place(1, 7, 100, 50, 100),
            place(1, 7, 200, 300, 10),
        ]);
        assert_eq!(
            got.iter().map(|copy| copy.at).collect::<Vec<_>>(),
            vec![100, 50, 300]
        );
    }

    #[test]
    fn disjoint_buffers_are_independent() {
        let got = merged(vec![
            place(2, 7, 0, 0, 64),
            place(1, 7, 64, 64, 64),
            place(1, 7, 0, 0, 64),
        ]);
        assert_eq!(
            got,
            vec![place(1, 7, 0, 0, 128), place(2, 7, 0, 0, 64)]
        );
    }

    #[test]
    fn empty_and_single_copy_batches_pass_through() {
        assert!(merged(Vec::new()).is_empty());
        let one = place(1, 7, 0, 0, 64);
        assert_eq!(merged(vec![one]), vec![one]);
    }
}

#[test]
#[ignore = "isolated piece registry, JAXE_PIECES_QUEUE=1"]
fn submission_takes_ready_work_while_the_piece_registry_is_busy() {
    use std::sync::mpsc::sync_channel;
    use std::time::Duration;

    // Hold the same guard as a loader growing the geometry heap. Always
    // release it and join the submitter, even if the old path blocks.
    let held = state();
    let (started, ready) = sync_channel(0);
    let (done, finished) = sync_channel(1);
    let submitter = std::thread::spawn(move || {
        started.send(()).unwrap();
        done.send(take().len()).unwrap();
    });
    ready.recv().unwrap();
    let result = finished.recv_timeout(Duration::from_secs(1));
    drop(held);
    submitter.join().unwrap();
    assert_eq!(result, Ok(0), "submission waited for the geometry registry");
}

#[test]
#[ignore = "isolated D3D12 device and piece registry, JAXE_PIECES_QUEUE=1"]
fn busy_registry_preserves_ready_refills_and_rejects_stale_piece() {
    use std::sync::mpsc::sync_channel;
    use std::time::Duration;

    let queue = ready::queue().expect("enable JAXE_PIECES_QUEUE");
    let resource = crate::host::host()
        .expect("D3D12")
        .uav_buffer(crate::hostmem::Pool::Geometry, UNIT)
        .expect("piece buffer");
    let address = 0x20000;
    test_static_piece(address, 7, None);
    state().as_mut().unwrap().buffers.insert(
        0,
        Buffer {
            resource: resource.clone(),
            slots: 1,
            free: None,
            sparse: None,
            mapped: None,
        },
    );
    // Overlap so the merge pass must preserve the order of the two writers.
    assert!(go_up(address, 7, 0, 8, 4, false, Some(&[1; 8])));
    assert!(!go_up(address, 6, 0, 4, 4, false, Some(&[2; 4])));
    assert!(go_up(address, 7, 0, 8, 0, false, Some(&[3; 8])));
    assert_eq!(queue.waiting(), 16);

    let mut held = state();
    let pending = &mut held.as_mut().unwrap().resting;
    pending.push_back((0, Rest::Units(1, 0, 1, None)));
    pending.push_back((u64::MAX, Rest::Units(1, 1, 1, None)));
    let (done, finished) = sync_channel(1);
    let submitter = std::thread::spawn(move || done.send(take()).unwrap());
    let result = finished.recv_timeout(Duration::from_secs(1));
    drop(held);
    submitter.join().unwrap();
    let copies = result.expect("submission waited for the geometry registry");
    assert_eq!(copies.len(), 2);
    assert!(copies.iter().all(|c| c.to == resource && c.len == 8));
    assert_eq!((copies[0].at, copies[1].at), (4, 0));
    assert_eq!(queue.waiting(), 0);
    // Both retirements were deferred. Once idle, reclaim only the one
    // whose fence completed, even when there are no further uploads.
    assert_eq!(state().as_ref().unwrap().resting.len(), 2);
    assert!(take().is_empty());
    let guard = state();
    let pending = &guard.as_ref().unwrap().resting;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending.front().unwrap().0, u64::MAX);
}

/// Force growth without manufacturing a gigabyte of input. Keep the sparse
/// spans in the piece records until the caller has checked the GPU readback.
#[cfg(test)]
pub(crate) fn test_geometry_growth(direct_blocks: usize) -> Vec<ID3D12Resource> {
    let base = 1usize << 36;
    open(base, 5 * LARGE as usize);
    let mut resources = Vec::new();
    for i in 0..5 {
        if i == 1 && direct_blocks == 1 {
            // Drop every remaining spare. Block zero must still be readable.
            trim_unused_mappings();
        }
        let address = base as u64 + i * LARGE;
        let id = i + 1;
        test_static_piece(address, id, None);
        let bytes;
        {
            let mut guard = state();
            let s = guard.as_mut().unwrap();
            if i == 0 && direct_blocks != 0 {
                assert!(matches!(&s.mappings, Mappings::Prepared(v) if v.len() == 4));
                let host = crate::host::host().unwrap();
                assert!(s.mappings.take(host, LARGE * 2, false).is_none());
                assert!(s.mappings.take(host, LARGE, false).is_none());
                assert!(matches!(&s.mappings, Mappings::Prepared(v) if v.len() == 4));
            }
            let (slot, offset, span) = s.room(UNIT).unwrap();
            assert_eq!((u64::from(slot), offset), (i, 0));
            let p = s.pieces.get_mut(&address).unwrap();
            p.slot = slot;
            p.span = span;
            let buffer = s.buffers.get_mut(&slot).unwrap();
            // SAFETY: the registry holds the resource throughout this check.
            bytes = unsafe { buffer.resource.GetDesc() }.Width;
            let shadow = SHADOWS.read()[slot as usize].clone().unwrap();
            assert_eq!(shadow.span(), (address, bytes));
            let free = buffer.free.as_mut().unwrap();
            let remaining = ((bytes - TAIL - UNIT) / UNIT) as u32;
            assert_eq!(take_units(free, remaining + 1), None);
            assert_eq!(take_units(free, remaining), Some(1));
            assert!(free.is_empty());
            assert_eq!(buffer.mapped.is_some(), (i as usize) < direct_blocks, "block {i}");
            resources.push(buffer.resource.clone());
        }
        let last = address + bytes - 1;
        assert!(crate::shadow::find(last, 1).is_some());
        assert!(crate::shadow::find(last, 2).is_none());
        // Past the entire arena the title can have unrelated memory.
        if bytes < LARGE {
            assert!(crate::shadow::find(last + 1, 1).is_none());
            assert!(crate::shadow::find(address + LARGE - 1, 1).is_none());
        }
        let pattern = [id as u8; UNIT as usize];
        assert!(go_up(address, id, 0, pattern.len(), 0, true, Some(&pattern)));
    }
    resources
}

/// The copies waiting for the submission about to start (`Host::pieces_send`,
/// ahead of its lists).
pub(crate) fn take() -> Vec<crate::host::CopyUp> {
    #[cfg(feature = "bench")]
    let _producer = crate::producer_trace::time(crate::producer_trace::Kind::Upload);
    let queue = ready::queue();
    #[cfg(feature = "bench")]
    let start = std::time::Instant::now();
    let registry = if queue.is_some() {
        match STATE.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(err)) => Some(err.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    } else {
        Some(state())
    };
    #[cfg(feature = "bench")]
    let acquired = std::time::Instant::now();
    #[cfg(feature = "bench")]
    let deferred = registry.is_none();
    // Reclamation is optional here. Allocation always settles first and
    // no space becomes reusable before its submission completes. Never
    // skip the actual copy drain, even when a loader is busy.
    let mut copies = Vec::new();
    let mut had = 0;
    if let Some(mut guard) = registry {
        if let Some(s) = guard.as_mut() {
            s.settle();
            if queue.is_none() {
                copies = std::mem::take(&mut s.copies);
                had = std::mem::take(&mut s.bytes);
            }
        }
    }
    #[cfg(feature = "bench")]
    let settled = std::time::Instant::now();
    if let Some(queue) = queue {
        copies = queue.drain();
    } else if had != 0 {
        DRAINED.notify_all();
    }
    let copies = merge_uploads(copies);
    #[cfg(feature = "bench")]
    ready::sample(
        acquired - start,
        settled - acquired,
        settled.elapsed(),
        deferred,
    );
    copies
}

/// The title finished writing a vertex copy whose vertex buffer uses `len`
/// bytes at `system` (`crate::streamed::filled`): those bytes of its pieces
/// go up again.
pub(crate) fn filled(system: usize, len: usize) {
    if RANGE[1].load(Relaxed) == 0 || len == 0 {
        return;
    }
    let found: Vec<(u64, u64, usize, usize, u64)> = {
        let mut g = state();
        let Some(s) = g.as_mut() else { return };
        let (a, b) = (system, system + len);
        let meeting = s.meeting(a, b);
        meeting
            .into_iter()
            .filter_map(|address| {
                let p = s.pieces.get_mut(&address)?;
                p.refilled = true;
                #[cfg(feature = "diagnostics")]
                if p.bound {
                    add(FILLED_BOUND, 1);
                    p.bound = false;
                }
                let from = a.max(p.system);
                let to = b.min(p.system + p.used);
                (to > from).then(|| (address, p.id, from, to - from, (from - p.system) as u64))
            })
            .collect()
    };
    if found.is_empty() {
        add(FILLS_NO_PIECE, 1);
    }
    for (address, id, from, n, at) in found {
        go_up(address, id, from, n, at, false, None);
        add(FILLS, 1);
        add(FILL_BYTES, n as u64);
    }
}

/// The streaming allocator takes the memory `[system, system + len)` back
/// (`crate::pager`): the pieces whose system copies meet it are released.
pub(crate) fn released(system: usize, len: usize) {
    if RANGE[1].load(Relaxed) == 0 {
        return;
    }
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    for address in s.meeting(system, system + len.max(1)) {
        s.release(address);
        add(RELEASED, 1);
    }
}

/// The host copy for a piece lookup in `crate::shadow::found`. The caller
/// checks that the exclusive end is greater than the address.
#[track_caller]
pub(crate) fn answer(address: u64, end: u64) -> Option<Arc<Shadow>> {
    if !holds(address, 1) {
        return None;
    }
    // A committed buffer may occupy only part of its last virtual slot.
    let shadow = SHADOWS.read().get(slot_of(address) as usize)?.clone()?;
    shadow.offset_in(end - 1)?;
    #[cfg(feature = "diagnostics")]
    {
        ANSWERED.note(std::panic::Location::caller(), 1);
        if let Some(s) = state().as_mut()
            && let Some(address) = s.at(address).map(|(a, _)| *a)
            && let Some(p) = s.pieces.get_mut(&address)
        {
            p.bound = true;
        }
    }
    Some(shadow)
}

/// Diagnostics: an address of the arena reached the card with no piece
/// behind it (`crate::shadow` `found`): answered as any title memory, and
/// counted with its asker.
#[cfg(feature = "diagnostics")]
pub(crate) fn arena_asked(address: u64, at: &'static std::panic::Location<'static>) {
    ARENA_ASKERS.note(at, 1);
    let mut first = FIRST_ARENA.lock().unwrap_or_else(|e| e.into_inner());
    if first.len() < 8 && !first.contains(&(address >> 16)) {
        first.push(address >> 16);
    }
}

/// The system copy of piece address `address`: where the CPU finds the
/// bytes the piece was made from. None for an address with no live piece.
pub fn system(address: u64) -> Option<u64> {
    if !holds(address, 1) {
        return None;
    }
    let g = state();
    let (a, p) = g.as_ref()?.at(address)?;
    Some(p.system as u64 + (address - a))
}

/// Who reads at an address it was given ([`readable`]).
#[derive(Clone, Copy)]
pub(crate) enum Reader {
    /// A fill of constants or of a list's scratch memory (`HostList::defer_fill`).
    Fill = 0,
    /// A table's constant view off 256 bytes inside a piece (`crate::draw`).
    Constants = 1,
    /// Rectangle expansion (`crate::draw`).
    Rects = 2,
    /// The ray-tracing input's vertex header (`crate::rt`).
    Header = 3,
    /// The packed indices of format 53 (`crate::bvh`).
    PackedIndices = 4,
    /// A `Map` of a resource object at a piece (`crate::resource`).
    Map = 5,
}

#[cfg(feature = "diagnostics")]
const READERS: [&str; 6] = [
    "fills",
    "constant views",
    "rectangles",
    "vertex headers",
    "packed indices",
    "maps",
];

/// Where the layer reads `[at, at + len)` (an address it was given): a
/// piece's system copy for a piece's address (counted by reader, and apart
/// where a program was declared to write the piece: its bytes on the card
/// are not the system copy's), else `at`.
pub(crate) fn readable(at: u64, len: u64, reader: Reader) -> u64 {
    if !holds(at, len) {
        return at;
    }
    let g = state();
    let Some((a, p)) = g.as_ref().and_then(|s| s.at(at)) else {
        add(READ_NO_PIECE, 1);
        return at;
    };
    add(READS + reader as usize, 1);
    if p.written {
        add(READS_WRITTEN + reader as usize, 1);
    }
    p.system as u64 + (at - a)
}

/// [`readable`] for a piece no program was declared to write: None for
/// the address of one that was (its bytes on the card are not the system
/// copy's).
pub(crate) fn readable_unwritten(at: u64, len: u64, reader: Reader) -> Option<u64> {
    if !holds(at, len) {
        return Some(at);
    }
    let g = state();
    let Some((a, p)) = g.as_ref().and_then(|s| s.at(at)) else {
        add(READ_NO_PIECE, 1);
        return Some(at);
    };
    if p.written {
        return None;
    }
    add(READS + reader as usize, 1);
    Some(p.system as u64 + (at - a))
}

/// Shaders were declared to write `[address, address + len)`, piece
/// addresses (`Shadow::gpu_writes`): the piece is the GPU's from now on.
/// Counted by asker, kind and bind.
#[track_caller]
pub(crate) fn gpu_written(address: u64, len: u64) {
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    let Some(a) = s.at(address).map(|(a, _)| *a) else {
        add(WRITES_NO_PIECE, 1);
        return;
    };
    let Some(p) = s.pieces.get_mut(&a) else {
        return;
    };
    p.written = true;
    #[cfg(feature = "diagnostics")]
    {
        WRITERS.note(std::panic::Location::caller(), 1);
        add(WRITES + p.kind as usize, 1);
        add(WRITE_BYTES, len);
        let bind = p.bind;
        drop(g);
        let mut binds = WRITE_BINDS.lock().unwrap_or_else(|e| e.into_inner());
        *binds.entry(bind).or_default() += 1;
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = len;
}

/// A write the layer would make itself at a piece's address.
#[derive(Clone, Copy)]
pub(crate) enum Refused {
    /// The ray-tracing post-build size (`crate::rt`).
    PostBuild = 0,
    /// A list's write of a value (`crate::list` `defer_write_on`).
    ListWrite = 1,
    /// A title copy made in memory, to or from a piece (`crate::host`
    /// `copy_mapped`).
    TitleCopy = 2,
}

const REFUSALS: [&str; 3] = ["post-build sizes", "list writes", "title copies in memory"];

/// A write at a piece's address is refused: counted, the first of each
/// kind said.
pub(crate) fn refused(what: Refused, at: u64, len: u64) {
    add(REFUSED_WRITES + what as usize, 1);
    static SAID: [std::sync::Once; 3] = [const { std::sync::Once::new() }; 3];
    SAID[what as usize].call_once(|| {
        tracing::warn!(
            at = format_args!("{at:#x}"),
            len,
            "pieces: a write of the layer's own at a piece's address is refused ({}; said once per kind, counted)",
            REFUSALS[what as usize]
        )
    });
}

/// A write of ours into title memory the layer makes for the card's work.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
pub(crate) enum Ours {
    /// A list's bottom-of-pipe write (`crate::queue`).
    BottomOfPipe = 0,
    /// A title copy carried out in memory (`crate::host` `copy_mapped`).
    TitleCopy = 1,
}

/// Diagnostics: a write of ours into `[at, at + len)` that meets a live
/// piece's system copy is counted (none expected: the piece does not see
/// it).
#[cfg(feature = "diagnostics")]
pub(crate) fn ours(at: usize, len: usize, kind: Ours) {
    if RANGE[1].load(Relaxed) == 0 || !crate::pager::in_arena(at, len.max(1)) {
        return;
    }
    let meets = state()
        .as_ref()
        .is_some_and(|s| !s.meeting(at, at + len.max(1)).is_empty());
    if meets {
        add(OURS + kind as usize, 1);
    }
}

/// The compute graph's source object `object` (`gbuf_uav_alias_slot_create_q`,
/// replaced by the front end) asks for `size` bytes over its buffer: its
/// piece's address, the memory the title's new buffer is made at. None
/// (counted) for a source with no piece; a size past the piece's end is
/// counted and the piece's address given.
pub fn alias_source(object: usize, size: u64) -> Option<u64> {
    if RANGE[1].load(Relaxed) == 0 {
        return None;
    }
    let g = state();
    let s = g.as_ref()?;
    let Some(&address) = s.by_object.get(&object) else {
        add(ALIAS_NO_PIECE, 1);
        return None;
    };
    if s.at(address)
        .is_some_and(|(a, p)| address - a + size > p.len)
    {
        add(ALIAS_PAST_END, 1);
    }
    Some(address)
}

/// Diagnostics: the ray-tracing input reads the 32 bytes before the vertex
/// buffer at `vb` from `header` (`crate::rt`): counted when `vb` is a
/// piece's and the header lies outside that piece (the format's header is
/// shorter than the input reads).
pub(crate) fn header(header: u64, vb: u64) {
    if !holds(vb, 1) {
        return;
    }
    let g = state();
    let Some(s) = g.as_ref() else { return };
    let same = match (s.at(header), s.at(vb)) {
        (Some((a, _)), Some((b, _))) => a == b,
        _ => false,
    };
    if !same {
        add(HEADER_OUTSIDE, 1);
    }
}

// ---- counts (diagnostics) ----

mod at {
    pub(super) const MADE: usize = 0; // by kind, 3
    pub(super) const MADE_BYTES: usize = 3;
    #[cfg(feature = "diagnostics")]
    pub(super) const MADE_US: usize = 4;
    pub(super) const OVER_LIVE: usize = 5;
    pub(super) const REFUSED: usize = 6;
    pub(super) const NO_SLOT: usize = 7;
    pub(super) const NO_BUFFER: usize = 8;
    pub(super) const LARGE_MADE: usize = 9;
    pub(super) const OWN_MADE: usize = 10;
    pub(super) const RELEASED: usize = 11;
    pub(super) const SETTLED: usize = 12;
    pub(super) const FILLS: usize = 13;
    pub(super) const FILL_BYTES: usize = 14;
    pub(super) const FILLS_NO_PIECE: usize = 15;
    #[cfg(feature = "diagnostics")]
    pub(super) const FILLED_BOUND: usize = 16;
    pub(super) const NO_UPLOAD: usize = 17;
    pub(super) const UNREADABLE: usize = 18;
    pub(super) const WAITS: usize = 19;
    pub(super) const WAIT_TIMEOUTS: usize = 20;
    pub(super) const READS: usize = 21; // by reader, 6
    pub(super) const READS_WRITTEN: usize = 27; // by reader, 6
    pub(super) const READ_NO_PIECE: usize = 33;
    #[cfg(feature = "diagnostics")]
    pub(super) const WRITES: usize = 34; // by kind, 3
    #[cfg(feature = "diagnostics")]
    pub(super) const WRITE_BYTES: usize = 37;
    pub(super) const WRITES_NO_PIECE: usize = 38;
    pub(super) const REFUSED_WRITES: usize = 39; // by kind, 3
    #[cfg(feature = "diagnostics")]
    pub(super) const OURS: usize = 42; // by kind, 2
    pub(super) const ALIAS_NO_PIECE: usize = 44;
    pub(super) const ALIAS_PAST_END: usize = 45;
    pub(super) const HEADER_OUTSIDE: usize = 46;
    #[cfg(feature = "diagnostics")]
    pub(super) const VERTEX_CONSTANT: usize = 47;
    pub(super) const UPLOADED: usize = 48;
    pub(super) const UPLOADED_BYTES: usize = 49;
    pub(super) const REMADE: usize = 50;
    pub(super) const OVER_BYTES: usize = 51;
    pub(super) const ENDED: usize = 52;
    pub(super) const ENDED_NO_PIECE: usize = 53;
    pub(super) const COPY_WAITS: usize = 54;
    pub(super) const RECTS_GONE: usize = 55;
    pub(super) const UPLOAD_BEFORE_MERGE: usize = 56;
    pub(super) const UPLOADS_MERGED: usize = 57;
    pub(super) const DIRECT_MADE: usize = 58;
    pub(super) const COUNTS: usize = 59;
}
use at::*;

static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

#[inline]
fn add(i: usize, n: u64) {
    #[cfg(feature = "diagnostics")]
    FRAME[i].fetch_add(n, Relaxed);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (i, n, &FRAME);
}

/// The copy queue was told to wait for tile mappings of the pieces'
/// buffers before a submission's copies (`Host::copies_behind_tiles`).
pub(crate) fn copies_waited() {
    add(COPY_WAITS, 1);
}

/// The rectangle expansion found a piece's system copy gone at submission
/// (`crate::draw`): its vertices were zeroed.
pub(crate) fn rects_gone() {
    add(RECTS_GONE, 1);
}

/// The copies a submission sent up (`Host::pieces_send`).
pub(crate) fn sent(copies: &[crate::host::CopyUp]) {
    add(UPLOADED, copies.len() as u64);
    add(UPLOADED_BYTES, copies.iter().map(|c| c.len).sum());
}

/// Counts by where in our code they were asked: the place (a `&'static
/// Location` as an address, 0 while free) and its count. No lock.
#[cfg(feature = "diagnostics")]
struct Askers([(AtomicUsize, AtomicU64); 32]);

#[cfg(feature = "diagnostics")]
impl Askers {
    const fn new() -> Askers {
        Askers([const { (AtomicUsize::new(0), AtomicU64::new(0)) }; 32])
    }

    fn note(&self, at: &'static std::panic::Location<'static>, n: u64) {
        let key = std::ptr::from_ref(at) as usize;
        for slot in &self.0 {
            let held = slot.0.load(Relaxed);
            let ours = held == key
                || (held == 0
                    && slot
                        .0
                        .compare_exchange(0, key, Relaxed, Relaxed)
                        .map_or_else(|now| now == key, |_| true));
            if ours {
                slot.1.fetch_add(n, Relaxed);
                return;
            }
        }
    }

    /// The counts since the last take, largest first, as "where n".
    fn take(&self, frames: f64) -> (f64, String) {
        let mut v: Vec<(String, u64)> = self
            .0
            .iter()
            .filter_map(|slot| {
                let (key, n) = (slot.0.load(Relaxed), slot.1.swap(0, Relaxed));
                // SAFETY: a key is the address of the `&'static Location` it was stored from.
                (key != 0 && n > 0).then(|| {
                    (
                        unsafe { &*(key as *const std::panic::Location<'static>) }.to_string(),
                        n,
                    )
                })
            })
            .collect();
        v.sort_by(|x, y| y.1.cmp(&x.1));
        let all = v.iter().map(|a| a.1).sum::<u64>() as f64 / frames;
        let named = v
            .iter()
            .take(8)
            .map(|(at, n)| format!("{at} {:.1}", *n as f64 / frames))
            .collect::<Vec<_>>()
            .join(", ");
        (all, named)
    }
}

#[cfg(feature = "diagnostics")]
static ANSWERED: Askers = Askers::new();
#[cfg(feature = "diagnostics")]
static ARENA_ASKERS: Askers = Askers::new();
#[cfg(feature = "diagnostics")]
static WRITERS: Askers = Askers::new();
/// The first 64 KiB blocks of the arena asked for with no piece since the
/// last line.
#[cfg(feature = "diagnostics")]
static FIRST_ARENA: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// Pieces made by bind bit, since the last line.
#[cfg(feature = "diagnostics")]
static BIND_BITS: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
/// Shader writes declared by the piece's bind, since the last line.
#[cfg(feature = "diagnostics")]
static WRITE_BINDS: Mutex<BTreeMap<u16, u64>> = Mutex::new(BTreeMap::new());
/// The classes of the pieces of kind "other" seen, each named once.
#[cfg(feature = "diagnostics")]
static OTHER_CLASSES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Diagnostics, since the start: buffer objects made over bytes of a live
/// piece, by whether the bytes are the first object's exactly or only meet
/// them, and by whether the first object's header is still as it was made.
#[cfg(feature = "diagnostics")]
static OVER: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// The first of them, named.
#[cfg(feature = "diagnostics")]
static OVER_NAMED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Diagnostics: buffer object `object` is made over bytes of the live
/// piece `old` at `address`: counted by what the two are, the first 24
/// named with the title's chain at the second making. A live piece's
/// object was not ended by the title (`ended`); whether it is still there
/// is read from its header: its memory (+0x18) the piece's system copy
/// and, unless it is a constant buffer (whose +0x38 is a view record), its
/// +0x38 the piece's address. A header that changed is a placed object
/// whose chunk was used again with no end.
#[cfg(feature = "diagnostics")]
#[allow(clippy::too_many_arguments)]
fn made_over(
    address: u64,
    old: &Piece,
    made: u64,
    object: usize,
    vtable: usize,
    system: usize,
    len: usize,
    bind: u16,
) {
    let word = |at: usize| {
        let mut held = [0u8; 8];
        crate::host::read_title((old.object + at) as *const u8, &mut held)
            .then(|| u64::from_le_bytes(held))
    };
    let as_made =
        word(0x18) == Some(old.system as u64) && (old.bind & 4 != 0 || word(0x38) == Some(address));
    let same_bytes = old.system == system && old.used == len;
    let case = usize::from(!same_bytes) * 2 + usize::from(!as_made);
    OVER[case].fetch_add(1, Relaxed);
    static NAMED: AtomicU64 = AtomicU64::new(0);
    if NAMED.fetch_add(1, Relaxed) < 24 {
        OVER_NAMED.lock().unwrap_or_else(|e| e.into_inner()).push(format!(
            "first: object {:#x} {:?} bind {:#x} memory {:#x}+{:#x} made {} makings ago, its header {}; second: \
             object {object:#x} {:?} bind {bind:#x} memory {system:#x}+{len:#x}; by {}",
            old.object,
            old.kind,
            old.bind,
            old.system,
            old.used,
            made.saturating_sub(old.id),
            if as_made { "as it was made" } else { "changed" },
            kind_of(vtable),
            crate::writers::chain_text(&crate::writers::title_chain()),
        ));
    }
}

/// Diagnostics: a piece made with bind `bind`: counted by bit; one with a
/// vertex or index bit and the constant-buffer bit (its +0x38 a record,
/// which the rewritten loads would bind as an address) is named once; a
/// class of kind "other" is named once.
#[cfg(feature = "diagnostics")]
fn made_bind(bind: u16, kind: Kind, vtable: usize) {
    for (bit, n) in BIND_BITS.iter().enumerate() {
        if bind >> bit & 1 != 0 {
            n.fetch_add(1, Relaxed);
        }
    }
    if bind & 3 != 0 && bind & 4 != 0 {
        add(VERTEX_CONSTANT, 1);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                bind = format_args!("{bind:#x}"),
                vtable = format_args!("{vtable:#x}"),
                "pieces: a buffer with a vertex or index bind and the constant-buffer bit has a piece; its +0x38 is a \
                 view record, which the root view loads take for an address (said once; counted)"
            )
        });
    }
    if kind == Kind::Other {
        let mut seen = OTHER_CLASSES.lock().unwrap_or_else(|e| e.into_inner());
        if !seen.contains(&vtable) {
            seen.push(vtable);
            tracing::debug!(
                vtable = format_args!("{vtable:#x}"),
                bind = format_args!("{bind:#x}"),
                "pieces: a piece of a buffer object of another class than placed buffers and vertex buffers (said once \
                 per class)"
            );
        }
    }
}

/// The frame lines (diagnostics), with the range open.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    if RANGE[1].load(Relaxed) == 0 {
        return;
    }
    let c: [u64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed));
    let per = |i: usize| c[i] as f64 / frames;
    let mb = |i: usize| c[i] as f64 / 1e6 / frames;
    let (live, live_bytes, large, own, resting, waiting) =
        state().as_ref().map_or((0, 0, 0, 0, 0, 0), |s| {
            (
                s.pieces.len(),
                s.pieces.values().map(|p| p.len).sum::<u64>(),
                s.buffers.values().filter(|b| b.free.is_some()).count(),
                s.buffers.values().filter(|b| b.free.is_none()).count(),
                s.resting.len(),
                ready::queue().map_or(s.bytes, |queue| queue.waiting()),
            )
        });
    tracing::debug!(
        "  pieces per frame: made {:.2} placed, {:.2} vertex copies, {:.2} other ({:.2} MB, {:.2} ms on the making \
         threads); vertex copies' fills {:.2} ({:.3} MB), fills with no piece {:.2}; copies sent up {:.2} ({:.2} MB); \
         released by the allocator {:.2}, at their object's end {:.2} (ends of objects in the arena with no piece \
         {:.2}), at their object's making again {:.2}; spaces free again once the submissions started at their \
         release finished {:.2}; buffer objects made over bytes a live piece has {:.2} ({:.3} MB of such bytes); large \
         buffers made {:.3}, own buffers made {:.3}; now \
         {live} pieces ({} MB), {large} large buffers, {own} own buffers, {resting} spaces waiting, {:.1} MB up \
         waiting; refused (served from title memory) {}: no slot {}, no buffer {}; upload memory refused {}, reads \
         not all there {}, waits for upload memory {:.2} ({:.2} gave up after 1 s)",
        per(MADE),
        per(MADE + 1),
        per(MADE + 2),
        mb(MADE_BYTES),
        c[MADE_US] as f64 / 1e3 / frames,
        per(FILLS),
        mb(FILL_BYTES),
        per(FILLS_NO_PIECE),
        per(UPLOADED),
        mb(UPLOADED_BYTES),
        per(RELEASED),
        per(ENDED),
        per(ENDED_NO_PIECE),
        per(REMADE),
        per(SETTLED),
        per(OVER_LIVE),
        mb(OVER_BYTES),
        per(LARGE_MADE),
        per(OWN_MADE),
        live_bytes >> 20,
        waiting as f64 / 1e6,
        c[REFUSED],
        c[NO_SLOT],
        c[NO_BUFFER],
        c[NO_UPLOAD],
        c[UNREADABLE],
        per(WAITS),
        per(WAIT_TIMEOUTS),
    );
    if c[UPLOAD_BEFORE_MERGE] != 0 {
        tracing::debug!(
            "  pieces per frame: {:.2} uploads before merging, {:.2} joined into an earlier copy",
            per(UPLOAD_BEFORE_MERGE),
            per(UPLOADS_MERGED),
        );
    }
    let n = crate::sparse::counts(crate::sparse::Class::Geometry);
    let mib = |b: u64| b as f64 / (1 << 20) as f64;
    // What the live pieces would hold with memory in steps of each size:
    // the steps any piece lies on (the pieces are in address order).
    const STEPS: [u64; 4] = [64 << 10, 256 << 10, 1 << 20, 4 << 20];
    let on_steps: [u64; 4] = state().as_ref().map_or([0; 4], |s| {
        let mut held = [0u64; 4];
        let mut next = [0u64; 4];
        for (&address, p) in &s.pieces {
            for (i, step) in STEPS.iter().enumerate() {
                let first = (address / step).max(next[i]);
                let end = (address + p.len).div_ceil(*step);
                if end > first {
                    held[i] += (end - first) * step;
                    next[i] = end;
                }
            }
        }
        held
    });
    tracing::debug!(
        "  pieces, the large buffers as reserved buffers with memory where pieces lie (tiled resources tier {}; from \
         tier 2): {} alive ({:.0} MB reserved, {:.1} MB with memory in {} chunks mapped); per frame: chunks mapped \
         {:.2}, unmapped {:.2}, the copy queue told to wait for mappings {:.2}; since the start: pieces refused for \
         want of a chunk's memory {} (expected 0), large buffers made whole instead {}; the live pieces lie on {:.0} \
         MB in steps of 64 KiB, {:.0} of 256 KiB, {:.0} of 1 MiB, {:.0} of 4 MiB (own buffers with them)",
        n.tier,
        n.buffers,
        mib(n.reserved),
        mib(n.held),
        n.mapped,
        n.maps as f64 / frames,
        n.unmaps as f64 / frames,
        per(COPY_WAITS),
        n.refused,
        n.whole,
        mib(on_steps[0]),
        mib(on_steps[1]),
        mib(on_steps[2]),
        mib(on_steps[3]),
    );
    let (answered, answerers) = ANSWERED.take(frames);
    let (arena, arena_askers) = ARENA_ASKERS.take(frames);
    let first: Vec<u64> =
        std::mem::take(&mut *FIRST_ARENA.lock().unwrap_or_else(|e| e.into_inner()));
    tracing::debug!(
        "  pieces per frame, lookups answered from pieces {answered:.0} ({answerers}; a bind kept by a draw's memo or \
         a staged view asks once); arena addresses with no piece \
         answered as title memory {arena:.1} ({arena_askers}; the first blocks: {})",
        first
            .iter()
            .map(|b| format!("{:#x}", b << 16))
            .collect::<Vec<_>>()
            .join(", "),
    );
    let (writes, writers) = WRITERS.take(frames);
    let binds: BTreeMap<u16, u64> =
        std::mem::take(&mut *WRITE_BINDS.lock().unwrap_or_else(|e| e.into_inner()));
    tracing::debug!(
        "  pieces per frame, shader writes declared into pieces {writes:.2} ({writers}; {:.2} MB), by kind {}, by bind \
         {}; into the range with no piece {:.2}",
        mb(WRITE_BYTES),
        KINDS
            .iter()
            .enumerate()
            .map(|(i, k)| format!("{k} {:.2}", per(WRITES + i)))
            .collect::<Vec<_>>()
            .join(", "),
        binds
            .iter()
            .map(|(b, n)| format!("{b:#x} {:.2}", *n as f64 / frames))
            .collect::<Vec<_>>()
            .join(", "),
        per(WRITES_NO_PIECE),
    );
    tracing::debug!(
        "  pieces per frame, the layer's reads at a piece's address, from its system copy: {}; of pieces a program was \
         declared to write (the card's bytes differ): {}; at an address of the range with no piece {:.2}; rectangles \
         whose system copy was gone at submission (not drawn) {:.2}; writes of ours refused (expected 0): {}; \
         writes of ours into a live piece's system copy (expected 0): bottom-of-pipe \
         {:.2}, title copies {:.2}",
        READERS
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{r} {:.2}", per(READS + i)))
            .collect::<Vec<_>>()
            .join(", "),
        READERS
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{r} {:.2}", per(READS_WRITTEN + i)))
            .collect::<Vec<_>>()
            .join(", "),
        per(READ_NO_PIECE),
        per(RECTS_GONE),
        REFUSALS
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{r} {:.2}", per(REFUSED_WRITES + i)))
            .collect::<Vec<_>>()
            .join(", "),
        per(OURS),
        per(OURS + 1),
    );
    let bits: Vec<String> = BIND_BITS
        .iter()
        .enumerate()
        .filter_map(|(bit, n)| {
            let n = n.swap(0, Relaxed);
            (n > 0).then(|| format!("{:#x} {:.2}", 1u32 << bit, n as f64 / frames))
        })
        .collect();
    tracing::debug!(
        "  pieces per frame, the title's premises: pieces made by bind bit {}; with a vertex or index bit and the \
         constant-buffer bit {:.2} (expected 0); vertex copies filled again after a lookup answered from them {:.2} (expected 0); \
         ray-tracing vertex headers outside the vertex buffer's piece {:.2}; compute graph sources with no piece \
         {:.2}, asking past their piece's end {:.2}",
        if bits.is_empty() {
            "none".to_owned()
        } else {
            bits.join(", ")
        },
        per(VERTEX_CONSTANT),
        per(FILLED_BOUND),
        per(HEADER_OUTSIDE),
        per(ALIAS_NO_PIECE),
        per(ALIAS_PAST_END),
    );
    let over: Vec<u64> = OVER.iter().map(|n| n.load(Relaxed)).collect();
    if over.iter().any(|&n| n > 0) {
        tracing::debug!(
            "  pieces, buffer objects made over bytes of a live piece since the start: over the same bytes, the first \
             object's header as it was made {}, changed {}; over other bytes that meet them, as it was made {}, \
             changed {}",
            over[0],
            over[1],
            over[2],
            over[3],
        );
        for line in
            std::mem::take(&mut *OVER_NAMED.lock().unwrap_or_else(|e| e.into_inner())).iter()
        {
            tracing::debug!("  pieces, a buffer object made over bytes of a live piece: {line}");
        }
    }
}
