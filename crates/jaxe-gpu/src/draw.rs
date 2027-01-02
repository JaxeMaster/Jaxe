//! Draws on the host GPU (decision 0007, step 3). A list keeps the state
//! the title sets for its draws (pipeline, descriptor heaps, root
//! arguments, vertex and index buffers, targets); each draw then brings the
//! host list up to date: the host pipeline and our root signature, the
//! user data the translated shaders read, the host copies of the buffers
//! and descriptors they read, and the states of the textures involved.
//! State the host keeps across draws (viewports, scissors, blend factor,
//! stencil reference, topology, targets) is set on the host list as the
//! title sets it.

pub(crate) mod cull_trace;
mod mesh_pair;
#[cfg(test)]
mod focused_bloom;
pub(crate) mod native_roots;
mod ret_b;
pub(crate) mod vrs;

use std::sync::atomic::{AtomicU64, Ordering};

use jaxe_shader::{ResourceType, RootType, UsedResource};

use crate::askwhy::{Ask, Who};
use crate::descriptor::View;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use crate::host::HostList;
use crate::object::This;
use crate::pipeline::host::HostPipeline;
use crate::tablefill::Described;

/// Inline-first buffer for root constants (up to 16 dwords without heap
/// allocation), spilling to `Vec` only for oversized signatures.
#[derive(Debug, Clone)]
struct SmallWords {
    len: usize,
    inline: [u32; 16],
    extra: Vec<u32>,
}

impl Default for SmallWords {
    #[inline]
    fn default() -> Self {
        Self {
            len: 0,
            inline: [0; 16],
            extra: Vec::new(),
        }
    }
}

impl SmallWords {
    #[inline]
    fn write_at(&mut self, offset: usize, values: &[u32]) {
        let end = offset + values.len();
        if self.extra.is_empty() && end <= 16 {
            if end > self.len {
                self.inline[self.len..end].fill(0);
                self.len = end;
            }
            self.inline[offset..end].copy_from_slice(values);
            return;
        }
        if self.extra.is_empty() {
            self.extra.extend_from_slice(&self.inline[..self.len]);
        }
        if self.extra.len() < end {
            self.extra.resize(end, 0);
        }
        self.extra[offset..end].copy_from_slice(values);
    }

    #[inline]
    fn clear(&mut self) {
        self.len = 0;
        self.extra.clear();
    }
}

impl std::ops::Deref for SmallWords {
    type Target = [u32];
    #[inline]
    fn deref(&self) -> &[u32] {
        if self.extra.is_empty() {
            &self.inline[..self.len]
        } else {
            &self.extra
        }
    }
}

impl std::ops::DerefMut for SmallWords {
    #[inline]
    fn deref_mut(&mut self) -> &mut [u32] {
        if self.extra.is_empty() {
            &mut self.inline[..self.len]
        } else {
            &mut self.extra
        }
    }
}

/// A root argument as the title set it.
#[derive(Debug, Clone, Default)]
enum Root {
    #[default]
    None,
    /// A descriptor table's first descriptor (an address in a heap).
    Table(u64),
    Constants(SmallWords),
    /// A root view's GPU address, and the size the engine's setter stored
    /// for it right before the bind (`crate::rootsize`; 0: none).
    View(u64, u64),
}

static REC_PARTS: [crate::prof::Counter; 4] = [const { crate::prof::Counter::new(0) }; 4];
static DRAW_PARTS: [crate::prof::Counter; 4] = [const { crate::prof::Counter::new(0) }; 4];
static SC_STATS: [crate::prof::Counter; 7] = [const { crate::prof::Counter::new(0) }; 7];

#[inline(always)]
fn rec_tsc() -> u64 {
    crate::prof::tsc()
}

struct TscAdd(&'static crate::prof::Counter, u64);
impl Drop for TscAdd {
    #[inline]
    fn drop(&mut self) {
        self.0
            .fetch_add(rec_tsc().wrapping_sub(self.1), Ordering::Relaxed);
    }
}

pub(crate) fn take_rec_profile() -> [u64; 4] {
    std::array::from_fn(|i| REC_PARTS[i].swap(0, Ordering::Relaxed))
}

/// Returns `(sc_hits, miss_plan, miss_env, miss_serial, miss_indexed, miss_owed, miss_other,
/// stand_tsc, viewed_tsc, put_tsc, bind_rest_tsc)`.
pub(crate) fn take_draw_diag() -> [u64; 11] {
    let mut out = [0u64; 11];
    for i in 0..7 {
        out[i] = SC_STATS[i].swap(0, Ordering::Relaxed);
    }
    for i in 0..4 {
        out[7 + i] = DRAW_PARTS[i].swap(0, Ordering::Relaxed);
    }
    out
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct VertexView {
    address: u64,
    size: u32,
    stride: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct IndexView {
    address: u64,
    size: u32,
    format: u32,
}

/// What a depth view does with its texture ([`depth_state`]): writes it
/// or only tests it, as the legacy state of each
/// (`crate::host::HostList::uses`).
const DEPTH_WRITE: u32 = 0x10;
const DEPTH_READ: u32 = 0x20;

thread_local! {
    /// While a stage's tables are walked (`State::bind`): whether that
    /// stage's shader can store to buffers (`Translated::stores`).
    static STORES: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// The grid of pixels last read after a draw on this thread
    /// (`State::cells_after`): the host list, the target and the grid's
    /// first slot. The next draw there takes it as its "before".
    #[cfg(feature = "diagnostics")]
    static CELLS_READ: std::cell::Cell<(usize, usize, u64)> = const { std::cell::Cell::new((0, 0, 0)) };
    /// While a draw or dispatch is prepared (`State::bind`): the title
    /// textures its views move to unordered access, and those it reads
    /// through a view in another format that is a view of the texture
    /// itself (`crate::formatviews`).
    static CAST_USE: std::cell::RefCell<CastUse> = const {
        std::cell::RefCell::new(CastUse {
            written: Vec::new(),
            #[cfg(feature = "diagnostics")]
            read: Vec::new(),
            #[cfg(feature = "diagnostics")]
            both: false,
        })
    };
}

/// The pixel shaders of the title's decoration bake (the title:
/// `PS_BakeDecorations_*`), by the first 16 hex digits of their hash as the
/// frame listings print it. They draw into a 256x256 corner of 2048x2048
/// targets and name no texture in a table.
pub(crate) const BAKE_PIXEL_SHADERS: [&str; 12] = [
    // PS_BakeDecorations_*
    "c0a7fe77b1862e10",
    "0d1575a396dfe513",
    "b7cfd8dda91ebb6b",
    "280967ad158cee0b",
    // PS_DecorationBlend_* (one-time character decoration passes, #335)
    "fcee612943c008e0",
    "d126bcae5d5d8d26",
    // One-time env BRDF / area light / hair phase LUT integration (e4d137db, #335):
    // dropped once, these targets stay zeroed (black skin, crushed interiors).
    "a467d848ace5810d",
    "8992ac65c3b6b5eb",
    "f9b6e2728e0628b0",
    "1b86ffadd1d70850",
    "8919e24c5ce2816a",
    "2a0d503ba0532798",
];

// A buffer range a shader names through an unordered access view is given
// to shaders as written (snapshot before the submission, compare and write
// back after) only if that shader's code can store to buffers. The title
// binds buffers its shaders only read through such views, and every range
// declared costs a snapshot and a compare of its bytes: 3.97 GB a frame in
// 31 submissions, 0.49 s of snapshots and 0.28 s of comparing.

/// What the quad sample mask does to a draw ([`State::quad_class`]).
#[derive(Clone, Copy)]
enum Quad {
    /// Every pixel of the quad as the pipeline's own sample mask has it: drawn
    /// with the pipeline.
    Whole,
    /// Bit `(x & 1) | (y & 1) << 1` set: the pixel at window position (x, y)
    /// has a sample enabled; and whether a pixel has some of its samples but
    /// not all (drawn as if all were: the variant kills whole pixels).
    Pixels(u32, bool),
}

/// Diagnostics: the quad sample mask's counts ([`quad_report`]).
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
enum QuadN {
    /// Per frame: masks set, of them not all enabled, of those put back by a
    /// pipeline set before a draw used them, and of those a draw used (of
    /// several set before one draw, the last).
    Set,
    SetOther,
    ResetUnused,
    UsedSets,
    /// Per frame: draws with a mask other than their pipeline's, by the
    /// pixels of the quad it enables (none: drawn for what their first stage
    /// stores), then 1 to 4.
    Pixels0,
    Pixels1,
    Pixels2,
    Pixels3,
    Pixels4,
    /// Per frame: of those, drawn with the variant, drawn whole, and with a
    /// pixel of only some of its samples; draws not recorded (no pixel).
    Variant,
    Whole,
    Partial,
    Skipped,
    /// Since the start: pixel programs' variants translated, of programs the
    /// console depth-tests before they run, of those storing through views;
    /// variant pipelines made, of them given a pixel stage.
    Translated,
    TranslatedFirst,
    TranslatedFirstStores,
    Made,
    MadeStage,
}

#[cfg(feature = "diagnostics")]
static QUAD: [AtomicU64; 18] = [const { AtomicU64::new(0) }; 18];

#[cfg(feature = "diagnostics")]
fn quad_count(n: impl Into<usize>, by: u64) {
    QUAD[n.into()].fetch_add(by, Ordering::Relaxed);
}

#[cfg(feature = "diagnostics")]
impl From<QuadN> for usize {
    fn from(n: QuadN) -> usize {
        n as usize
    }
}

/// Diagnostics: a pixel program's quad mask variant was translated; whether the
/// console depth-tests the program before it runs, and whether it stores.
#[cfg(feature = "diagnostics")]
pub(crate) fn quad_variant_translated(first: bool, stores: bool) {
    quad_count(QuadN::Translated, 1);
    if first {
        quad_count(QuadN::TranslatedFirst, 1);
        if stores {
            quad_count(QuadN::TranslatedFirstStores, 1);
        }
    }
}

/// Diagnostics: a quad mask variant pipeline was made; whether it was given a
/// pixel stage.
#[cfg(feature = "diagnostics")]
pub(crate) fn quad_variant_made(stage: bool) {
    quad_count(QuadN::Made, 1);
    if stage {
        quad_count(QuadN::MadeStage, 1);
    }
}

/// Diagnostics: each distinct quad sample mask value, the first time it is set
/// (at most 1,024 of them).
#[cfg(feature = "diagnostics")]
fn quad_value_seen(mask: u64) {
    static SEEN: std::sync::Mutex<Option<crate::host::FastSet<u64>>> = std::sync::Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(Default::default);
    if seen.len() < 1024 && seen.insert(mask) {
        let fields = [0, 1, 2, 3].map(|i| format!("{:#06x}", (mask >> (16 * i)) & 0xffff));
        tracing::debug!(
            frame = crate::frame::current(),
            "quad sample mask: first set: {mask:#018x} (by pixel of the quad, x even y even, x odd y even, x even y \
             odd, x odd y odd: {})",
            fields.join(" ")
        );
    }
}

/// The quad sample mask lines (diagnostics), per frame and since the start.
#[cfg(feature = "diagnostics")]
fn quad_report(frames: f64) {
    use QuadN::*;
    let take = |n: QuadN| QUAD[n as usize].swap(0, Ordering::Relaxed) as f64 / frames;
    let [set, other, reset, used] = [Set, SetOther, ResetUnused, UsedSets].map(take);
    let [p0, p1, p2, p3, p4] = [Pixels0, Pixels1, Pixels2, Pixels3, Pixels4].map(take);
    let [variant, whole, partial, skipped] = [Variant, Whole, Partial, Skipped].map(take);
    let total = |n: QuadN| QUAD[n as usize].load(Ordering::Relaxed);
    tracing::debug!(
        "  quad sample mask, per frame: {set:.1} set ({other:.1} not all enabled, {used:.1} of those used by a draw, \
         {reset:.1} put back by a pipeline set before any draw used them); draws with a mask other than their \
         pipeline's: {:.1} by the pixels of the quad enabled: 1 {p1:.1}, 2 {p2:.1}, 3 {p3:.1}, 4 (fewer samples) \
         {p4:.1}, none {p0:.1} (drawn for their stores); {variant:.1} drawn with the variant, {whole:.1} drawn whole \
         (its variant not made yet, or none), {partial:.1} with a pixel of only some of its samples enabled (drawn as \
         all of them); {skipped:.1} draws not recorded (no pixel enabled); since the start: {} pixel programs' \
         variants translated ({} of programs the console depth-tests before they run, {} of those storing through \
         views, which the variant runs for pixels the depth test rejects), {} variant pipelines made ({} given a pixel \
         stage)",
        p0 + p1 + p2 + p3 + p4,
        total(Translated),
        total(TranslatedFirst),
        total(TranslatedFirstStores),
        total(Made),
        total(MadeStage),
    );
}

/// The indirect lines (diagnostics): root views inside list blocks, per
/// frame.
#[cfg(feature = "diagnostics")]
pub(crate) fn window_report(frames: f64) {
    split_report(frames);
    quad_report(frames);
    let views = UPLOAD_VIEWS[0].swap(0, Ordering::Relaxed);
    let bytes = UPLOAD_VIEWS[1].swap(0, Ordering::Relaxed);
    if views > 0 {
        tracing::debug!(
            "  root views inside a block their list handed out (the list's allocation method): {:.1} a frame, {:.3} MB \
             a frame of blocks shown from the list's upload memory, no copy of title memory",
            views as f64 / frames,
            bytes as f64 / 1e6 / frames,
        );
    }
}

/// Diagnostics: an unordered access view a command binds, as
/// [`State::note_views`] tells them apart: title memory `[start, end)`, or a
/// texture by the title's resource (a placed one by its memory's address).
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewKey {
    Range(u64, u64),
    Texture(usize),
}

#[cfg(feature = "diagnostics")]
impl ViewKey {
    /// Whether the two name memory in common.
    fn meets(&self, other: &ViewKey) -> bool {
        match (self, other) {
            (ViewKey::Range(a, b), ViewKey::Range(c, d)) => a < d && c < b,
            (ViewKey::Texture(a), ViewKey::Texture(b)) => a == b,
            _ => false,
        }
    }
}

/// Diagnostics: a view bound in a host list: the title's barrier calls
/// ordering execute-indirect recorded into the list before its last bind,
/// and the barrier calls of any kind before its last bind by a command
/// that may store, if one did (`crate::barriers::epochs`).
#[cfg(feature = "diagnostics")]
struct Bound {
    key: ViewKey,
    ordering: u64,
    stored: Option<u64>,
}

/// Diagnostics: the unordered access views bound in one host list (its
/// number, [`HostList::id`]), whether an indirect execution of the title's
/// record was recorded into it, and the keys of the command in hand.
#[cfg(feature = "diagnostics")]
#[derive(Default)]
struct Views {
    list: u64,
    bound: Vec<Bound>,
    indirect: bool,
    keys: Vec<ViewKey>,
}

#[cfg(feature = "diagnostics")]
impl crate::host::Reuse for Views {
    fn reuse(&mut self) {
        self.list = 0;
        self.bound.reuse();
        self.indirect = false;
        self.keys.reuse();
    }
}

#[test]
#[ignore = "requires D3D12 and the default road sampling settings"]
fn road_sampler_tracks_rebound_heaps_and_pending_writes() {
    use crate::sampler::{ROAD_SLOT, ROAD_SOURCE, ROAD_WORD};
    assert!(crate::sampler::protect_road());
    let mut state = Box::<State>::default();
    let selector = |state: &State| state.host_word(false, ROAD_WORD, 0, 0, None);
    assert_eq!(selector(&state), 0);
    for (count, expected) in [(128, ROAD_SLOT), (2048, 0), (75, 0), (76, ROAD_SLOT)] {
        let heap = crate::descriptor::test_sampler_heap(count);
        let mut words = [0u32; 27];
        words[1..4].copy_from_slice(&[1, 1, 2]);
        words[6..9].fill(1);
        words[10] = 12.0f32.to_bits();
        words[12] = (-1.5f32).to_bits();
        words[13] = 1;
        words[16] = 1;
        let set = |h, w: &[u32; 27]| {
            crate::descriptor::create_sampler_x(std::ptr::null(), w, h);
        };
        let handle = heap.handle(ROAD_SOURCE);
        if let Some(h) = handle {
            set(h, &words);
        }
        state.set_heaps(&[std::ptr::from_ref(heap.as_ref()).cast()]);
        assert_eq!(selector(&state), expected);
        if let Some(h) = handle {
            let host = heap.host().unwrap();
            assert!(matches!(host.mirror(ROAD_SOURCE, h, true),
                Some(crate::descriptor::View::ConsoleSampler(w)) if w == words));
            words[12] = 0;
            set(h, &words);
            host.mirror_sampler(ROAD_SOURCE, h);
            assert!(matches!(host.mirror(ROAD_SOURCE, h, true),
                Some(crate::descriptor::View::ConsoleSampler(w)) if w == words));
            assert_eq!(selector(&state), expected);
        }
        state.set_heaps(&[]);
        assert_eq!(selector(&state), 0);
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires D3D12; two real shader-visible heaps, no title"]
fn every_rebound_stride_table_lives_until_the_list_is_released() {
    let list = crate::host::host().unwrap().new_list().unwrap();
    let heaps = [
        crate::descriptor::test_view_heap(),
        crate::descriptor::test_view_heap(),
    ];
    let mut state = Box::<State>::default();
    for heap in &heaps {
        state.set_heaps(&[std::ptr::from_ref(heap.as_ref()).cast()]);
        let host = heap.host().unwrap();
        assert_eq!(state.heap_buffers(&list), host.strides_gpu());
        assert_eq!(
            host.buffer_views_frame.load(Ordering::Acquire),
            crate::frame::current()
        );
    }
    for heap in &heaps {
        assert!(list.kept_for_test(heap.host().unwrap().strides_buffer().unwrap()));
    }
    list.close();
    list.release();
    for heap in &heaps {
        assert!(!list.kept_for_test(heap.host().unwrap().strides_buffer().unwrap()));
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires D3D12 and a private shader-visible heap"]
fn heap_pass_keeps_updated_buffer_ranges_without_requeueing_its_own_refresh() {
    use crate::{descriptor, shadow};

    let device = crate::host::host().unwrap();
    let bytes = 65536;
    let memory = crate::resource::Memory::zeroed(bytes, 65536).unwrap();
    let base = memory.address();
    shadow::register(0, base, bytes);
    let heap = descriptor::test_view_heap_with_records();
    let host = heap.host().unwrap();
    let mut state = Box::<State>::default();
    state.set_heaps(&[std::ptr::from_ref(heap.as_ref()).cast()]);
    let handle = heap.handle(0).unwrap();
    let mut resource = [0; 14];
    resource[0] = 1;
    resource[4] = bytes as u32;
    let write = |first| {
        let mut desc = [0; 16];
        desc[1] = 1;
        desc[2] = 5768;
        desc[4] = first;
        desc[6] = 8;
        desc[7] = 16;
        desc[10] = base as u32;
        desc[11] = (base >> 32) as u32;
        descriptor::create_placed_srv(std::ptr::null(), &resource, &desc, handle);
    };
    for first in [0, 8] {
        let list = device.new_list().unwrap();
        write(first);
        assert!(host.has_buffer_changes());
        assert!(!host.keeps(0));
        // Simulate the next frame and force a fresh table bind.
        state.heap_tables[0] = Default::default();
        host.buffer_views_frame.store(u64::MAX, Ordering::Release);
        assert_eq!(state.heap_buffers(&list), host.strides_gpu());
        assert!(host.keeps(0));
        assert!(list.kept_for_test(host.strides_buffer().unwrap()));
        let range = {
            let heaps = HEAP_PICKS.lock().unwrap();
            let picks = &heaps.as_ref().unwrap()[&(std::ptr::from_ref(host) as usize)];
            picks.slots[&0]
                .copy
                .as_ref()
                .map(|(_, from, to)| (*from, *to))
        };
        let from = base + u64::from(first) * 16;
        assert_eq!(range, Some((from, from + 128)));
        assert_eq!(host.has_buffer_changes(), !crate::perf_flags::aim_streaming());
        list.close();
        list.release();
    }
    // A table draw still has to tell the next pass about a slot it makes.
    write(16);
    assert_eq!(host.buffer_changes(), vec![0]);
    assert!(host.mirror(0, handle, true).is_some());
    assert_eq!(host.buffer_changes(), vec![0]);
    host.buffer_slot_freed(0);
    assert_eq!(host.buffer_changes(), vec![0]);
    // A write arriving after the pass took its work list still needs a visit,
    // even if the ongoing pass happens to see the new view.
    write(24);
    let pass = descriptor::host::By::HeapPass;
    assert!(host.mirror_by(0, handle, pass).is_some());
    assert_eq!(host.buffer_changes(), vec![0]);
    drop(heap);
    shadow::unregister(0, base);
}

#[derive(Clone, Copy, Default)]
struct RootResolved {
    addr: u64,
    size: u64,
    gpu: u64,
    valid: bool,
}

#[derive(Default)]
struct RootCache {
    key: (u64, (u64, u64), u64, u64, usize),
    slots: [Vec<[RootResolved; 3]>; 2],
}

impl RootCache {
    fn clear(&mut self) {
        self.key = (0, (0, 0), 0, 0, 0);
        for side in &mut self.slots {
            for arr in side.iter_mut() {
                arr[0].valid = false;
                arr[1].valid = false;
                arr[2].valid = false;
            }
        }
    }

    #[inline]
    fn sync(&mut self, key: (u64, (u64, u64), u64, u64, usize)) {
        if self.key != key {
            self.clear();
            self.key = key;
        }
    }

    #[inline(always)]
    fn get(&self, compute: bool, slot: u8, kind: usize, addr: u64, size: u64) -> Option<u64> {
        let entry = &self.slots[usize::from(compute)].get(usize::from(slot))?[kind];
        (entry.valid && entry.addr == addr && entry.size == size).then_some(entry.gpu)
    }

    #[inline]
    fn put(&mut self, compute: bool, slot: u8, kind: usize, addr: u64, size: u64, gpu: u64) {
        let side = &mut self.slots[usize::from(compute)];
        let s = usize::from(slot);
        if side.len() <= s {
            side.resize_with(s + 1, Default::default);
        }
        side[s][kind] = RootResolved {
            addr,
            size,
            gpu,
            valid: true,
        };
    }
}

/// What one title list has set, and what its host list was last given.
#[derive(Default)]
pub(crate) struct State {
    // Live RET-B scratch bytes in this recording. Nonzero retains dynamic leases until reset.
    ret_b_bytes: u64,
    reflection: Option<Box<(u64, crate::reflection::Pair)>>,
    fog: crate::fog::Pending,
    pipeline: usize,
    pipeline_owner: Option<crate::pipeline::Binding>,
    /// View heap, sampler heap.
    heaps: [usize; 2],
    graphics: Vec<Root>,
    compute: Vec<Root>,
    vertex: [VertexView; 32],
    index: IndexView,
    /// Bound render target and depth resources, for their host states.
    targets: Vec<usize>,
    depth: usize,
    /// The bound targets as one number, for the zones of the card's time
    /// (`crate::cardzones::mark`): another set, another zone.
    targets_key: u64,
    /// What the bound depth view needs of its texture ([`depth_state`]):
    /// `DEPTH_WRITE` or `DEPTH_READ`.
    depth_state: u32,
    /// The host list's last uses of its textures (`HostList::uses_key`)
    /// and the depth view's use when the targets were last noted as used:
    /// while both are the same they are not noted again
    /// ([`State::targets_used`]). Dropped whenever the targets are set.
    targets_noted: Option<((u64, u64), u32)>,
    /// The title's primitive topology (the host's may differ).
    topology: u32,
    /// What the title set that goes straight onto the host list, kept for
    /// the host list that continues this one after a cut ([`State::replay`]):
    /// whether a topology was set, the render target and depth handles, the
    /// viewports, the scissors, the blend factor and the stencil reference.
    topology_set: bool,
    target_handles: Vec<u64>,
    depth_handle: u64,
    targets_set: bool,
    /// The views those handles named when the title set the targets: what
    /// the host list is given when the targets are set on it again
    /// ([`State::set_again`]), whatever the title wrote into the
    /// descriptors since.
    target_views: Vec<crate::descriptor::RtvRecord>,
    depth_view: Option<crate::descriptor::RtvRecord>,
    viewports: Vec<D3D12_VIEWPORT>,
    scissors: Vec<RECT>,
    blend: Option<[f32; 4]>,
    corona: crate::corona::Override,
    stencil: Option<u32>,
    depth_bounds: Option<[f32; 2]>,
    /// The quad sample mask the title set since it last set a pipeline
    /// ([`State::set_quad_mask`]); none: the pipeline's own sample mask on all
    /// four pixels of the quad. A host list that continues this one after a
    /// cut needs nothing of it: every draw picks its pipeline and sets the
    /// mask's dword ([`State::quad_pipeline`]).
    quad_mask: Option<u64>,
    /// What the mask does to a draw with the host pipeline at this address
    /// ([`State::quad_class`]), until the title sets a mask or a pipeline.
    quad_classed: Option<(usize, Quad)>,
    /// The pixels of the quad the draw being bound enables, for its pixel
    /// stage's dword (`jaxe_shader::emit::USER_QUAD_MASK`).
    quad_bits: u32,
    /// Diagnostics: a quad sample mask not all enabled was set and no draw has
    /// used it yet.
    #[cfg(feature = "diagnostics")]
    quad_unused: bool,
    /// Diagnostics: the unordered access views bound in the host list
    /// ([`State::note_views`]).
    #[cfg(feature = "diagnostics")]
    views: Views,
    /// What the host list has: pipeline, depth bias, root signature, heaps.
    host_pipeline: usize,
    host_depth_bias: Option<[f32; 3]>,
    /// Graphics, compute.
    host_roots: [usize; 2],
    /// The root arguments the host list has under those root signatures.
    sent: Sent,
    host_heaps: [usize; 2],
    /// The host list ([`HostList::id`]), bound heaps, and the view heap's table
    /// GPU address that [`State::heap_buffers`] and [`State::view_shifts`] last
    /// asked the list about: a bind of the same skips heap lookups and list locks.
    heap_tables: [(u64, [usize; 2], u64); 2],
    /// The dynamic slots the list holds: title heap, first, count; given
    /// back when the list has run, is reset or released.
    dynamic: Vec<(usize, u32, u32)>,
    /// The host resources of the views made at single slots of the list's
    /// own that its tables' lists name (views not staged, unsigned twins):
    /// held until the list has run.
    held: Vec<HeldResource>,
    /// The state's place in the order of lists
    /// (`crate::descriptor::stage::Live`): live from its first bind of
    /// tables through lists until the list has run or is reset, so the
    /// staged slots its lists name stay what they show meanwhile, with
    /// nothing held for them.
    live: crate::descriptor::stage::Live,
    /// The staged slots the host list's tables named and made readable
    /// ([`Seen`]).
    seen: Seen,
    /// Root UAVs bound as one-view tables in this list: (title heap, title
    /// address; 0 for none, 0) â†’ dynamic slot, and the host copy the slot
    /// shows: later draws of the list bring that one up to date, whatever
    /// copy the address would find by then (`shadow.rs` `tails`).
    root_uav_slots: crate::host::FastMap<(usize, u64, u64), RootSlot>,
    /// Graphics, compute: by root parameter, the view table the title bound
    /// there last, what describes it, and the list of a transient one
    /// ([`SlotTable`]).
    table_slots: [Vec<SlotTable>; 2],
    /// The lists of the title's persistent tables, by the table's index in
    /// its array (`crate::tablefill`): a persistent table is bound again
    /// at whatever slot with no fill, and its list stands while nothing
    /// wrote into it.
    persistent: Vec<Box<Built>>,
    /// Indices into `persistent` that hold state (`made` or `words` capacity),
    /// avoiding full-vec scans in `tables_done` and `clear`.
    persistent_active: Vec<u32>,
    /// What stands in a list's place while [`State::stand`] has it: a list
    /// is taken out and put back by its pointer, at every bind of a table.
    lent: Option<Box<Built>>,
    /// Single dynamic slots the list took and has not used yet, and the
    /// title heap they are of.
    singles: (usize, Vec<u32>),
    /// The raw view of each scratch chunk that holds lists, by the title
    /// heap and the chunk's buffer: its dynamic slot; under chunk 0, the
    /// slot that reads zeros for null constant views
    /// ([`State::null_constants`]).
    list_views: crate::host::FastMap<(usize, usize), u32>,
    /// The list ran and its dynamic slots were given back.
    tables_gone: bool,
    /// The blocks the list handed out to the title (`list.rs`,
    /// `allocate_upload`) since its reset.
    upload_blocks: Vec<UploadBlock>,
    upload_min: u64,
    upload_max: u64,
    last_upload: usize,
    root_cache: RootCache,
    /// The host lists the recording was continued on (cuts at waits).
    part: u64,
    /// Host list id whose kept COM pointers are cached in `kept_ptrs` so
    /// repeated draws on the same list avoid locking `HostList::deferred`.
    kept_list: u64,
    kept_ptrs: crate::host::FastSet<usize>,
    /// Vectors a bind fills and empties again ([`Scratch`]).
    scratch: Scratch,
    /// Host copies the list's draws found by address ([`Memo`]).
    memo: Memo,
    /// Local bump allocator over a host scratch slice to avoid per-draw `HostList::scratch` locks.
    local_scratch: LocalScratch,
    /// Cached `(heap_key, chunk, view_slot)` to bypass `list_views` map lookups on hits.
    last_list_view: (usize, usize, u32),
    /// Per-list cache of `view_entry` descriptors for carried `bytes_word` slots
    /// keyed by `(heap_key, kind, raw_record)`.
    list_bytes_views:
        crate::host::FastMap<(usize, ResourceType, [u64; 4]), (u32, View, bool, u64, u64, Counts)>,
    /// What the host list's vertex buffers and its index buffer were recorded
    /// from ([`InputKey`]); none: the next draw that reads them records them.
    input_vertex: Option<InputKey>,
    input_index: Option<InputKey>,
    /// The host copies those recordings named (whether the index buffer's,
    /// the copy, the address and bytes asked): a draw that records nothing
    /// again still notes its use of each ([`crate::shadow::Shadow::used_by`]).
    input_copies: Vec<(bool, std::sync::Arc<crate::shadow::Shadow>, u64, u64)>,
}

/// What a recording of the vertex buffers or the index buffer on a host list
/// rests on, beside the title's own set calls (which empty the note): the
/// list and its refreshes ([`HostList::refresh_key`]: another host list has
/// nothing set, and after the list's refreshes were emptied each copy is
/// asked again), the count of changes and the frame the host copies were
/// found at (as [`Memo`] keeps its answers), and the pipeline's vertex slots
/// (0 for the index buffer).
type InputKey = ((u64, u64), u64, u64, u32);

/// The host resource of a view made at a single slot of a list's own
/// ([`State::held`]).
struct HeldResource(#[allow(dead_code)] ID3D12Resource);
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for HeldResource {}

/// The repeat check found a skipped push of `what` (at `at`, under the
/// note `note`) missing: counted, the first 16 said.
#[cfg(feature = "diagnostics")]
fn repeat_differs(what: &str, at: u64, note: u64) {
    use crate::descriptor::host::drawstat;
    drawstat::add(drawstat::REPEAT_DIFFERENT, 1);
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) < 16 {
        tracing::warn!(
            at = format_args!("{at:#x}"),
            note,
            "bind path check: {what} was skipped as a repeat but its list does not have it (the first 16 are said)"
        );
    }
}

/// Who asks the bind path for a host copy by address, for the counts
/// (`drawstat::FINDS` + this, but for the last).
#[derive(Clone, Copy)]
enum Asker {
    Vertex,
    Index,
    RootCbv,
    ViewBias,
    Constants,
    Indirect,
    /// A buffer view of a table, resolved by `buffer_copy` (one or two
    /// finds).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    TableView,
    /// Counted apart (`drawstat::FIND_ROOT_SRV`).
    RootSrv,
}

impl Asker {
    #[cfg(feature = "diagnostics")]
    fn words(self) -> &'static str {
        match self {
            Asker::Vertex => "a vertex buffer",
            Asker::Index => "an index buffer",
            Asker::RootCbv => "a root constant view",
            Asker::RootSrv => "a root shader resource view",
            Asker::ViewBias => "a root view's bias",
            Asker::Constants => "a table's constant view",
            Asker::Indirect => "indirect arguments or count",
            Asker::TableView => "a table's buffer view",
        }
    }
}

/// Slots of a [`Memo`].
const MEMO_SLOTS: usize = 1024;

/// The host copies `crate::shadow::find` gave a list's draws, by (address,
/// length), one per slot by a hash of the two (a later answer takes the
/// slot); bytes of the fed heap are answered ahead of it ([`Memo::find`]). An answer stands while no change was told
/// (`crate::descriptor::stage::seq`: every change of what `find` answers
/// for an address is told, `crate::shadow`), in the frame it was given in.
/// Emptied when the count moves or the frame changes (at the next ask), and
/// when the list's tables are done or its state cleared: it holds copies no
/// longer than the list's own refreshes do, and never keeps a window of
/// memory outside buffers from being let go once its list has run
/// (`crate::shadow::let_go_idle` lets one go only when nothing else holds
/// it).
#[derive(Default)]
struct MemoSlots {
    slots: Vec<Option<(u64, u64, std::sync::Arc<crate::shadow::Shadow>, u64)>>,
    used_idx: Vec<u16>,
    last: (u64, u64, u16),
    /// Slots that hold an answer.
    filled: usize,
    /// The count of changes and the frame the answers were given at.
    seq: u64,
    frame: u64,
}

#[derive(Default)]
struct MemoRefresher {
    /// Dedup cache of ranges already sent to `list.defer_refresh` / `list.hold_copy`
    /// while `list.refresh_key()` stands unchanged, avoiding per-draw Mutex locks.
    refresh_key: (u64, u64),
    last: (usize, usize, usize),
    refreshed: crate::host::FastSet<(usize, usize, usize)>,
}

#[derive(Default)]
struct Memo {
    slots: MemoSlots,
    refresher: MemoRefresher,
    /// The copy the last indirect execution read ([`Memo::lend`]).
    lent: Option<std::sync::Arc<crate::shadow::Shadow>>,
}

impl MemoRefresher {
    fn clear(&mut self) {
        self.refreshed.clear();
        self.refresh_key = (0, 0);
        self.last = (0, 0, 0);
    }

    /// Calls `shadow.refresh` on `list`, skipping repeat locks of `HostList::deferred()`
    /// while `list.refresh_key()` is unchanged.
    #[track_caller]
    fn refresh(
        &mut self,
        list: &HostList,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: u64,
        len: u64,
        ask: Ask,
    ) {
        let key_now = list.refresh_key();
        if self.refresh_key != key_now {
            self.refreshed.clear();
            self.refresh_key = key_now;
            self.last = (0, 0, 0);
        }
        let sptr = std::sync::Arc::as_ptr(shadow) as usize;
        if shadow.only_held() {
            let entry = (sptr, 0, 0);
            if self.last == entry || !self.refreshed.insert(entry) {
                self.last = entry;
                shadow.used_again();
                #[cfg(feature = "diagnostics")]
                if shadow.fed() {
                    list.fed_read(address, len, ask);
                }
            } else {
                self.last = entry;
                shadow.refresh(list, address, len, ask);
            }
            return;
        }
        let clamped = len.min(shadow.left(address)) as usize;
        let entry = (sptr, address as usize, clamped);
        if self.last != entry && self.refreshed.insert(entry) {
            self.last = entry;
            shadow.refresh(list, address, len, ask);
        } else {
            self.last = entry;
        }
    }

    /// Calls `shadow.refresh_exact` on `list`, deduplicating per `refresh_key()`.
    #[track_caller]
    fn refresh_exact(
        &mut self,
        list: &HostList,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: u64,
        len: u64,
        ask: Ask,
    ) {
        let key_now = list.refresh_key();
        if self.refresh_key != key_now {
            self.refreshed.clear();
            self.refresh_key = key_now;
            self.last = (0, 0, 0);
        }
        let sptr = std::sync::Arc::as_ptr(shadow) as usize;
        if shadow.only_held() {
            let entry = (sptr, 0, 0);
            if self.last == entry || !self.refreshed.insert(entry) {
                self.last = entry;
                shadow.used_again();
                #[cfg(feature = "diagnostics")]
                if shadow.fed() {
                    list.fed_read(address, len, ask);
                }
            } else {
                self.last = entry;
                shadow.refresh_exact(list, address, len, ask);
            }
            return;
        }
        let clamped = len.min(shadow.left(address)) as usize;
        let entry = (
            sptr,
            address as usize,
            clamped | (1usize << (usize::BITS - 1)),
        );
        if self.last != entry && self.refreshed.insert(entry) {
            self.last = entry;
            shadow.refresh_exact(list, address, len, ask);
        } else {
            self.last = entry;
        }
    }
}

impl MemoSlots {
    fn clear(&mut self) {
        if self.filled > 0 {
            for &idx in &self.used_idx {
                self.slots[idx as usize] = None;
            }
            self.used_idx.clear();
            self.filled = 0;
        }
        self.last = (0, 0, u16::MAX);
    }

    /// Looks up `(address, len)` returning `(&Arc<Shadow>, buffer_base_gpu)` without cloning `Arc`
    /// or calling `GetGPUVirtualAddress()` on hits.
    #[track_caller]
    fn find_ref(
        &mut self,
        address: u64,
        len: u64,
        asker: Asker,
    ) -> Option<(&std::sync::Arc<crate::shadow::Shadow>, u64)> {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        #[cfg(not(feature = "diagnostics"))]
        let _ = asker;
        if let Some(fed) = crate::heapfeed::copy_holding(address, len) {
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::RESOLVED_FED, 1);
                let stamp = crate::descriptor::stage::seq();
                let fresh = crate::shadow::find(address, len);
                resolved_check::compare(
                    asker.words(),
                    "the fed heap",
                    address,
                    len,
                    stamp,
                    None,
                    Some((fed, address, len)),
                    fresh.as_ref().map(|f| (f, address, len)),
                );
            }
            static FED_GPU: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            static FED_PTR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let ptr = std::sync::Arc::as_ptr(fed) as usize;
            let gpu = if FED_PTR.load(Ordering::Relaxed) == ptr {
                FED_GPU.load(Ordering::Relaxed)
            } else {
                // SAFETY: a live buffer.
                let g = unsafe { fed.buffer.GetGPUVirtualAddress() };
                FED_GPU.store(g, Ordering::Relaxed);
                FED_PTR.store(ptr, Ordering::Release);
                g
            };
            return Some((fed, gpu));
        }
        let seq = crate::descriptor::stage::seq();
        let frame = crate::frame::current();
        if seq != self.seq || frame != self.frame {
            self.clear();
            self.seq = seq;
            self.frame = frame;
        }
        if self.slots.is_empty() {
            self.slots.resize_with(MEMO_SLOTS, || None);
            self.last = (0, 0, u16::MAX);
        }
        let li = self.last.2 as usize;
        if self.last.0 == address
            && self.last.1 == len
            && let Some(Some((a, l, _, _))) = self.slots.get(li)
            && *a == address
            && *l == len
        {
            let (_, _, shadow, base_gpu) = self.slots[li].as_ref()?;
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::RESOLVED_MEMO, 1);
                let fresh = crate::shadow::find(address, len);
                resolved_check::compare(
                    asker.words(),
                    "the draw state's memo",
                    address,
                    len,
                    self.seq,
                    None,
                    Some((shadow, address, len)),
                    fresh.as_ref().map(|f| (f, address, len)),
                );
            }
            shadow.used_again();
            return Some((shadow, *base_gpu));
        }
        let h = (address ^ address >> 17 ^ len.rotate_left(29)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let i = ((h >> 54) as usize) & (MEMO_SLOTS - 1);
        if let Some((a, l, _, _)) = &self.slots[i]
            && *a == address
            && *l == len
        {
            self.last = (address, len, i as u16);
            let (_, _, shadow, base_gpu) = self.slots[i].as_ref()?;
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::RESOLVED_MEMO, 1);
                let fresh = crate::shadow::find(address, len);
                resolved_check::compare(
                    asker.words(),
                    "the draw state's memo",
                    address,
                    len,
                    self.seq,
                    None,
                    Some((shadow, address, len)),
                    fresh.as_ref().map(|f| (f, address, len)),
                );
            }
            shadow.used_again();
            return Some((shadow, *base_gpu));
        }
        #[cfg(feature = "diagnostics")]
        drawstat::add(
            match asker {
                Asker::RootSrv => drawstat::FIND_ROOT_SRV,
                asker => drawstat::FINDS + asker as usize,
            },
            1,
        );
        let found = crate::shadow::find(address, len)?;
        // SAFETY: a live buffer.
        let base_gpu = unsafe { found.buffer.GetGPUVirtualAddress() };
        if self.slots[i].is_none() {
            self.used_idx.push(i as u16);
            self.filled += 1;
        }
        self.slots[i] = Some((address, len, found, base_gpu));
        self.last = (address, len, i as u16);
        let (_, _, shadow, gpu) = self.slots[i].as_ref()?;
        Some((shadow, *gpu))
    }
}

impl Memo {
    fn clear(&mut self) {
        self.slots.clear();
        self.lent = None;
    }

    fn clear_refreshed(&mut self) {
        self.refresher.clear();
    }

    #[track_caller]
    fn refresh(
        &mut self,
        list: &HostList,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: u64,
        len: u64,
        ask: Ask,
    ) {
        self.refresher.refresh(list, shadow, address, len, ask);
    }

    #[track_caller]
    fn find(
        &mut self,
        address: u64,
        len: u64,
        asker: Asker,
    ) -> Option<std::sync::Arc<crate::shadow::Shadow>> {
        self.slots
            .find_ref(address, len, asker)
            .map(|(s, _)| s.clone())
    }

    /// [`Memo::find`] for one who gives the answer back (`lent`) when done:
    /// the title's indirect draws read their arguments from the same few
    /// buffers on every recording thread, whose count of holders then stays
    /// as it is from one draw to the next.
    #[track_caller]
    fn lend(
        &mut self,
        address: u64,
        len: u64,
        asker: Asker,
    ) -> Option<std::sync::Arc<crate::shadow::Shadow>> {
        let (found, _) = self.slots.find_ref(address, len, asker)?;
        match self.lent.take() {
            Some(s) if std::sync::Arc::ptr_eq(&s, found) => Some(s),
            _ => Some(found.clone()),
        }
    }
}

/// Diagnostics builds: every kept answer
/// used is compared with the one found now; differences counted, the first
/// few said.
#[cfg(feature = "diagnostics")]
mod resolved_check {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use crate::descriptor::host::drawstat;
    use crate::shadow::Shadow;

    /// A kept answer (`kept`: copy, address, bytes) against the one found
    /// now (`fresh`), for `asker`, kept by `cache` with the count of
    /// changes at `stamp`: a memo's (`range` none: any change since empties
    /// it), or a staged view's, the count up to which no change told met
    /// its `range`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn compare(
        asker: &str,
        cache: &str,
        address: u64,
        len: u64,
        stamp: u64,
        range: Option<(u64, u64)>,
        kept: Option<(&Arc<Shadow>, u64, u64)>,
        fresh: Option<(&Arc<Shadow>, u64, u64)>,
    ) {
        drawstat::add(drawstat::CHECK_COMPARED, 1);
        let same = match (kept, fresh) {
            (Some(k), Some(f)) => Arc::ptr_eq(k.0, f.0) && k.1 == f.1 && k.2 == f.2,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        // A change told since the stamp that could account for it: the
        // kept answer may be one a change on another thread replaced
        // meanwhile. None: a change of the answer was not told (the
        // premise of the kept answers).
        let now = crate::descriptor::stage::seq();
        let told = match range {
            Some(range) => crate::descriptor::stage::met_since(stamp, range),
            None => now != stamp,
        };
        drawstat::add(
            if told {
                drawstat::CHECK_DIFFERENT_TOLD
            } else {
                drawstat::CHECK_DIFFERENT
            },
            1,
        );
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Relaxed) < 16 {
            let copy = |c: Option<(&Arc<Shadow>, u64, u64)>| match c {
                Some((s, a, l)) => {
                    let (start, bytes) = s.span();
                    format!(
                        "copy {} of {start:#x}+{bytes:#x} ({}), read {a:#x}+{l:#x}",
                        s.id(),
                        s.placement()
                    )
                }
                None => "none".into(),
            };
            tracing::warn!(
                address = format_args!("{address:#x}"),
                len,
                stamp,
                now,
                told,
                "bind path check: {cache} kept for {asker} another host copy than a find gives now: kept {}, found {} \
                 (the first 16 are said)",
                copy(kept),
                copy(fresh),
            );
        }
    }
}

/// The temporaries of a bind, kept with the list's state so that a bind
/// allocates none (a run's profile: heap allocation 6% of the recording
/// threads' samples). Each is emptied where it is filled; what one holds
/// between binds is never read.
#[derive(Default)]
struct Scratch {
    /// A stage's user-data dwords ([`State::bind`]).
    values: Vec<u32>,
    /// The tables' user-data dwords of a stage that reads its tables
    /// through lists, by root parameter ([`State::table_lists`]).
    made: Vec<(u8, u32)>,
    /// [`State::memory_ready`]: the root views' addresses and the root
    /// constants.
    addresses: Vec<u64>,
    constants: Vec<u32>,
    /// [`State::set_targets`]: the host's render target views.
    rtvs: Vec<D3D12_CPU_DESCRIPTOR_HANDLE>,
    /// [`State::table_lists`]: the words of the stage's own lists, where
    /// the stage reads each table's list, and the entries one table
    /// selects.
    words: Vec<u32>,
    starts: Vec<Placed>,
    selected: Vec<u32>,
    viewed: Vec<(u32, ResourceType)>,
    twin_kinds: Vec<Option<ResourceType>>,
    twins: Vec<(u32, View, View)>,
}

#[derive(Default)]
struct LocalScratch {
    list_id: u64,
    group: Option<(u64, usize, Vec<u32>, (usize, u64))>,
    buffer: Option<ID3D12Resource>,
    raw: usize,
    base_offset: u64,
    data: usize,
    cap: u64,
    used: u64,
}

impl LocalScratch {
    fn existing_group(&self, list: u64, heap: usize, words: &[u32]) -> Option<(usize, u64)> {
        let (id, key, last, place) = self.group.as_ref()?;
        (*id == list && *key == heap && last == words).then_some(*place)
    }

    fn clear(&mut self) {
        self.group = None;
        self.list_id = 0;
        self.buffer = None;
        self.raw = 0;
        self.base_offset = 0;
        self.data = 0;
        self.cap = 0;
        self.used = 0;
    }

    fn alloc_256(&mut self, list: &HostList, bytes: u64) -> Option<(ID3D12Resource, u64, *mut u8)> {
        let align_used = self.used.next_multiple_of(256);
        if self.list_id != list.id() || align_used + bytes > self.cap {
            let (buffer, base_offset, _, data) = list.scratch_view(16384)?;
            self.list_id = list.id();
            self.raw = buffer.as_raw() as usize;
            let buf_owned = buffer.to_owned();
            self.buffer = Some(buf_owned.clone());
            self.base_offset = base_offset;
            self.data = data as usize;
            self.cap = 16384;
            self.used = bytes;
            return Some((buf_owned, base_offset, data));
        }
        let buf = self.buffer.as_ref()?.clone();
        let offset = self.base_offset + align_used;
        let ptr = (self.data + align_used as usize) as *mut u8;
        self.used = align_used + bytes;
        Some((buf, offset, ptr))
    }
}

/// Stage cache removed: 0.8% hit rate with too many match fields
/// (plan_ptr, compute, list_id, part, heap, live, moved, refresh, textures, opened,
/// num_tables, tables[], num_indexed, indexed[], view_ptr, num_made, made[]).
/// Removal saves ~120ms/frame in State::table_lists cache misses.

impl Scratch {
    fn clear(&mut self) {
        use crate::host::Reuse;
        let Scratch {
            values,
            made,
            addresses,
            constants,
            rtvs,
            words,
            starts,
            selected,
            viewed,
            twin_kinds,
            twins,
        } = self;
        values.reuse();
        made.reuse();
        addresses.reuse();
        constants.reuse();
        rtvs.reuse();
        words.reuse();
        starts.reuse();
        selected.reuse();
        viewed.reuse();
        twin_kinds.reuse();
        twins.reuse();
    }
}

/// Memory the list handed out for the CPU to write and the GPU to read at
/// the same address, the list's until its reset: ours, from our heap, not
/// title memory. A root view bound inside it shows the block's bytes as
/// they are when the list is submitted, in the host list's upload memory;
/// no copy of title memory is made for it.
struct UploadBlock {
    start: u64,
    len: u64,
    /// The block's bytes in the host list's upload memory: the buffer, the
    /// offset there and the host GPU address. Made at the first bind, and
    /// again after a cut (the part before keeps its own memory).
    copy: Option<(ID3D12Resource, u64, u64)>,
}

/// Root views bound inside a list's upload block, and their bytes, since
/// the last report.
#[cfg(feature = "diagnostics")]
static UPLOAD_VIEWS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

impl Drop for State {
    fn drop(&mut self) {
        for &(heap, first, n) in &self.dynamic {
            crate::descriptor::release_dynamic(heap, first, n);
        }
    }
}

impl State {
    /// The list's submission has run (submissions are waited for): the
    /// dynamic slots its lists and root views took, and what those slots
    /// show, are given back, not kept until the title resets the list.
    /// shortcut: a list the title runs a second time without a reset then
    /// reads slots others may have taken (logged once).
    pub(crate) fn tables_done(&mut self) {
        if self.ret_b_bytes != 0 {
            return;
        }
        self.memo.clear();
        self.input_vertex = None;
        self.input_index = None;
        self.input_copies.clear();
        // The staged slots its lists named may be given back.
        self.live.end();
        if self.tables_gone && self.dynamic.is_empty() {
            return;
        }
        if self.tables_gone {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::warn!("descriptor tables: a list ran again after they were given back")
            });
        }
        for (heap, first, n) in self.dynamic.drain(..) {
            crate::descriptor::release_dynamic(heap, first, n);
        }
        self.held.clear();
        self.root_uav_slots.clear();
        // The lists name the slots given back: built again at their next
        // bind (the tables stay described).
        self.table_slots
            .iter_mut()
            .flatten()
            .for_each(|s| s.built.made = false);
        for &i in &self.persistent_active {
            self.persistent[i as usize].made = false;
        }
        self.singles.1.clear();
        self.list_views.clear();
        self.last_list_view = (0, 0, 0);
        self.list_bytes_views.clear();
        self.local_scratch.clear();
        self.tables_gone = true;
    }
}

/// A view table's list of host view slots ([`State::table_lists`]): a word
/// per slot of the table, the slot its entry's record names
/// ([`State::list_entry`]) for an entry its layout names and the null slot
/// for one it does not (the title does not write such a slot: it holds the
/// page's earlier bytes). Built once at the first draw or dispatch
/// that reads the table, from its description (`crate::tablefill`): a
/// transient table is not written after its fill, so a later bind finds
/// the list where it lies and reads nothing of the table.
///
/// The list stands in the part of the title's list it was built in
/// ([`State::replay`]), in the host list it was built for (its words lie in
/// that list's scratch memory and name the slots it holds), while the state
/// is live as it was then ([`State::live`]: the staged slots it names stay
/// what they show), for the view heap it names slots
/// of, and for a persistent table while nothing wrote into the table
/// (`crate::tablefill::writes`); otherwise it is built again.
///
/// The list's words are the table's: every stage that reads the table reads
/// them (or its own copy of them with some entries replaced,
/// [`State::stage_lists`]). Making an entry's memory readable is the
/// reading stage's work, done for the entries that stage names or selects
/// and no others (a table holds views its stages do not all read, and a
/// view with no steady answer is made readable at every use); an entry
/// named by its bytes' place has the list's read of the fed heap noted at
/// the build, whoever reads it ([`bytes_word`]). So each entry keeps whether that work is
/// owed ([`OWED`]): not done yet, or done with no steady answer (`readable`:
/// unordered access through a copy whose writes do not stay, a view the
/// title placed, a depth texture, unordered access to a texture), and how
/// long the work done stands ([`Lasts`], at [`LASTS_SHIFT`]). A bind does
/// it for the owed entries its stage reads, through the entry's view with
/// nothing taken ([`State::read_entry`]), and reads nothing else; with no
/// entry owed (`owed`), it reads no entry at all. Which those are it finds
/// without a look at the table's other entries: the owed entries are bits
/// by slot (`owing`), and so are the entries a stage names
/// (`TablePlan::named_bits`).
///
/// What undoes that work is an event of the host list, told by the counts
/// the state keeps: the list's bits of buffer views or of texture views
/// emptied ([`Seen`]), after which the work of the entries that lasts
/// until then ([`Lasts::Counts`]) is owed again; a write lock on a buffer
/// object opened, after which the work of the entries of buffer objects'
/// copies is ([`Lasts::Opening`]); and a staged view's slot that may have
/// moved (`stage::moved`), after which the entries are taken again by the
/// function that built them. An entry whose copy's card buffer is the
/// layer's ([`Lasts::List`]) owes nothing more while the list stands: the
/// host list holds the copy, which is all it needs of it.
///
/// A transient table is filled anew for nearly every draw, and most of a
/// fill's records are those of the fill before at the same root slot (the
/// title's flush fills a table whole when one of its slots was bound). So
/// where the list of the fill before would stand but for the new fill, the
/// new list is built from it ([`State::stand`]): an entry whose record's
/// 32 bytes are the ones its word was found from keeps its word, its owed
/// work and how long that lasts, exactly as in a list that stands. The
/// others are found as a build finds them; so is a constant view whose
/// place holds bytes taken when it was made (a copy on the card, scratch
/// memory): only constants the card reads in place are carried, since a
/// fill is at another point of the list than the fill before. A single
/// slot of the list's own is taken again for the same record, as at a walk
/// again. A list no word of which changed keeps its place too.
/// List resets a persistent table's copy may go unbuilt before it is freed.
const IDLE_RESETS: u8 = 16;

#[derive(Default)]
struct Built {
    /// It holds a list.
    made: bool,
    /// Whether this slot's index is present in `State::persistent_active`.
    tracked: bool,
    /// List resets since it was last built ([`IDLE_RESETS`]).
    idle: u8,
    /// Where it stands: the part of the title's list, the host list
    /// ([`HostList::id`]), the state's serial in the order of lists
    /// ([`State::live`]), the view heap (`heap_key`), the persistent
    /// table's writes (else 0).
    part: u64,
    list: u64,
    live: u64,
    heap: usize,
    writes: u64,
    /// The counts its entries' words and work stand under.
    counts: Counts,
    /// The table's size in slots.
    count: u32,
    /// The entries its layout names, each its index in the table, its class
    /// (`crate::tablefill::CLASS_SHIFT`), how long its work done stands
    /// ([`Lasts`], at [`LASTS_SHIFT`]), whether its work is owed again at
    /// its next use ([`OWED`]) and what its word is ([`Own`], at
    /// [`OWN_SHIFT`]).
    entries: Vec<u32>,
    /// How many of `entries` are [`OWED`], and which, a bit by the entry's
    /// slot of the table.
    owed: u32,
    owing: Vec<u64>,
    /// By slot of the table, its entry's place in `entries` plus one (0: the
    /// layout names none there).
    at: Vec<u16>,
    /// The list: a word per slot, at least one.
    words: Vec<u32>,
    /// The slots whose word names bytes of the fed heap by their place
    /// ([`bytes_word`]): a stage whose program takes one as a slot alone
    /// reads a view of them at it, in a list of its own
    /// ([`State::stage_lists`]). Bitset for O(1) `contains` check.
    bytes_bits: Vec<u64>,
    /// Where its words lie: the scratch chunk (its buffer, as a number) and
    /// the byte offset there.
    chunk: usize,
    offset: u64,
    /// A transient table's, for a build from the list of the fill before
    /// at this root slot ([`State::stand`]): whether a list stood here when
    /// the fill now bound was bound ([`State::set_table`]), the layout the
    /// list was built from, and by entry the 32 bytes of the record its
    /// word was found from (none past the heap's end).
    prior: bool,
    layout: u64,
    records: Vec<Option<[u64; 4]>>,
    /// The entries and the bytes' slots of the list before, while a build
    /// reads them (kept for their room).
    before: Vec<u32>,
    before_bytes_bits: Vec<u64>,
    /// During the bind that built the list from the list before: the
    /// entries the build found anew, a bit by the entry's slot of the table
    /// (their work was done by the build; the carried ones' is owed work).
    found: Vec<u64>,
}

#[allow(dead_code)]
impl Built {
    /// Check if slot `k` is in the bytes bitset.
    #[inline]
    fn has_bytes(&self, k: u32) -> bool {
        let idx = k as usize / 64;
        self.bytes_bits
            .get(idx)
            .is_some_and(|w| w & (1u64 << (k % 64)) != 0)
    }

    /// Set slot `k` in the bytes bitset.
    #[inline]
    fn set_bytes(&mut self, k: u32) {
        let idx = k as usize / 64;
        if idx >= self.bytes_bits.len() {
            self.bytes_bits.resize(idx + 1, 0);
        }
        self.bytes_bits[idx] |= 1u64 << (k % 64);
    }

    /// Clear the bytes bitset.
    #[inline]
    fn clear_bytes(&mut self) {
        self.bytes_bits.clear();
    }

    /// Resize bytes bitset for `len` slots.
    #[inline]
    fn resize_bytes(&mut self, len: usize) {
        self.bytes_bits.resize(len.div_ceil(64), 0);
    }

    /// Check if slot `k` was in the before_bytes bitset.
    #[inline]
    fn before_has_bytes(&self, k: u32) -> bool {
        let idx = k as usize / 64;
        self.before_bytes_bits
            .get(idx)
            .is_some_and(|w| w & (1u64 << (k % 64)) != 0)
    }

    /// Set slot `k` in the before_bytes bitset.
    #[inline]
    fn before_set_bytes(&mut self, k: u32) {
        let idx = k as usize / 64;
        if idx >= self.before_bytes_bits.len() {
            self.before_bytes_bits.resize(idx + 1, 0);
        }
        self.before_bytes_bits[idx] |= 1u64 << (k % 64);
    }

    /// Clear the before_bytes bitset.
    #[inline]
    fn before_clear_bytes(&mut self) {
        self.before_bytes_bits.clear();
    }

    /// Resize before_bytes bitset for `len` slots.
    #[inline]
    fn before_resize_bytes(&mut self, len: usize) {
        self.before_bytes_bits.resize(len.div_ceil(64), 0);
    }
}

/// The counts a list's entries were walked under ([`Built`]):
/// `stage::moved`, and [`Seen`]'s of the bits of buffer views, of texture
/// views and of buffer objects' views emptied.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Counts {
    moved: u64,
    buffers: u64,
    textures: u64,
    objects: u64,
}

/// The entries of a table a stage reads: those it names (`TablePlan::named`,
/// by entry, and as bits) and those a bind selects beside them (by a root
/// constant, or moved halves through), in order.
#[derive(Clone, Copy)]
struct Reads<'a> {
    named: &'a [Option<ResourceType>],
    bits: &'a [u64],
    picks: &'a [u32],
}

impl Reads<'_> {
    fn names(&self, k: u32) -> bool {
        self.named.get(k as usize).is_some_and(Option::is_some)
    }

    fn has(&self, k: u32) -> bool {
        self.names(k) || self.picks.binary_search(&k).is_ok()
    }
}

/// The view table a root parameter has, as the title last bound it there:
/// its address, what describes it, and its list if it is a transient table
/// (a persistent table's is the state's, [`State::persistent`]).
#[derive(Default)]
struct SlotTable {
    table: u64,
    described: Described,
    built: Box<Built>,
    serial: u64,
}

impl SlotTable {
    fn forget(&mut self) {
        self.table = 0;
        self.described = Described::None;
        self.built.made = false;
        self.serial = self.serial.wrapping_add(1);
    }
}

/// What an entry's word in a list is, for a walk again of the list
/// ([`State::list_entry`]): a staged view's slot or the null slot, found
/// again at every walk; or the list's own, which stands: a single slot
/// with a view of the entry's record made in it, a single slot with the
/// null view made for a view staging refused, the place of a constant
/// view's constants or of a view's bytes ([`bytes_word`]).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Own {
    None = 0,
    View = 1,
    Refused = 2,
    Place = 3,
}

const OWN_SHIFT: u32 = 30;
/// In an entry of [`Built::entries`]: making its memory readable is owed at
/// its next read by a stage ([`Built`]).
const OWED: u32 = 1 << 29;
/// In an entry of [`Built::entries`]: where its [`Lasts`] is (two bits).
const LASTS_SHIFT: u32 = 27;

/// How long the work of making an entry's memory readable stands in its
/// list ([`Built`], [`Seen`]): until the list's bits of the view's kind are
/// emptied (a mirrored copy, a texture); until a write
/// lock on a buffer object opens (a buffer object's copy, whose read under
/// an open lock the list must note, `crate::bufobj::opened`); while the
/// list stands (a copy whose card buffer is the layer's, held by the list;
/// a constant view's place; the null slot).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Lasts {
    Counts = 0,
    Opening = 1,
    List = 2,
}

impl Lasts {
    fn of(entry: u32) -> Lasts {
        match entry >> LASTS_SHIFT & 3 {
            1 => Lasts::Opening,
            2 => Lasts::List,
            _ => Lasts::Counts,
        }
    }
}

impl Own {
    fn of(entry: u32) -> Own {
        match entry >> OWN_SHIFT {
            1 => Own::View,
            2 => Own::Refused,
            3 => Own::Place,
            _ => Own::None,
        }
    }
}

/// An entry of a list ([`State::list_entry`]): its word, whether its
/// memory's work is owed again at its next use, how long the work done
/// stands, and what the word is.
struct Entry {
    word: u32,
    owed: bool,
    lasts: Lasts,
    own: Own,
}

/// Where a table's list is, for [`State::built_mut`]: in the root slot,
/// or the state's for a persistent table.
#[derive(Clone, Copy)]
enum At {
    Slot(u8),
    Persistent(u32),
}

/// Where a stage's bind reads a table's list ([`State::table_lists`]): the
/// root parameter, the list's words (the table's, or the stage's own: the
/// table's with unsigned twins in place, or longer than the table), and
/// where they lie.
struct Placed {
    slot: u8,
    source: Source,
    len: usize,
    chunk: usize,
    offset: u64,
}

#[derive(Clone, Copy)]
enum Source {
    Table(At),
    /// From this word of `Scratch::words` on.
    Own(usize),
}

/// The staged slots (`crate::descriptor::stage::numbered`) a draw state's
/// tables named in its host list, a bit each: named (the state's lists
/// named the slot since it was made live, [`State::live`]), and made
/// readable with nothing left to do at a later use in the list
/// ([`Steady`]). A slot named is the same view, of the same copy, while the
/// state stays live, so the bits are emptied when it is made live again (a
/// new serial); the made-readable bits also at another host list (a
/// reset, a cut). Within the list: the bits of a copy whose card buffer is
/// the layer's (`owned_read`, `owned_write`) stand, as the list holds the
/// copy; those of a buffer object's copy (`object_read`) are emptied when
/// a write lock on an object has opened since (`crate::bufobj::opened`,
/// looked at before a bind's first entry); those of the other buffer
/// views when the list's refreshes are emptied (a title copy,
/// `HostList::refresh_key`); the textures' when a texture of the list goes
/// from another use to one that writes it (`HostList::texture_writes`).
#[derive(Default)]
struct Seen {
    /// The state's serial in the order of lists the bits stand under.
    live: u64,
    list: u64,
    refresh: u64,
    textures: u64,
    /// `crate::bufobj::opened` as last looked at.
    opened: u64,
    named: Bits,
    /// Buffer views ready for a read, for unordered access; texture views
    /// ready for a read.
    read: Bits,
    write: Bits,
    texture: Bits,
    /// Buffer views of a copy whose card buffer is the layer's, held by the
    /// list: ready for a read, for any use (the fed heap's, whose shader
    /// writes stay in it).
    owned_read: Bits,
    owned_write: Bits,
    /// Buffer views of a buffer object's copy ready for a read.
    object_read: Bits,
    /// How often the buffer views' bits (`read`, `write`), the texture
    /// views' (`texture`) and the buffer objects' (`object_read`) were
    /// emptied, each with `named` too: while one stands, every bit of its
    /// kind set since stays set ([`Counts`]).
    buffers_emptied: u64,
    textures_emptied: u64,
    objects_emptied: u64,
}

/// What a later use of a view made readable needs in the same list
/// (`readable`'s answer): nothing until the list's refreshes are emptied, for
/// a read ([`Steady::Read`]) or any use ([`Steady::Any`]: a view of
/// nothing); nothing while the
/// list stands, for a read or (`writes`: the fed heap's) any use
/// ([`Steady::Held`]: a copy whose card buffer is the layer's, which the
/// list holds); nothing until a write lock on a buffer object opens, for a
/// read ([`Steady::Object`]); nothing until a texture of the list is
/// written, for a read ([`Steady::Texture`]).
#[derive(Clone, Copy)]
enum Steady {
    Read,
    Any,
    Held { writes: bool },
    Object,
    Texture,
}

impl Steady {
    fn lasts(self) -> Lasts {
        match self {
            Steady::Read | Steady::Any | Steady::Texture => Lasts::Counts,
            Steady::Held { .. } => Lasts::List,
            Steady::Object => Lasts::Opening,
        }
    }
}

impl Seen {
    fn clear(&mut self) {
        (self.live, self.list, self.refresh, self.textures) = (0, 0, 0, 0);
        self.named.clear();
        self.empty_list_bits();
    }

    /// Every made-readable bit, at another host list or serial.
    fn empty_list_bits(&mut self) {
        self.read.clear();
        self.write.clear();
        self.texture.clear();
        self.owned_read.clear();
        self.owned_write.clear();
        self.object_read.clear();
        self.buffers_emptied += 1;
        self.textures_emptied += 1;
        self.objects_emptied += 1;
    }

    /// Before a bind of `list`'s tables, the state live with serial `live`.
    fn begin(&mut self, list: &HostList, live: u64) {
        if self.live != live {
            self.clear();
            self.live = live;
        }
        let id = list.id();
        if self.list != id {
            self.list = id;
            self.empty_list_bits();
            self.refresh = list.refresh_key().1;
            self.textures = list.texture_writes();
        }
    }

    /// Whether slot `n`'s view was made readable for a use of `kind` in
    /// `list`, with nothing left to do now, and how long that stands;
    /// `texture`: it views a texture.
    fn ready(
        &mut self,
        list: &HostList,
        n: usize,
        kind: ResourceType,
        texture: bool,
    ) -> Option<Lasts> {
        if texture {
            (kind == ResourceType::Srv && {
                self.textures_now(list);
                self.texture.test(n)
            })
            .then_some(Lasts::Counts)
        } else if kind == ResourceType::Uav {
            if self.owned_write.test(n) {
                return Some(Lasts::List);
            }
            self.refreshes_now(list);
            self.write.test(n).then_some(Lasts::Counts)
        } else {
            if self.owned_read.test(n) {
                return Some(Lasts::List);
            }
            if self.object_read.test(n) {
                return Some(Lasts::Opening);
            }
            self.refreshes_now(list);
            self.read.test(n).then_some(Lasts::Counts)
        }
    }

    /// Slot `n`'s view was made readable in `list`, `steady` so.
    fn made_ready(&mut self, list: &HostList, n: usize, steady: Steady) {
        match steady {
            Steady::Held { writes } => {
                self.owned_read.set(n);
                if writes {
                    self.owned_write.set(n);
                }
            }
            Steady::Object => self.object_read.set(n),
            Steady::Read | Steady::Any => {
                self.refreshes_now(list);
                self.read.set(n);
                if matches!(steady, Steady::Any) {
                    // (A view of nothing is a texture view to `quick` too.)
                    self.textures_now(list);
                    self.write.set(n);
                    self.texture.set(n);
                }
            }
            Steady::Texture => {
                self.textures_now(list);
                self.texture.set(n);
            }
        }
    }

    fn refreshes_now(&mut self, list: &HostList) {
        let epoch = list.refresh_key().1;
        if epoch != self.refresh {
            self.refresh = epoch;
            self.read.clear();
            self.write.clear();
            self.buffers_emptied += 1;
        }
    }

    fn textures_now(&mut self, list: &HostList) {
        let writes = list.texture_writes();
        if writes != self.textures {
            self.textures = writes;
            self.texture.clear();
            self.textures_emptied += 1;
        }
    }

    /// Before a bind's first entry (and only then: an ask of a buffer
    /// object's copy at that bind saw every lock this count includes).
    fn objects_now(&mut self) {
        let opened = crate::bufobj::opened();
        if opened != self.opened {
            self.opened = opened;
            self.object_read.clear();
            self.objects_emptied += 1;
        }
    }
}

/// A staged entry of a list, for the report's counts (diagnostics builds):
/// its slot answered by the kept views' table, by the slot its record
/// carried, by the fallback (the binding thread's views of per-frame
/// memory, the views of placed memory kept by address), made now; the
/// list's first sight of the slot, a later one.
#[derive(Clone, Copy)]
enum Sight {
    Table,
    Carried,
    Fallback,
    Made,
    First,
    Repeat,
}

#[cfg_attr(not(feature = "diagnostics"), allow(unused_variables))]
fn count_view(sight: Sight) {
    #[cfg(feature = "diagnostics")]
    crate::descriptor::host::drawstat::add(
        crate::descriptor::host::drawstat::SIGHTS + sight as usize,
        1,
    );
}

/// Bits by number, grown as set; emptied by the words set since.
#[derive(Default)]
struct Bits {
    words: Vec<u64>,
    set: Vec<u32>,
}

impl Bits {
    fn test(&self, n: usize) -> bool {
        self.words
            .get(n / 64)
            .is_some_and(|w| w & 1 << (n % 64) != 0)
    }

    fn set(&mut self, n: usize) {
        let at = n / 64;
        if at >= self.words.len() {
            self.words.resize(at + 1, 0);
        }
        if self.words[at] == 0 {
            self.set.push(at as u32);
        }
        self.words[at] |= 1 << (n % 64);
    }

    fn clear(&mut self) {
        for at in self.set.drain(..) {
            self.words[at as usize] = 0;
        }
    }
}

/// Single dynamic slots a list takes at a time (`State::single`).
const SINGLES_AT_ONCE: u32 = 16;

/// The most entries a table's list has: a selected entry past it (an index
/// from a root constant) is not written.
const LIST_MOST: u32 = 1 << 14;

/// How many of the entries of `table`, a handle that lies in `heap`
/// ([`crate::descriptor::Heap::index`]), lie in the heap: the first so
/// many. Entry k, at `table` + 32Â·k, is at or past the heap's start as
/// `table` is, so it lies in the heap exactly when it is below the heap's
/// end ([`crate::descriptor::Heap::end`]): when k < ceil((end âˆ’ table) / 32).
/// Found once for a table, so that no entry's test divides; past these, an
/// entry has no record (`State::list_entry` names the null slot).
fn entries_in(heap: &crate::descriptor::Heap, table: u64) -> u32 {
    u32::try_from(heap.end().saturating_sub(table).div_ceil(32)).unwrap_or(u32::MAX)
}

/// A table's constant view of `size` bytes at `address` inside a piece
/// (`crate::pieces`), not on 256 bytes of its buffer: where no program was
/// declared to write the piece, its bytes are its system copy's, read into
/// the list's scratch memory now, and the view reads them there. A piece's
/// system copy is final while the piece lives (a placed buffer's from its
/// place to its release; a vertex copy is not filled again after a bind).
/// None where a program was declared to write it (the card's bytes are not
/// the system copy's) or with no scratch memory: the copy on the card is
/// kept.
fn piece_constants(list: &HostList, address: u64, size: u32) -> Option<Constants> {
    let Some(from) = crate::pieces::readable_unwritten(
        address,
        u64::from(size),
        crate::pieces::Reader::Constants,
    ) else {
        crate::host::CARD_CONSTANTS[10].fetch_add(1, Ordering::Relaxed);
        return None;
    };
    let Some((buffer, offset, _, to)) = list.scratch_view(u64::from(size)) else {
        crate::host::CARD_CONSTANTS[11].fetch_add(1, Ordering::Relaxed);
        return None;
    };
    // SAFETY: `size` bytes of the list's scratch memory, which it holds
    // until its reset.
    let into = unsafe { std::slice::from_raw_parts_mut(to, size as usize) };
    if !crate::host::read_title(from as *const u8, into) {
        return None;
    }
    Some(Constants::At(buffer.to_owned(), offset))
}

/// Where a draw reads the constants of a table's constant view
/// ([`table_constants`]).
enum Constants {
    /// In the heap view (`HostHeap::heap_view`), at this offset in units of
    /// 16 bytes: the card reads the fed heap's bytes where they are.
    InHeap(u32),
    /// At this byte of a buffer of the host's, on 256 bytes with room for
    /// the view: a raw view is made of them at a slot of the list's own.
    At(ID3D12Resource, u64),
}

/// Where a table's constant view of `size` bytes at `address` reads its
/// constants for a draw of `list`: in the heap view of `host`, the title's
/// graphics heap fed in the card's memory; the copy on the card where
/// flights write them; the host copy of memory the GPU owns (inside a
/// piece, off 256 bytes: the list's scratch memory, filled now from the
/// piece's system copy); else the list's scratch memory, filled
/// when it is submitted (none without scratch memory).
fn table_constants(
    list: &HostList,
    host: &crate::descriptor::host::HostHeap,
    memo: &mut Memo,
    local_scratch: &mut LocalScratch,
    address: u64,
    size: u32,
) -> Option<Constants> {
    #[cfg(feature = "diagnostics")]
    use crate::descriptor::host::drawstat;
    // Fed in the card's memory (`crate::heapfeed`): read where it is, at its
    // offset in the heap view. Its bytes are complete before the list is
    // closed (announced before, and the list's submission goes behind their
    // copies). The ask for its refresh moves no bytes: the submission reads
    // it as the list's read of that memory.
    if crate::heapfeed::holds(address, u64::from(size)) {
        let (slots, refresher) = (&mut memo.slots, &mut memo.refresher);
        if let Some((shadow, _)) = slots.find_ref(address, u64::from(size), Asker::Constants)
            && shadow.fed()
        {
            if let Some(units) = host.heap_view(address, size) {
                refresher.refresh(
                    list,
                    shadow,
                    address,
                    u64::from(size),
                    Ask::sized(Who::TableCbv, u64::from(size)),
                );
                crate::host::CONSTANTS_IN_PLACE.fetch_add(1, Ordering::Relaxed);
                #[cfg(feature = "diagnostics")]
                drawstat::add(
                    drawstat::CONSTANTS_OFF_256,
                    u64::from(!address.is_multiple_of(256)),
                );
                return Some(Constants::InHeap(units));
            }
            // No heap view: on 256 bytes with the view's room, bound in the card
            // buffer where it is, as a root view is; else filled from title
            // memory below.
            if shadow.room(address) >= u64::from(size).next_multiple_of(256)
                && let Some(offset) = shadow
                    .offset_in(address)
                    .filter(|at| at.is_multiple_of(256))
            {
                refresher.refresh(
                    list,
                    shadow,
                    address,
                    u64::from(size),
                    Ask::sized(Who::TableCbv, u64::from(size)),
                );
                return Some(Constants::At(shadow.buffer.clone(), offset));
            }
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::CONSTANTS_NOT_VIEWED, 1);
        }
    }
    // Memory whose bytes are in a buffer on the card (what flights' shaders
    // write, or memory the GPU owns): read there. On 256 bytes with the
    // view's room they are read where they are, as the console reads them
    // and as a root view is (`root_view`): the title's barriers order the
    // read behind the write. Elsewhere the bytes are copied on the card
    // into the list's constants buffer, a copy between two transitions
    // behind a wait for every earlier store; or, inside a piece no program
    // writes, read on the CPU from its system copy.
    let on_card = |refresher: &mut MemoRefresher,
                   shadow: &std::sync::Arc<crate::shadow::Shadow>,
                   which: usize| {
        refresher.refresh(
            list,
            shadow,
            address,
            u64::from(size),
            Ask::sized(Who::TableCbv, u64::from(size)),
        );
        let gpu = shadow.gpu(address);
        let reason = if !gpu.is_multiple_of(256) {
            if address.is_multiple_of(256) {
                crate::host::CARD_CONSTANTS[7].fetch_add(1, Ordering::Relaxed);
            }
            // Inside a piece: its system copy's bytes, read on the CPU with
            // no copy on the card where no program writes the piece
            // ([`piece_constants`]).
            if shadow.pieces_buffer() {
                crate::host::CARD_CONSTANTS[8].fetch_add(1, Ordering::Relaxed);
                if let Some(at) = piece_constants(list, address, size) {
                    crate::host::CARD_CONSTANTS[9].fetch_add(1, Ordering::Relaxed);
                    return Some(at);
                }
            }
            crate::host::CARD_CONSTANTS[which + 1].fetch_add(1, Ordering::Relaxed);
            "not on 256 bytes of the host buffer"
        } else if shadow.room(address) < u64::from(size).next_multiple_of(256) {
            crate::host::CARD_CONSTANTS[which + 2].fetch_add(1, Ordering::Relaxed);
            "no room for the view in the host buffer"
        } else if let Some(offset) = shadow
            .offset_in(address)
            .filter(|at| at.is_multiple_of(256))
        {
            crate::host::CARD_CONSTANTS[which].fetch_add(1, Ordering::Relaxed);
            return Some(Constants::At(shadow.buffer.clone(), offset));
        } else {
            "not on 256 bytes of the host buffer's own bytes"
        };
        // The first copies in each 64 KiB of title memory, named: what the
        // title keeps there says what would let the view be bound.
        static NAMED: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
        let (start, len) = shadow.span();
        let mut named = NAMED.lock().unwrap_or_else(|e| e.into_inner());
        if named.len() < 32 && !named.contains(&(address >> 16)) {
            named.push(address >> 16);
            tracing::debug!(
                "constant view: copied on the card ({reason}): title {address:#x}, {size} bytes, {:#x} bytes into \
                 the copy of {start:#x}+{len:#x}",
                address - start,
            );
        }
        drop(named);
        list.card_constants_at(shadow, address, u64::from(size))
            .map(|(buffer, at)| Constants::At(buffer, at))
    };
    if crate::host::late()
        && crate::host::flights_write(address as usize, address as usize + size as usize)
    {
        let (slots, refresher) = (&mut memo.slots, &mut memo.refresher);
        if let Some((shadow, _)) = slots.find_ref(address, u64::from(size), Asker::Constants)
            && !shadow.writes_stay()
            && crate::host::flights_write_only(
                shadow,
                address as usize,
                address as usize + size as usize,
            )
            && let Some(at) = on_card(refresher, shadow, 0)
        {
            return Some(at);
        }
    }
    if crate::regions::owned(address as usize, size as usize)
        || crate::pieces::holds(address, u64::from(size))
    {
        let (slots, refresher) = (&mut memo.slots, &mut memo.refresher);
        if let Some((shadow, _)) = slots.find_ref(address, u64::from(size), Asker::Constants)
            && shadow.owned()
            && let Some(at) = on_card(refresher, shadow, 3)
        {
            return Some(at);
        }
    }
    if crate::regions::touches_owned(address as usize, size as usize) {
        crate::regions::refused(
            crate::regions::Refused::Constants,
            address as usize,
            size as usize,
        );
    }
    let size_u64 = u64::from(size);
    let padded = size_u64.max(1).next_multiple_of(256);
    let (buffer, offset, to) = if padded <= 4096
        && let Some((buf, off, ptr)) = local_scratch.alloc_256(list, padded)
    {
        (buf, off, ptr)
    } else {
        let (buf, off, _, ptr) = list.scratch_view(size_u64)?;
        (buf.to_owned(), off, ptr)
    };
    list.defer_fill(
        to,
        address as *const u8,
        size as usize,
        crate::host::StepFrom::FillTable,
    );
    #[cfg(feature = "diagnostics")]
    drawstat::add(drawstat::CONSTANTS_FILLED, 1);
    Some(Constants::At(buffer, offset))
}

/// Diagnostics: the hash of the program of `pipeline` translated as `t`.
#[cfg(feature = "diagnostics")]
fn program_of(pipeline: usize, t: &crate::pipeline::Translated) -> String {
    crate::pipeline::host_pipeline(pipeline as This)
        .and_then(|p| p.stages.iter().find(|s| std::ptr::eq(s.translated(), t)))
        .map_or_else(|| "?".to_owned(), |s| s.shader.hash.to_string())
}

/// Draws recorded on the host GPU since the last frame line.
static DRAWN: crate::readers::Tally = crate::readers::Tally::new();

/// Draws run on the host so far.
pub(crate) fn drawn() -> u64 {
    DRAWN.get()
}

// One title mesh call can span several scratch-buffer fills. As with the
// native path, count the recorded call once, including ExecuteIndirect
// (one GPU-generated dispatch). A failed first bind records no draw.
fn record_mesh_chunks(
    draws: Option<&crate::readers::Tally>,
    total: u32,
    capacity: u32,
    mut record: impl FnMut(u32, u32) -> bool,
) -> bool {
    if capacity == 0 {
        return false;
    }
    let mut base = 0;
    while base < total {
        let n = (total - base).min(capacity);
        if !record(base, n) {
            return false;
        }
        if base == 0 && let Some(draws) = draws {
            draws.add(1);
        }
        base += n;
    }
    true
}

#[cfg(test)]
impl State {
    pub(crate) fn assert_mesh_edits(&self) {
        assert!(matches!(self.graphics.first(), Some(Root::Constants(c)) if **c == [42]));
        assert!(matches!(self.graphics.get(1), Some(Root::View(1234, 0))));
    }
}

#[derive(Debug, PartialEq, Eq)]
enum MeshFailure {
    Unstarted,
    FirstPartial,
    FirstComplete,
    SecondPartial,
}

impl MeshFailure {
    fn pair_result(&self) -> crate::mesh_emu::pairs::Result {
        use crate::mesh_emu::pairs::Result;
        match self {
            Self::Unstarted => Result::Bind,
            Self::FirstPartial | Self::FirstComplete => Result::RetrySecond,
            Self::SecondPartial => Result::Partial,
        }
    }
}

// The two calls in a pair share PREP only. Each gets its own group IDs,
// command slots, draw order and accounting. Never replay a drawn prefix.
fn record_mesh_calls(
    draws: Option<&crate::readers::Tally>,
    work: u32,
    cap: u32,
    paired: bool,
    mut record: impl FnMut(u32, u32, u32, bool) -> bool,
) -> Result<(), MeshFailure> {
    let mut slot = 0;
    for call in 0..=u32::from(paired) {
        let start = slot;
        if !record_mesh_chunks(draws, work, cap, |base, n| {
            let ran = record(slot, base, n, call == 1 && slot == start);
            slot += u32::from(ran);
            ran
        }) {
            return Err(match (call, slot == start) {
                (0, true) => MeshFailure::Unstarted,
                (0, false) => MeshFailure::FirstPartial,
                (_, true) => MeshFailure::FirstComplete,
                (_, false) => MeshFailure::SecondPartial,
            });
        }
    }
    Ok(())
}

fn record_base(slot: u32, chunks: u32, cap: u32) -> u32 {
    (slot % chunks) * cap
}

#[test]
fn indirect_batches_restart_local_ids_and_count_one_call() {
    use crate::mesh_emu::{RECORDS, batches};
    let draws = crate::readers::Tally::new();
    let mut ids = Vec::new();
    for counted in [false, true] {
        let kind = RECORDS + u32::from(counted);
        let input = [5, 12, 0, 0, 4, 8, kind, 0];
        let mut offsets = Vec::new();
        for (i, batch) in batches(input, 2).enumerate() {
            offsets.push((batch[0], batch[4], batch[6]));
            let tally = (i == 0).then_some(&draws);
            record_mesh_calls(tally, batch[0] * 8, 4, false, |slot, _, _, _| {
                ids.push(record_base(slot, 2, 4));
                true
            }).unwrap();
        }
        let step = if counted { 2 } else { 0 };
        assert_eq!(offsets, [(2, 4, kind), (2, 28, kind + step), (1, 52, kind + 2 * step)]);
        assert_eq!(ids, [0, 4].repeat(5));
        ids.clear();
    }
    assert_eq!(draws.get(), 2);
}

#[test]
fn paired_mesh_restarts_group_ids_without_replaying_a_partial_draw() {
    let draws = crate::readers::Tally::new();
    let mut seen = Vec::new();
    record_mesh_calls(Some(&draws), 8, 4, true, |slot, base, n, second_start| {
        assert_eq!(second_start, slot == 2);
        seen.push((slot, base, n));
        true
    }).unwrap();
    assert_eq!(seen, [(0, 0, 4), (1, 4, 4), (2, 0, 4), (3, 4, 4)]);
    assert_eq!(draws.get(), 2);
    for failure in 0..4 {
        let outcome = record_mesh_calls(Some(&draws), 8, 4, true, |slot, _, _, _| slot != failure);
        let failure_kind = outcome.unwrap_err();
        let consumed = failure_kind.pair_result().consumed() as u32;
        assert_eq!(failure_kind == MeshFailure::FirstComplete, failure == 2);
        // Original calls after this prefix must still go through normal replay.
        assert_eq!(consumed, failure.div_ceil(2), "failed at slot {failure}");
    }
}

#[test]
fn mesh_pair_applies_transient_bindings_once_even_when_the_second_draw_retries() {
    use crate::mesh_emu::pairs::{Edit, Edits};
    let words = [
        Edit::Constant(0, 42, 0).words(),
        Edit::View(1, 1234, 0).words(),
        Edit::Table(2, 999, Some(77)).words(),
    ];
    // Fail at each of four slices, then complete both calls.
    for stop in 0..=4 {
        let draws = crate::readers::Tally::new();
        let mut state = State::default();
        let mut edits = Edits(&words);
        let result = record_mesh_calls(Some(&draws), 8, 4, true, |slot, _, _, second_start| {
            if second_start {
                edits.apply(&mut state);
            }
            if slot < 2 {
                assert!(state.graphics.is_empty());
            } else {
                state.assert_mesh_edits();
            }
            slot != stop
        });
        if result.is_err_and(|e| e.pair_result().consumed() < 2) {
            edits.apply(&mut state);
        }
        assert!(edits.0.is_empty());
        state.assert_mesh_edits();
        assert_eq!(state.table_slots[0][2].serial, 1);
    }
}

#[test]
fn emulated_mesh_counts_one_draw_per_recorded_call() {
    let draws = crate::readers::Tally::new();
    assert!(record_mesh_chunks(Some(&draws), 0, 3, |_, _| unreachable!()));
    assert!(!record_mesh_chunks(Some(&draws), 1, 0, |_, _| unreachable!()));
    assert!(!record_mesh_chunks(Some(&draws), 1, 3, |_, _| false));
    assert_eq!(draws.get(), 0);
    let mut chunks = Vec::new();
    assert!(record_mesh_chunks(Some(&draws), 7, 3, |base, n| {
        chunks.push((base, n));
        true
    }));
    assert_eq!(chunks, [(0, 3), (3, 3), (6, 1)]);
    assert_eq!(draws.get(), 1);
    assert!(record_mesh_chunks(Some(&draws), 1, 4096, |_, _| true));
    assert_eq!(draws.get(), 2);
    assert!(!record_mesh_chunks(Some(&draws), 7, 3, |base, _| base == 0));
    assert_eq!(draws.get(), 3);
}

/// The draws traced since the last present (diagnostics builds, with
/// debug logging for this module): logged when the frame comes out black.
#[cfg(feature = "diagnostics")]
static FRAME: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The draws traced since the last call.
#[cfg(feature = "diagnostics")]
pub(crate) fn take_frame() -> Vec<String> {
    std::mem::take(&mut *FRAME.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Draws, mesh dispatches and dispatches recorded but not run on the host
/// since the last call, by [`Miss`].
pub(crate) fn take_dropped() -> [u64; 13] {
    DROPPED.each_ref().map(|n| n.swap(0, Ordering::Relaxed))
}

/// Draws and dispatches dropped since the last [`take_dropped`].
pub(crate) fn dropped_now() -> u64 {
    DROPPED.iter().map(|n| n.load(Ordering::Relaxed)).sum()
}
/// A root SRV's dynamic slot in a list, and the host copy it shows.
type RootSlot = (u32, Option<std::sync::Arc<crate::shadow::Shadow>>);

/// Buffer views of the heap whose slot showed another host buffer than
/// the copy the pass brought up to date for them, since the start
/// (diagnostics; for the memory line). It stays 0 while the pass and the
/// slots agree.
#[cfg(feature = "diagnostics")]
pub(crate) static HEAP_VIEWS_ELSEWHERE: AtomicU64 = AtomicU64::new(0);
/// Draws that recorded their vertex buffers or index buffer on the host
/// list, and draws that found both as recorded ([`State::input_buffers`]).
#[cfg(feature = "diagnostics")]
static INPUT_SETS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// The diagnostics report's line of [`INPUT_SETS`].
#[cfg(feature = "diagnostics")]
pub(crate) fn input_report(frames: f64) {
    let n = |k: usize| INPUT_SETS[k].swap(0, Ordering::Relaxed) as f64 / frames;
    tracing::debug!(
        "vertex and index buffers per frame: draws that recorded them on their host list {:.0}, draws that found them as \
         recorded {:.0}",
        n(0),
        n(1)
    );
}
/// Passes over the view heap's buffer views for shaders that pick them by
/// index ([`State::heap_buffers`]), and the microseconds they took.
pub(crate) static HEAP_BUFFER_PASSES: AtomicU64 = AtomicU64::new(0);

// Distinct from a new heap (u64::MAX). Count only readers that observed
// an unfinished sweep on their own heap, never generic lock contention.
const HEAP_SWEEP_ACTIVE: u64 = u64::MAX - 1;
static SWEEP_OVERLAPS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn guard_totals() -> (u64, u64) {
    (
        SWEEP_OVERLAPS.load(Ordering::Relaxed),
        crate::byteviews::REFUSED_NULLS.load(Ordering::Relaxed),
    )
}

fn record_sweep_overlap(observed: u64, frame: u64) {
    if observed == HEAP_SWEEP_ACTIVE {
        let total = SWEEP_OVERLAPS.fetch_add(1, Ordering::Relaxed) + 1;
        if total.is_power_of_two() {
            tracing::info!(
                frame,
                sweep_overlaps = total,
                "descriptor guard: reader synchronized with an active heap refresh"
            );
        }
    }
}
pub(crate) static HEAP_BUFFER_MICROS: AtomicU64 = AtomicU64::new(0);
/// Buffer views the pass looked at, and the host copies it refreshed.
pub(crate) static HEAP_PASS_VIEWS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Of the views looked at, by what named them: the slot was written; a
/// release ended its view; the host copies of its memory changed; a pass
/// over every slot (a heap's first, or after more releases or changes than
/// their logs keep); in a diagnostics build, the sweep's share
/// (`SWEEP_PASSES`).
pub(crate) static HEAP_PASS_WHY: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// What the sweep's looks found that none of the events had named
/// ([`Picks::unheard`]): a view that had ended; a view whose memory has no
/// copy any more; a copy where there was none; another copy; another range
/// of the same copy. While these stay 0 the events name every slot whose
/// answer changes, and the sweep finds nothing.
#[cfg(feature = "diagnostics")]
pub(crate) static HEAP_SWEEP_FOUND: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// Passes in which the sweep comes round to every buffer view of the heap
/// once.
#[cfg(feature = "diagnostics")]
const SWEEP_PASSES: usize = 16;

/// What the pass over the buffer views shaders pick by index
/// ([`State::heap_buffers`]) keeps of a title slot from pass to pass.
struct Picked {
    /// The host copy the slot's view reads and the range `[from, to)` it
    /// reads there; none while its memory has no copy.
    copy: Option<(std::sync::Arc<crate::shadow::Shadow>, u64, u64)>,
    /// The title memory whose host copies decide `copy`
    /// (`descriptor::host::buffer_copy_watched`).
    watch: (u64, u64),
    /// The view table's entry the slot's record names, if it names one.
    entry: Option<u32>,
}

impl Picked {
    /// Whether `other` is what `self` keeps: the same watch, entry, and copy
    /// over the same range.
    fn same(&self, other: &Picked) -> bool {
        self.watch == other.watch
            && self.entry == other.entry
            && match (&self.copy, &other.copy) {
                (None, None) => true,
                (Some((a, a_from, a_to)), Some((b, b_from, b_to))) => {
                    std::sync::Arc::ptr_eq(a, b) && (a_from, a_to) == (b_from, b_to)
                }
                _ => false,
            }
    }
}

/// Watched ranges longer than this are kept apart ([`Picks::big_watch`]).
const BIG_WATCH: u64 = 64 << 10;

#[test]
fn watched_meeting_finds_what_a_look_at_every_watch_finds() {
    // A plain generator: no dependency for a test.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for _ in 0..50 {
        let mut picks = Picks::default();
        for slot in 0..2000u32 {
            let start = next(64 << 20);
            let len = if next(10) == 0 {
                next(8 << 20) + 1
            } else {
                next(BIG_WATCH * 2) + 1
            };
            picks.put(
                slot,
                Picked {
                    copy: None,
                    watch: (start, start + len),
                    entry: None,
                },
            );
        }
        let changes = joined(
            (0..next(200))
                .map(|_| {
                    let s = next(64 << 20);
                    (s, s + next(1 << 20) + 1)
                })
                .collect(),
        );
        let mut fast = Vec::new();
        picks.watched_meeting(&changes, &mut fast);
        fast.sort_unstable();
        fast.dedup();
        let mut slow: Vec<u32> = picks
            .by_watch
            .iter()
            .filter(|(w, _)| meets(&changes, **w))
            .flat_map(|(_, at)| at.iter().copied())
            .collect();
        slow.sort_unstable();
        assert_eq!(fast, slow);
        for slot in 0..1000u32 {
            picks.take(slot);
        }
        assert!(
            picks
                .big_watch
                .iter()
                .all(|w| picks.by_watch.contains_key(w))
        );
    }
}

/// The pass's slots of one host heap, with what names the ones to look at
/// again: a release by the entry of the view it ends, a change of host
/// copies by the memory it is told for.
#[derive(Default)]
struct Picks {
    passes: u64,
    /// The counts of copy changes (`descriptor::stage::seq`) and of ended
    /// views (`descriptor::ended_count`) the last pass began at.
    seq: u64,
    ended: u64,
    /// Where the sweep's next share begins.
    #[cfg(feature = "diagnostics")]
    cursor: u32,
    slots: crate::host::FastMap<u32, Picked>,
    /// (entry, slot) of the slots whose record names a table entry.
    by_entry: std::collections::BTreeSet<(u32, u32)>,
    /// The slots of each watched range.
    by_watch: std::collections::BTreeMap<(u64, u64), std::collections::BTreeSet<u32>>,
    /// The watched ranges longer than [`BIG_WATCH`]: met by a look at each, the others by a range of
    /// `by_watch` around each change ([`Picks::watched_meeting`]).
    big_watch: std::collections::BTreeSet<(u64, u64)>,
    /// Per host copy that slots' views read (by the copy's address): what
    /// they read of it ([`Span`]). Kept as slots are taken and put: a pass
    /// refreshes each copy over the span its views cover, and working the
    /// spans out from every slot at every pass was most of the pass (some
    /// 80,000 slots for 6,400 copies, each hashed into a map made anew).
    spans: crate::host::FastMap<usize, Span>,
    /// The slots whose view reads a copy.
    views: u32,
    /// `spans` as the pass hands them on ([`Picks::publish`]), made again
    /// only when a copy comes or goes or its span changes (`spans_dirty`):
    /// most passes change none.
    published: Option<PublishedSpans>,
    spans_dirty: bool,
}

/// Per host copy of [`Picks`], the span its picked views cover: those whose
/// card buffer is the layer's as one batch for the list to hold, the others
/// to refresh one by one.
#[derive(Clone)]
struct PublishedSpans {
    owned: std::sync::Arc<crate::host::OwnedBatch>,
    unowned: std::sync::Arc<[(std::sync::Arc<crate::shadow::Shadow>, u64, u64)]>,
}

/// The views of [`Picks`]' slots that read one host copy: where they begin
/// and end in title memory, each with the number of views there. The span
/// they cover is from the lowest beginning to the highest end.
struct Span {
    shadow: std::sync::Arc<crate::shadow::Shadow>,
    from: std::collections::BTreeMap<u64, u32>,
    to: std::collections::BTreeMap<u64, u32>,
}

impl Span {
    /// The span the views cover: lowest beginning, highest end.
    fn outer(&self) -> Option<(u64, u64)> {
        Some((*self.from.keys().next()?, *self.to.keys().next_back()?))
    }
}

/// Per host view heap: what each slot's buffer view reads, kept from pass
/// to pass ([`Picks`]), by the host heap's address. A heap's entry goes
/// with the heap ([`forget_heap`]): a later heap at the same address would
/// otherwise take this one's passes, slots, spans and copies (upstream #1836).
static HEAP_PICKS: std::sync::Mutex<Option<crate::host::FastMap<usize, Picks>>> =
    std::sync::Mutex::new(None);

/// Drops the per-heap buffer-view cache of a title descriptor heap's host
/// heap that goes (`crate::descriptor::Heap::drop`).
pub(crate) fn forget_heap(host: &crate::descriptor::host::HostHeap) {
    // Taken out under the lock and dropped after it: a large heap's picks
    // hold tens of thousands of entries, and every recording thread passes
    // through this lock.
    let gone = HEAP_PICKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|kept| kept.remove(&(std::ptr::from_ref(host) as usize)));
    drop(gone);
}

impl Picks {
    fn take(&mut self, slot: u32) -> Option<Picked> {
        let was = self.slots.remove(&slot)?;
        if let Some(entry) = was.entry {
            self.by_entry.remove(&(entry, slot));
        }
        if let Some((shadow, from, to)) = &was.copy {
            let key = std::sync::Arc::as_ptr(shadow) as usize;
            if let Some(span) = self.spans.get_mut(&key) {
                let outer = span.outer();
                for (ends, at) in [(&mut span.from, from), (&mut span.to, to)] {
                    if let Some(n) = ends.get_mut(at) {
                        *n -= 1;
                        if *n == 0 {
                            ends.remove(at);
                        }
                    }
                }
                if span.from.is_empty() {
                    self.spans.remove(&key);
                    self.spans_dirty = true;
                    // Drop the snapshot now: it holds the copies.
                    self.published = None;
                    self.views -= 1;
                } else if span.outer() != outer {
                    self.spans_dirty = true;
                    // Drop the snapshot now: it holds the copies.
                    self.published = None;
                }
            }
        }
        if let Some(at) = self.by_watch.get_mut(&was.watch) {
            at.remove(&slot);
            if at.is_empty() {
                self.by_watch.remove(&was.watch);
                self.big_watch.remove(&was.watch);
            }
        }
        Some(was)
    }

    /// `spans` as the pass hands them on, made again only if they changed.
    fn publish(&mut self) -> PublishedSpans {
        if self.spans_dirty || self.published.is_none() {
            let (owned, unowned): (Vec<_>, Vec<_>) = self
                .spans
                .values()
                .filter_map(|span| {
                    let (from, to) = span.outer()?;
                    Some((span.shadow.clone(), from, to))
                })
                .partition(|(shadow, _, _)| shadow.only_held());
            self.published = Some(PublishedSpans {
                owned: crate::host::OwnedBatch::new(owned),
                unowned: unowned.into(),
            });
            self.spans_dirty = false;
        }
        self.published.clone().expect("published above")
    }

    fn put(&mut self, slot: u32, picked: Picked) {
        if let Some(entry) = picked.entry {
            self.by_entry.insert((entry, slot));
        }
        if let Some((shadow, from, to)) = &picked.copy {
            let span = self
                .spans
                .entry(std::sync::Arc::as_ptr(shadow) as usize)
                .or_insert_with(|| {
                    self.spans_dirty = true;
                    // Drop the snapshot now: it holds the copies.
                    self.published = None;
                    Span {
                        shadow: shadow.clone(),
                        from: Default::default(),
                        to: Default::default(),
                    }
                });
            let outer = span.outer();
            *span.from.entry(*from).or_default() += 1;
            *span.to.entry(*to).or_default() += 1;
            if span.outer() != outer {
                self.spans_dirty = true;
                // Drop the snapshot now: it holds the copies.
                self.published = None;
            }
            self.views += 1;
        }
        if picked.watch.1.saturating_sub(picked.watch.0) > BIG_WATCH {
            self.big_watch.insert(picked.watch);
        }
        self.by_watch.entry(picked.watch).or_default().insert(slot);
        self.slots.insert(slot, picked);
    }

    /// Into `slots`, the slots whose watched range meets one of `changes` ([`joined`]: sorted, apart). A range
    /// of at most [`BIG_WATCH`] bytes that meets `[start, end)` begins in `[start - BIG_WATCH, end)`: only those
    /// are looked at (the pass looked at all 86,000 watches for some 100 changes, 2.5 ms a frame on the
    /// title's recording thread).
    fn watched_meeting(&self, changes: &[(u64, u64)], slots: &mut Vec<u32>) {
        for &(start, end) in changes {
            for (&(from, to), at) in self
                .by_watch
                .range((start.saturating_sub(BIG_WATCH), 0)..(end, 0))
            {
                if to > start && to - from <= BIG_WATCH {
                    slots.extend(at.iter().copied());
                }
            }
        }
        for watch in &self.big_watch {
            if meets(changes, *watch)
                && let Some(at) = self.by_watch.get(watch)
            {
                slots.extend(at.iter().copied());
            }
        }
    }

    /// What a look at a slot no event named found changed, as an index of
    /// [`HEAP_SWEEP_FOUND`]: `before` and `now` what was kept of the slot
    /// and what is, `alive` whether its record names a view now.
    #[cfg(feature = "diagnostics")]
    fn unheard(before: Option<&Picked>, alive: bool, now: Option<&Picked>) -> Option<usize> {
        let had = before.and_then(|p| p.copy.as_ref());
        let has = now.and_then(|p| p.copy.as_ref());
        match (had, has) {
            (_, None) if before.is_some() && !alive => Some(0),
            (Some(_), None) => Some(1),
            (None, Some(_)) => Some(2),
            (Some(a), Some(b)) if !std::sync::Arc::ptr_eq(&a.0, &b.0) => Some(3),
            (Some(a), Some(b)) if (a.1, a.2) != (b.1, b.2) => Some(4),
            _ => None,
        }
    }
}

/// `ranges` in order, those that meet joined.
fn joined(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match out.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}

/// Whether one of the ranges of [`joined`] meets `[start, end)`.
fn meets(joined: &[(u64, u64)], (start, end): (u64, u64)) -> bool {
    // The first that ends past `start`: they are apart, so in order by
    // their ends too.
    let k = joined.partition_point(|r| r.1 <= start);
    joined.get(k).is_some_and(|r| r.0 < end)
}
use crate::work::Miss;
fn inspection_state<T>(wire: Option<&T>, enabled: impl FnOnce() -> bool) -> Option<&T> {
    wire.filter(|_| enabled())
}

// Empty grids execute no groups. An unarmed ray query would otherwise
// fail at structure binding after resolving the pipeline.
fn empty_pass(groups: [u32; 3], rays_found: bool, missing_structure: impl FnOnce() -> bool) -> bool {
    !rays_found && (groups.contains(&0) || missing_structure())
}

#[test]
fn inspection_requires_a_wire_pipeline_and_an_active_toggle() {
    assert_eq!(inspection_state(None::<&u8>, || unreachable!()), None);
    assert_eq!(inspection_state(Some(&5), || false), None);
    assert_eq!(inspection_state(Some(&5), || true), Some(&5));
}

#[test]
fn no_rt_culling_keeps_nonempty_compute_and_rt_work() {
    for groups in [[0, 1, 1], [1, 0, 1], [1, 1, 0]] {
        assert!(empty_pass(groups, false, || unreachable!()));
        assert!(!empty_pass(groups, true, || unreachable!()));
    }
    assert!(empty_pass([1; 3], false, || true));
    assert!(!empty_pass([1; 3], false, || false));
    assert!(!empty_pass([1; 3], true, || unreachable!()));
}

#[test]
fn descriptor_group_requires_same_list_heap_and_contents() {
    let mut scratch = LocalScratch {
        group: Some((7, 9, vec![2, 1], (8, 24))),
        ..Default::default()
    };
    assert_eq!(scratch.existing_group(7, 9, &[2, 1]), Some((8, 24)));
    assert_eq!(scratch.existing_group(6, 9, &[2, 1]), None);
    assert_eq!(scratch.existing_group(7, 8, &[2, 1]), None);
    assert_eq!(scratch.existing_group(7, 9, &[2, 0]), None);
    scratch.clear();
    assert_eq!(scratch.existing_group(7, 9, &[2, 1]), None);
}

static DROPPED: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];

// Keep the reason for a missing pipeline separate from a failure after
// obtaining one. Only the latter is a failure of the emulated draw.
fn legacy_mesh_dispatch<T>(
    skipped: bool,
    ready: impl FnOnce() -> Option<T>,
    missing: impl FnOnce() -> Miss,
    draw: impl FnOnce(T) -> bool,
) -> Result<(), Miss> {
    if skipped {
        return Err(Miss::Skipped);
    }
    let pipeline = ready().ok_or_else(missing)?;
    draw(pipeline).then_some(()).ok_or(Miss::Mesh)
}

#[test]
fn legacy_mesh_dispatch_preserves_missing_pipeline_reasons_and_draw_failure() {
    for reason in [Miss::Refused, Miss::Translation, Miss::Pending, Miss::Unset] {
        assert_eq!(
            legacy_mesh_dispatch(false, || None::<()>, || reason, |_| unreachable!()),
            Err(reason)
        );
    }
    let dispatch = |skip, ran| {
        legacy_mesh_dispatch(skip, || Some(()), || unreachable!(), |_| {
            assert!(!skip);
            ran
        })
    };
    assert_eq!(dispatch(true, true), Err(Miss::Skipped));
    assert_eq!(dispatch(false, false), Err(Miss::Mesh));
    assert_eq!(dispatch(false, true), Ok(()));
}

fn lost_draw(pipeline: usize, why: Miss) {
    crate::pipeline::attribute(pipeline as This, why);
    DROPPED[why as usize].fetch_add(1, Ordering::Relaxed);
}

#[test]
fn dropped_draws_keep_their_reasons_and_total() {
    for why in [Miss::Bind, Miss::Pending, Miss::Bind, Miss::Skipped] {
        lost_draw(0, why);
    }
    // Indirect work is attributed too, but this count never included it.
    crate::pipeline::attribute(std::ptr::null_mut(), Miss::Indirect);
    assert_eq!(dropped_now(), 4);
    let lost = take_dropped();
    assert_eq!(lost.iter().sum::<u64>(), 4);
    assert_eq!(crate::work::by_reason(&lost), "2 binding, 1 skipped, 1 pending");
    assert_eq!(crate::work::by_reason(&take_dropped()), "none");
}

/// Marks the last traced draw as not run on the host.
#[cfg(feature = "diagnostics")]
fn dropped(pipeline: usize) {
    crate::pipeline::note_drop(pipeline as This);
    if let Some(last) = FRAME.lock().unwrap_or_else(|e| e.into_inner()).last_mut() {
        last.push_str(" DROPPED");
    }
}

/// Dispatches run on the host so far.
static DISPATCHED: crate::readers::Tally = crate::readers::Tally::new();

pub(crate) fn dispatched() -> u64 {
    DISPATCHED.get()
}

/// The host address of a root constant buffer view: its buffer's host
/// copy, or for a constant buffer not 256-byte aligned there (the console
/// needs 16) a copy in upload memory.
/// shortcut: a root view has no size; constant buffers are taken as 64 KiB
/// (cut at their buffer's end).
///
/// `size`: what the engine's setter stored for the view (0: nothing).
/// The host address a root CBV at `address` is bound at (`None`: the view
/// has no host copy). Also returns `true` if a per-draw deferred fill was used.
fn root_view_fast(
    list: &HostList,
    memo: &mut Memo,
    address: u64,
    size: u64,
) -> (Option<u64>, bool, bool) {
    // A root view at a null address: a buffer of zeros, what a null view
    // reads, and no copy of the memory from 0 on.
    if crate::shadow::in_null_page(address) {
        return (crate::shadow::zeros(), false, true);
    }
    let (slots, refresher) = (&mut memo.slots, &mut memo.refresher);
    let Some((shadow, _)) = slots.find_ref(address, 1, Asker::RootCbv) else {
        return (None, false, false);
    };
    let len = shadow.left(address).min(1 << 16);
    let gpu = shadow.gpu(address);
    let cacheable = !shadow.is_window();
    // Who asks: with the engine's size, it is what the reader may read.
    let ask = if size != 0 {
        Ask::sized(Who::RootCbv, size)
    } else {
        Ask::sizeless(Who::RootCbv)
    };
    if shadow.needs_padded_root(address, size) {
        refresher.refresh(list, shadow, address, len, ask);
        return (list.padded_root(shadow, address, false), false, false);
    }
    if gpu % 256 == 0 {
        refresher.refresh(list, shadow, address, len, ask);
        return (Some(gpu), false, cacheable);
    }
    // Memory the GPU owns: from its host copy, on the card where the list
    // stands.
    if shadow.owned() {
        refresher.refresh(list, shadow, address, len, ask);
        if let Some(gpu) = list.card_constants(shadow, address, len) {
            crate::host::CARD_CONSTANTS[6].fetch_add(1, Ordering::Relaxed);
            return (Some(gpu), false, false);
        }
        crate::regions::refused(
            crate::regions::Refused::Constants,
            address as usize,
            len as usize,
        );
    }
    let Some((gpu, to)) = list.scratch(len) else {
        return (None, true, false);
    };
    list.defer_fill(
        to,
        address as *const u8,
        len as usize,
        crate::host::StepFrom::FillRoot,
    );
    (Some(gpu), true, false)
}

fn view_bias_memo(
    roots: &[Root],
    blocks: &[UploadBlock],
    upload_min: u64,
    upload_max: u64,
    slot: u8,
    memo: &mut Memo,
) -> u32 {
    let Some(&Root::View(address, _)) = roots.get(usize::from(slot)) else {
        return 0;
    };
    if !blocks.is_empty()
        && address >= upload_min
        && address < upload_max
        && blocks
            .iter()
            .any(|b| b.start <= address && address - b.start < b.len)
    {
        return (address & 15) as u32;
    }
    memo.slots
        .find_ref(address, 1, Asker::ViewBias)
        .map_or(0, |(s, base)| ((s.gpu(address) - base) & 15) as u32)
}

fn view_bias(
    roots: &[Root],
    blocks: &[UploadBlock],
    slot: u8,
    find: impl FnOnce(u64) -> Option<std::sync::Arc<crate::shadow::Shadow>>,
) -> u32 {
    let Some(&Root::View(address, _)) = roots.get(usize::from(slot)) else {
        return 0;
    };
    if blocks
        .iter()
        .any(|b| b.start <= address && address - b.start < b.len)
    {
        return (address & 15) as u32;
    }
    find(address).map_or(0, |s| {
        // SAFETY: a live buffer.
        let base = unsafe { s.buffer.GetGPUVirtualAddress() };
        ((s.gpu(address) - base) & 15) as u32
    })
}

/// Brings a root shader resource view at `address` in `shadow` up to date
/// for a draw: with a `size` from the engine's setter (`crate::rootsize`)
/// that many bytes, copied whole at submission with nothing asked of the
/// guards (`Shadow::refresh_exact`); without one `len` bytes from there,
/// as root views always were. Counted either way (diagnostics).
fn refresh_root_srv(
    refresher: &mut MemoRefresher,
    list: &HostList,
    shadow: &std::sync::Arc<crate::shadow::Shadow>,
    address: u64,
    size: u64,
    len: u64,
) {
    let left = shadow.left(address);
    if size != 0 {
        let len = size.min(left);
        #[cfg(feature = "diagnostics")]
        {
            crate::rootsize::used(false, address, size, len, left);
            crate::finals::view_bound(address as usize, len as usize);
        }
        refresher.refresh_exact(
            list,
            shadow,
            address,
            len,
            Ask::sized(Who::RootSrvSized, size),
        );
        return;
    }
    #[cfg(feature = "diagnostics")]
    crate::rootsize::used(false, address, size, len, left);
    refresher.refresh(list, shadow, address, len, Ask::sizeless(Who::RootSrv));
}

/// A kind of root argument a bind sends a host list ([`Sent`]).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Arg {
    Srv = 1,
    Cbv,
    Uav,
    Table,
    Constants,
}

/// One root parameter's argument as the host list has it.
#[derive(Default)]
struct Had {
    /// 0 while not known, else the [`Arg`].
    kind: u8,
    /// A view's address or a table's handle.
    value: u64,
    /// A block of constants (inline up to 16 dwords without heap allocation).
    words: SmallWords,
}

/// The root arguments the host list has, by bind point (graphics, compute)
/// and root parameter, as the binds sent them under the root signature set
/// there ([`State::host_roots`]): a bind sends an argument only if it is
/// another than the list has. A list keeps its root arguments from draw to
/// draw while the root signature stays, and vkd3d-proton does not compare
/// them: every set marks its parameter dirty, and the next draw sends the
/// driver what is dirty (the constants, the tables' offsets, the root
/// descriptors), equal or not.
///
/// Known from the root signature's set on ([`Sent::begin`]). Whatever else
/// sets root arguments on the list, a pass of the layer's, sets its own
/// root signature for them, after which the next bind sets the pipeline's
/// again (`State::host_compute_lost`, `State::set_again`). A dword written
/// alone into a block of constants leaves the block not known
/// ([`Sent::forget`]).
#[derive(Default)]
struct Sent {
    had: [Vec<Had>; 2],
}

impl Sent {
    // A D3D12 root signature fits in 64 DWORDs. Copy the constants that
    // were actually sent, including any view remapping, before splitting.
    fn split_words(&self, param: u32, dword: u32, width: u32) -> Option<[u32; 64]> {
        let had = self.had[1].get(param as usize)?;
        if had.kind != Arg::Constants as u8 || had.words.len() != width as usize
            || dword >= width || width > 64 || had.words[dword as usize] != 0
        {
            return None;
        }
        let mut words = [0; 64];
        words[..width as usize].copy_from_slice(&had.words);
        Some(words)
    }

    /// A root signature was set at the bind point: none of its arguments is
    /// known.
    fn begin(&mut self, compute: bool) {
        self.had[usize::from(compute)]
            .iter_mut()
            .for_each(|h| h.kind = 0);
    }

    fn forget(&mut self, compute: bool, param: u32) {
        if let Some(h) = self.had[usize::from(compute)].get_mut(param as usize) {
            h.kind = 0;
        }
    }

    #[inline(always)]
    fn at(&mut self, compute: bool, param: u32) -> &mut Had {
        let had = &mut self.had[usize::from(compute)];
        if had.len() <= param as usize {
            had.resize_with(param as usize + 1, Had::default);
        }
        &mut had[param as usize]
    }

    /// Sets the view at address `value`, or the table at handle `value`, at
    /// root parameter `param`, unless the list has it there.
    ///
    /// # Safety
    /// An open list with the root signature of `param` set; the address is
    /// in memory that lives until the list has run, the handle in the bound
    /// heap.
    #[inline(always)]
    unsafe fn set(&mut self, list: &HostList, compute: bool, param: u32, kind: Arg, value: u64) {
        use crate::tablefill::{N, add};
        let table = kind == Arg::Table;
        let had = self.at(compute, param);
        if (had.kind, had.value) == (kind as u8, value) {
            add(
                if table {
                    N::RootTablesSame
                } else {
                    N::RootViewsSame
                },
                1,
            );
            return;
        }
        (had.kind, had.value) = (kind as u8, value);
        add(if table { N::RootTables } else { N::RootViews }, 1);
        let l = &list.list;
        // SAFETY: the caller's.
        unsafe {
            match (kind, compute) {
                (Arg::Srv, false) => l.SetGraphicsRootShaderResourceView(param, value),
                (Arg::Srv, true) => l.SetComputeRootShaderResourceView(param, value),
                (Arg::Cbv, false) => l.SetGraphicsRootConstantBufferView(param, value),
                (Arg::Cbv, true) => l.SetComputeRootConstantBufferView(param, value),
                (Arg::Uav, false) => l.SetGraphicsRootUnorderedAccessView(param, value),
                (Arg::Uav, true) => l.SetComputeRootUnorderedAccessView(param, value),
                (Arg::Table, false) => l.SetGraphicsRootDescriptorTable(
                    param,
                    D3D12_GPU_DESCRIPTOR_HANDLE { ptr: value },
                ),
                (Arg::Table, true) => l.SetComputeRootDescriptorTable(
                    param,
                    D3D12_GPU_DESCRIPTOR_HANDLE { ptr: value },
                ),
                (Arg::Constants, _) => unreachable!("constants are set whole (Sent::constants)"),
            }
        }
    }

    /// Sets the constants `values`, the whole of root parameter `param`,
    /// unless the list has them there.
    ///
    /// # Safety
    /// An open list with the root signature of `param` set; `values` covers
    /// the parameter.
    #[inline(always)]
    unsafe fn constants(&mut self, list: &HostList, compute: bool, param: u32, values: &[u32]) {
        use crate::tablefill::{N, add};
        let had = self.at(compute, param);
        if had.kind == Arg::Constants as u8 && &*had.words == values {
            add(N::RootConstantsSame, 1);
            return;
        }
        had.kind = Arg::Constants as u8;
        had.words.clear();
        had.words.write_at(0, values);
        add(N::RootConstants, 1);
        let (l, count) = (&list.list, values.len() as u32);
        // SAFETY: the caller's.
        unsafe {
            if compute {
                l.SetComputeRoot32BitConstants(param, count, values.as_ptr().cast(), 0);
            } else {
                l.SetGraphicsRoot32BitConstants(param, count, values.as_ptr().cast(), 0);
            }
        }
    }
}

macro_rules! once {
    ($($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!($($arg)*));
    }};
}

/// Whether a list can be built from the list before it: the layout read now names the same entries in the same
/// order (each its index and class), and the list before holds a record for each.
fn names_the_same(entries: &[u32], before: &[u32], records: usize) -> bool {
    const SHAPE: u32 = crate::tablefill::INDEX | 3 << crate::tablefill::CLASS_SHIFT;
    entries.len() == before.len()
        && records == entries.len()
        && entries
            .iter()
            .zip(before)
            .all(|(e, old)| (e ^ old) & SHAPE == 0)
}

/// Whether the words of the list before, and the places of their entries, are sized as a whole build sizes them
/// for a table of `count` slots (a word and a place for each slot, one of each for an empty table).
fn sized_for(count: u32, words: usize, at: usize) -> bool {
    words == count.max(1) as usize && at == words
}

/// Whether the vertex range `[first, first + count)` fits `size` bytes at `stride` bytes a vertex, summed in u64
/// (in u32 a wrapped range handed the GPU a tiny span for a huge draw).
fn vertices_fit(first: u32, count: u32, stride: u64, size: u64) -> bool {
    (u64::from(first) + u64::from(count))
        .checked_mul(stride)
        .is_some_and(|len| len <= size)
}

/// The reflections' miss program's first root constant for opaque surfaces'
/// rays (1 is transparent surfaces; water follows). Ported from OP-lite commit
/// `ffe6b5c` (`ambient.rs::MISS_OPAQUE`, GPL-3.0-or-later).
const MISS_OPAQUE: u32 = 0;

/// `JAXE_RAYMISS_KEEP`: controls whether the reflections' miss program for
/// opaque surfaces (`CS_RayMiss_<8 hex>_`, first root constant
/// [`MISS_OPAQUE`]) runs when dispatched indirectly.
/// - unset or empty: skip only when ray tracing is off
///   (`!crate::rt::rays_found()`), leaving RT-on sessions unchanged while
///   preventing the bright-mirror indoor phone screen when rays find nothing;
/// - `1` (or `on` / `true`): always run;
/// - `0` (or `off` / `false`): never run.
/// Transparent and water runs (`layer != 0`) are always kept. Ported from
/// OP-lite commit `ffe6b5c` (`draw.rs::sky_miss_left_out`, GPL-3.0-or-later).
fn parse_raymiss_keep(value: Option<&str>) -> Option<bool> {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on" | "true") => Some(true),
        Some("0" | "off" | "false") => Some(false),
        _ => None,
    }
}

/// Whether an opaque reflections' miss dispatch should be left out given its
/// first root constant (`layer`), the `JAXE_RAYMISS_KEEP` override (`asked`),
/// and whether the title's rays can find anything (`rays_found`).
fn should_skip_sky_miss(layer: Option<u32>, asked: Option<bool>, rays_found: bool) -> bool {
    layer == Some(MISS_OPAQUE) && !asked.unwrap_or(rays_found)
}

#[cfg(test)]
mod ported_tests {
    use super::{
        MISS_OPAQUE, names_the_same, parse_raymiss_keep, should_skip_sky_miss, sized_for,
        vertices_fit,
    };

    #[test]
    fn short_lists_and_wrapped_ranges_are_refused() {
        let now: Vec<u32> = (0..7).collect();
        assert!(!names_the_same(&now, &now, 6));
        assert!(names_the_same(&now, &now, 7));
        assert!(sized_for(7, 7, 7) && sized_for(0, 1, 1));
        assert!(!sized_for(7, 6, 6) && !sized_for(7, 7, 6) && !sized_for(0, 0, 0));
        assert!(!vertices_fit(0xFFFF_FFF0, 0x20, 4, 4096));
        assert!(vertices_fit(100, 300, 16, 6400));
    }

    #[test]
    fn raymiss_keep_parsing_and_skip_matrix() {
        assert_eq!(parse_raymiss_keep(None), None);
        assert_eq!(parse_raymiss_keep(Some("")), None);
        assert_eq!(parse_raymiss_keep(Some("  ")), None);
        assert_eq!(parse_raymiss_keep(Some("1")), Some(true));
        assert_eq!(parse_raymiss_keep(Some(" 1 ")), Some(true));
        assert_eq!(parse_raymiss_keep(Some("on")), Some(true));
        assert_eq!(parse_raymiss_keep(Some("TRUE")), Some(true));
        assert_eq!(parse_raymiss_keep(Some("0")), Some(false));
        assert_eq!(parse_raymiss_keep(Some("0 ")), Some(false));
        assert_eq!(parse_raymiss_keep(Some("off")), Some(false));
        assert_eq!(parse_raymiss_keep(Some("false")), Some(false));

        // Unset: skip opaque layer only when ray tracing is off.
        assert!(!should_skip_sky_miss(Some(MISS_OPAQUE), None, true));
        assert!(should_skip_sky_miss(Some(MISS_OPAQUE), None, false));
        // JAXE_RAYMISS_KEEP=1: always run even with ray tracing off.
        assert!(!should_skip_sky_miss(Some(MISS_OPAQUE), Some(true), false));
        assert!(!should_skip_sky_miss(Some(MISS_OPAQUE), Some(true), true));
        // JAXE_RAYMISS_KEEP=0: never run opaque layer even with ray tracing on.
        assert!(should_skip_sky_miss(Some(MISS_OPAQUE), Some(false), true));
        assert!(should_skip_sky_miss(Some(MISS_OPAQUE), Some(false), false));
        // Transparent (1), water (2), or missing root constants: always run.
        for layer in [Some(1), Some(2), None] {
            assert!(!should_skip_sky_miss(layer, None, false));
            assert!(!should_skip_sky_miss(layer, Some(false), false));
        }
    }
}

fn set(roots: &mut Vec<Root>, slot: u32, root: Root) {
    let slot = slot as usize;
    if roots.len() <= slot {
        roots.resize(slot + 1, Root::None);
    }
    roots[slot] = root;
}

impl State {
    pub(crate) fn reset(&mut self, pipeline: This) {
        let owner = crate::pipeline::Binding::retain(pipeline);
        self.clear();
        self.pipeline_owner = owner;
        self.pipeline = pipeline as usize;
    }

    /// What dropping it and taking `State::default()` did, keeping the
    /// containers' capacity (`crate::host::Reuse`): the dynamic slots given
    /// back first, as [`Drop`] does, then each field in the order of its
    /// declaration, the order they were dropped in (what the slots showed,
    /// `held`, the state's place in the order of lists and the root slots'
    /// copies, goes after the slots).
    pub(crate) fn clear(&mut self) {
        self.clear_inner(None, None);
    }

    pub(crate) fn clear_batched(
        &mut self,
        dyn_out: &mut Vec<(usize, u32, u32)>,
        live_out: &mut Vec<u64>,
    ) {
        self.clear_inner(Some(dyn_out), Some(live_out));
    }

    fn clear_inner(
        &mut self,
        dyn_out: Option<&mut Vec<(usize, u32, u32)>>,
        live_out: Option<&mut Vec<u64>>,
    ) {
        use crate::host::Reuse;
        self.reflection = None;
        self.fog = Default::default();
        let State {
            reflection: _,
            fog: _,
            ret_b_bytes,
            pipeline,
            pipeline_owner,
            heaps,
            graphics,
            compute,
            vertex,
            index,
            targets,
            depth,
            targets_key,
            depth_state,
            targets_noted,
            topology,
            topology_set,
            target_handles,
            depth_handle,
            targets_set,
            target_views,
            depth_view,
            viewports,
            scissors,
            blend,
            corona,
            stencil,
            depth_bounds,
            quad_mask,
            quad_classed,
            quad_bits,
            #[cfg(feature = "diagnostics")]
            quad_unused,
            #[cfg(feature = "diagnostics")]
            views,
            host_pipeline,
            host_depth_bias,
            host_roots,
            sent: _,
            host_heaps,
            heap_tables,
            dynamic,
            held,
            live,
            seen,
            root_uav_slots,
            table_slots,
            persistent,
            persistent_active,
            lent: _,
            singles,
            list_views,
            tables_gone,
            upload_blocks,
            upload_min,
            upload_max,
            last_upload,
            root_cache,
            part,
            kept_list,
            kept_ptrs,
            scratch,
            memo,
            local_scratch,
            last_list_view,
            list_bytes_views,
            input_vertex,
            input_index,
            input_copies,
        } = self;
        if let Some(out) = dyn_out {
            out.extend(dynamic.drain(..));
        } else {
            crate::descriptor::release_dynamic_batch(dynamic);
        }
        *ret_b_bytes = 0;
        *pipeline = 0;
        *pipeline_owner = None;
        *heaps = [0; 2];
        graphics.reuse();
        compute.reuse();
        *vertex = [VertexView::default(); 32];
        *index = IndexView::default();
        targets.reuse();
        *depth = 0;
        *targets_key = 0;
        *depth_state = 0;
        *targets_noted = None;
        *topology = 0;
        *topology_set = false;
        target_handles.reuse();
        *depth_handle = 0;
        *targets_set = false;
        target_views.reuse();
        *depth_view = None;
        viewports.reuse();
        scissors.reuse();
        *blend = None;
        *corona = Default::default();
        *stencil = None;
        *depth_bounds = None;
        *quad_mask = None;
        *quad_classed = None;
        *quad_bits = 0;
        #[cfg(feature = "diagnostics")]
        {
            *quad_unused = false;
        }
        #[cfg(feature = "diagnostics")]
        views.reuse();
        *host_pipeline = 0;
        *host_depth_bias = None;
        *host_roots = [0; 2];
        *host_heaps = [0; 2];
        *heap_tables = [(0, [0; 2], 0); 2];
        dynamic.reuse();
        held.reuse();
        if let Some(out) = live_out {
            let s = live.take_serial();
            if s != 0 {
                out.push(s);
            }
        } else {
            live.end();
        }
        seen.clear();
        root_uav_slots.reuse();
        // (Kept with their vectors' room: a list reset forgets them.)
        table_slots.iter_mut().flatten().for_each(SlotTable::forget);
        // A copy unused for IDLE_RESETS resets (about half a second) is freed: each of the ~600 lists kept one of
        // every persistent table it ever used (up to ~750 MB in long sessions). Every copy is built again after a
        // reset anyway, so one freed costs nothing more when it comes back.
        persistent_active.retain(|&idx| {
            let b = &mut persistent[idx as usize];
            b.made = false;
            if b.idle < IDLE_RESETS {
                b.idle += 1;
                true
            } else if b.words.capacity() != 0 {
                **b = Built::default();
                false
            } else {
                b.tracked = false;
                false
            }
        });
        singles.0 = 0;
        singles.1.reuse();
        list_views.reuse();
        *last_list_view = (0, 0, 0);
        list_bytes_views.reuse();
        local_scratch.clear();
        *tables_gone = false;
        upload_blocks.reuse();
        *upload_min = 0;
        *upload_max = 0;
        *last_upload = 0;
        root_cache.clear();
        *part = 0;
        *kept_list = 0;
        kept_ptrs.reuse();
        scratch.clear();
        memo.clear();
        memo.clear_refreshed();
        *input_vertex = None;
        *input_index = None;
        input_copies.clear();
    }

    /// The list handed `[at, at + len)` out to the title (`list.rs`,
    /// `allocate_upload`).
    pub(crate) fn upload_block(&mut self, at: u64, len: u64) {
        if len > 0 {
            if self.upload_blocks.is_empty() {
                self.upload_min = at;
                self.upload_max = at + len;
            } else {
                self.upload_min = self.upload_min.min(at);
                self.upload_max = self.upload_max.max(at + len);
            }
            self.upload_blocks.push(UploadBlock {
                start: at,
                len,
                copy: None,
            });
        }
    }

    /// For a root view at `address` inside a block the list handed out:
    /// the offset of `address` in `list`'s upload memory, its host GPU address
    /// and the bytes of the block from there on. The bytes are filled when the
    /// list is submitted, once per block and host list.
    #[inline]
    fn upload_view(&mut self, list: &HostList, address: u64) -> Option<(u64, u64, u64)> {
        if self.upload_blocks.is_empty() || address < self.upload_min || address >= self.upload_max
        {
            return None;
        }
        let idx = if let Some(b) = self.upload_blocks.get(self.last_upload)
            && b.start <= address
            && address - b.start < b.len
        {
            self.last_upload
        } else {
            let pos = self
                .upload_blocks
                .iter()
                .position(|b| b.start <= address && address - b.start < b.len)?;
            self.last_upload = pos;
            pos
        };
        let block = &mut self.upload_blocks[idx];
        if block.copy.is_none() {
            let (buffer, offset, gpu, to) = list.scratch_view(block.len)?;
            list.defer_fill(
                to,
                block.start as *const u8,
                block.len as usize,
                crate::host::StepFrom::FillUpload,
            );
            block.copy = Some((buffer.to_owned(), offset, gpu));
        }
        let &(_, offset, gpu) = block.copy.as_ref()?;
        let into = address - block.start;
        #[cfg(feature = "diagnostics")]
        {
            UPLOAD_VIEWS[0].fetch_add(1, Ordering::Relaxed);
            UPLOAD_VIEWS[1].fetch_add(block.len - into, Ordering::Relaxed);
        }
        Some((offset + into, gpu + into, block.len - into))
    }

    /// Like [`Self::upload_view`], also returning the scratch buffer resource for RET-B.
    fn upload_buffer_view(
        &mut self,
        list: &HostList,
        address: u64,
    ) -> Option<(ID3D12Resource, u64, u64)> {
        let (offset, _, left) = self.upload_view(list, address)?;
        let block = self.upload_blocks.get(self.last_upload)?;
        let (buffer, _, _) = block.copy.as_ref()?;
        Some((buffer.clone(), offset, left))
    }

    /// The title's topology; console-only ones become host lists (see
    /// [`crate::primitive`]).
    pub(crate) fn set_topology(&mut self, list: &HostList, topology: u32) {
        if self.topology_set && self.topology == topology {
            return;
        }
        self.topology = topology;
        self.topology_set = true;
        let host = match topology {
            RECTANGLES => 4,
            TRIANGLE_FAN | LINE_LOOP | QUADS | QUAD_STRIP => {
                once!(
                    topology,
                    "topology: a console topology is drawn as a triangle list"
                );
                4
            }
            t => t,
        };
        // SAFETY: an open list.
        unsafe {
            list.list
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(host as i32))
        };
    }

    pub(crate) fn set_pipeline(&mut self, pipeline: This) {
        if self.pipeline == pipeline as usize && self.quad_mask.is_none() {
            return;
        }
        self.pipeline_owner = crate::pipeline::Binding::retain(pipeline);
        self.pipeline = pipeline as usize;
        // A pipeline set puts its own sample mask back on the four pixels of
        // the quad.
        #[cfg(feature = "diagnostics")]
        if std::mem::take(&mut self.quad_unused) {
            quad_count(QuadN::ResetUnused, 1);
        }
        self.quad_mask = None;
        self.quad_classed = None;
    }

    /// The title's quad sample mask (slot 142, vt+0x470): sixteen bits of
    /// sample enables for each pixel of a 2 x 2 quad, from the low bits up the
    /// pixels at (x even, y even), (x odd, y even), (x even, y odd) and (x odd,
    /// y odd) of the window. In place of the pipeline's sample mask until the
    /// next pipeline set. (The order of the four is inferred from the
    /// hardware's layout of these masks, not read in code.)
    pub(crate) fn set_quad_mask(&mut self, mask: u64) {
        self.quad_mask = Some(mask);
        self.quad_classed = None;
        #[cfg(feature = "diagnostics")]
        {
            quad_count(QuadN::Set, 1);
            if mask != u64::MAX {
                quad_count(QuadN::SetOther, 1);
                self.quad_unused = true;
            }
            quad_value_seen(mask);
        }
    }

    /// What the quad sample mask does to a draw with `p`.
    fn quad_class(&mut self, p: &HostPipeline) -> Quad {
        let Some(mask) = self.quad_mask else {
            return Quad::Whole;
        };
        // The mask and the pipeline's samples and sample mask say it all: kept
        // until the title sets either.
        let key = std::ptr::from_ref(p) as usize;
        if let Some((k, class)) = self.quad_classed
            && k == key
        {
            return class;
        }
        let class = Self::quad_class_of(mask, p);
        self.quad_classed = Some((key, class));
        class
    }

    fn quad_class_of(mask: u64, p: &HostPipeline) -> Quad {
        // Only the target's samples count: bit 0 alone for one sample.
        let all = if p.samples >= 16 {
            0xffff
        } else {
            (1u32 << p.samples) - 1
        };
        let fields = [0, 1, 2, 3].map(|i| (mask >> (16 * i)) as u32 & all);
        if fields.iter().all(|&f| f == p.sample_mask & all) {
            return Quad::Whole;
        }
        let pixels = fields
            .iter()
            .enumerate()
            .fold(0, |b, (i, &f)| b | u32::from(f != 0) << i);
        Quad::Pixels(pixels, fields.iter().any(|&f| f != 0 && f != all))
    }

    // Empty direct draws have no vertex invocations or fragments. Preserve
    // query accounting, capture boundaries and the diagnostic path.
    fn empty_draw(&mut self, list: &HostList) -> bool {
        if cfg!(feature = "diagnostics") || !crate::gpu_cost::empty()
            || crate::hudless::wanted() || list.queries().open()
        {
            return false;
        }
        self.reflection = None;
        if crate::perf_flags::stage_barriers() {
            list.stages.shader(false);
        }
        crate::frame_lab::activated("empty");
        crate::gpu_cost::DRAWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        true
    }

    /// A draw with the bound pipeline whose quad sample mask enables no pixel
    /// and whose first stage stores nothing: it is not recorded (no pixel of
    /// it exists, and its vertices leave nothing behind).
    fn masked_out(&mut self) -> bool {
        if self.quad_mask.is_none() {
            return false;
        }
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return false;
        };
        let out = matches!(self.quad_class(p), Quad::Pixels(0, _))
            && !p
                .stages
                .first()
                .is_some_and(|s| s.translated().stores || s.translated().stores_images);
        #[cfg(feature = "diagnostics")]
        if out {
            quad_count(QuadN::Skipped, 1);
            self.quad_used();
        }
        out
    }

    /// The host pipeline a draw with `p`, the bound pipeline's, runs with:
    /// its quad mask variant (`crate::pipeline::quad_pipeline`) when the quad
    /// sample mask leaves out pixels of the quad, with their bits for its
    /// pixel stage; `p` itself otherwise, and while the variant is being made
    /// or when it cannot be (drawn whole, as without the mask).
    fn quad_pipeline<'p>(&mut self, p: &'p HostPipeline) -> &'p HostPipeline {
        #[cfg(feature = "diagnostics")]
        if self.quad_mask.is_some() {
            self.quad_used();
        }
        let Quad::Pixels(pixels, _partial) = self.quad_class(p) else {
            return p;
        };
        #[cfg(feature = "diagnostics")]
        {
            quad_count(QuadN::Pixels0 as usize + pixels.count_ones() as usize, 1);
            if _partial {
                quad_count(QuadN::Partial, 1);
            }
        }
        match crate::pipeline::quad_pipeline(self.pipeline as This) {
            // (the same geometry stage, or none, as the draw was checked for)
            Some(v) if v.rects == p.rects && v.mesh == p.mesh
                && v.mesh_emu.is_some() == p.mesh_emu.is_some() => {
                #[cfg(feature = "diagnostics")]
                quad_count(QuadN::Variant, 1);
                self.quad_bits = pixels;
                v
            }
            _ => {
                #[cfg(feature = "diagnostics")]
                quad_count(QuadN::Whole, 1);
                p
            }
        }
    }

    /// Diagnostics: a draw used the quad sample mask set last.
    #[cfg(feature = "diagnostics")]
    fn quad_used(&mut self) {
        if std::mem::take(&mut self.quad_unused) {
            quad_count(QuadN::UsedSets, 1);
        }
    }

    pub(crate) fn set_heaps(&mut self, heaps: &[This]) {
        let mut next = [0usize; 2];
        for &h in heaps {
            if !h.is_null() {
                let samplers = crate::descriptor::heap(h).samplers();
                next[usize::from(samplers)] = h as usize;
            }
        }
        self.heaps = next;
    }

    fn roots(&mut self, compute: bool) -> &mut Vec<Root> {
        if compute {
            &mut self.compute
        } else {
            &mut self.graphics
        }
    }

    /// The title binds the view table at `handle` at root parameter `slot`:
    /// the slot takes what describes it (`crate::tablefill`). A table the
    /// thread has just filled is a new table with that fill's layout,
    /// whatever the slot had. With no fill before it, the address the slot
    /// had last is the table it had (the title binds a table again with no
    /// fill only within the list it filled it in) and nothing changes;
    /// another address is a persistent table's or nothing described it,
    /// and a slot nothing described asks again at its next bind (the
    /// persistent tables are read once the title has made them).
    #[inline]
    pub(crate) fn set_table(&mut self, compute: bool, slot: u32, handle: u64) {
        self.set_table_as(compute, slot, handle, crate::tablefill::noted(handle));
    }

    /// [`Self::set_table`] with the layout the table's fill on the binding
    /// thread left, if one did.
    pub(crate) fn set_table_as(&mut self, compute: bool, slot: u32, handle: u64, filled: Option<u64>) {
        let slots = &mut self.table_slots[usize::from(compute)];
        let s = slot as usize;
        if slots.len() <= s {
            slots.resize_with(s + 1, SlotTable::default);
        }
        let at = &mut slots[s];
        if let Some(layout) = filled {
            // (Whether the list of the fill before stands: a build from it.)
            at.built.prior = at.built.made;
            (at.table, at.described, at.built.made) = (handle, Described::Transient(layout), false);
            at.serial = at.serial.wrapping_add(1);
        } else if at.table != handle || at.described == Described::None {
            (at.table, at.described, at.built.made) =
                (handle, crate::tablefill::unfilled(handle), false);
            at.serial = at.serial.wrapping_add(1);
        }
        set(self.roots(compute), slot, Root::Table(handle));
    }

    // The draw state's live roots are the cache. A list reset, bind point
    // change or intervening constant/table write cannot leave a stale hit.
    // Always consume a fresh table fill, even at an identical GPU handle.
    #[inline]
    pub(crate) fn same_root_view(&self, compute: bool, slot: u32, address: u64, size: u64) -> bool {
        matches!(self.roots_ref(compute).get(slot as usize),
            Some(Root::View(a, n)) if (*a, *n) == (address, size))
    }

    #[inline]
    pub(crate) fn same_root_table(&self, compute: bool, slot: u32, handle: u64) -> bool {
        let i = slot as usize;
        matches!(self.roots_ref(compute).get(i), Some(Root::Table(h)) if *h == handle)
            && self.table_slots[usize::from(compute)].get(i)
                .is_some_and(|s| s.table == handle && s.described != Described::None)
    }

    #[cfg(test)]
    pub(crate) fn native_state_probe(&self) -> (u32, f32, i32, Option<f32>, Option<u32>) {
        (self.topology, self.viewports[0].Width, self.scissors[0].left,
         self.blend.map(|b| b[2]), self.stencil)
    }

    #[cfg(test)]
    pub(crate) fn recorded_constant(&self, compute: bool, slot: usize, i: usize) -> Option<u32> {
        match self.roots_ref(compute).get(slot)? {
            Root::Constants(c) => c.get(i).copied(),
            _ => None,
        }
    }

    #[inline]
    pub(crate) fn set_view(&mut self, compute: bool, slot: u32, address: u64, size: u64) {
        set(self.roots(compute), slot, Root::View(address, size));
    }

    #[inline]
    pub(crate) fn set_constants(&mut self, compute: bool, slot: u32, values: &[u32], offset: u32) {
        let roots = self.roots(compute);
        let s = slot as usize;
        if !matches!(roots.get(s), Some(Root::Constants(_))) {
            set(roots, slot, Root::Constants(SmallWords::default()));
        }
        if let Root::Constants(c) = &mut roots[s] {
            c.write_at(offset as usize, values);
        }
    }

    #[inline]
    pub(crate) fn set_vertex_buffers(&mut self, start: u32, views: &[VertexView]) {
        self.input_vertex = None;
        for (i, v) in views.iter().enumerate() {
            if let Some(slot) = self.vertex.get_mut(start as usize + i) {
                *slot = *v;
            }
        }
    }

    pub(crate) fn clear_vertex_buffers(&mut self, start: u32, count: u32) {
        self.input_vertex = None;
        for slot in self
            .vertex
            .iter_mut()
            .skip(start as usize)
            .take(count as usize)
        {
            *slot = VertexView::default();
        }
    }

    #[inline]
    pub(crate) fn set_index_buffer(&mut self, view: Option<&IndexView>) {
        self.input_index = None;
        self.index = view.copied().unwrap_or_default();
    }

    /// Render targets and depth, set on the host list at once.
    pub(crate) fn set_targets(&mut self, list: &HostList, handles: &[u64], depth: u64) {
        let view = |i: usize| crate::descriptor::rtv_record(handles[i]);
        self.set_targets_as(list, handles, view, depth, crate::descriptor::dsv_record(depth));
    }

    /// [`Self::set_targets`] with the views the slots held at the call.
    pub(crate) fn set_targets_as(
        &mut self,
        list: &HostList,
        handles: &[u64],
        view: impl Fn(usize) -> Option<crate::descriptor::RtvRecord>,
        depth: u64,
        depth_view: Option<crate::descriptor::RtvRecord>,
    ) {
        if crate::host::host().is_none() {
            return;
        }
        let t0 = rec_tsc();
        if self.targets_set
            && self.depth_handle == depth
            && self.target_handles.as_slice() == handles
            && self.target_views.len() == handles.len()
        {
            let mut same = depth_view == self.depth_view;
            if same {
                for (i, old) in self.target_views.iter().enumerate() {
                    if view(i).as_ref() != Some(old) {
                        same = false;
                        break;
                    }
                }
            }
            if same {
                REC_PARTS[3].fetch_add(rec_tsc().wrapping_sub(t0), Ordering::Relaxed);
                return;
            }
        }
        self.target_handles.clear();
        self.target_handles.extend_from_slice(handles);
        self.depth_handle = depth;
        self.targets_set = true;
        self.target_views.clear();
        for (i, &h) in handles.iter().enumerate() {
            match view(i) {
                Some(record) => self.target_views.push(record),
                None => once!(
                    handle = format_args!("{h:#x}"),
                    "render target: no recorded view"
                ),
            }
        }
        self.depth_view = depth_view;
        if self
            .depth_view
            .is_some_and(|record| crate::resource::depth_and_unordered(record.resource))
        {
            crate::resource::DEPTH_UNORDERED[1].fetch_add(1, Ordering::Relaxed);
        }
        self.targets_viewed(list);
        REC_PARTS[3].fetch_add(rec_tsc().wrapping_sub(t0), Ordering::Relaxed);
    }

    /// The targets the title set last, set on `list`: host views of the
    /// views its handles named then.
    fn targets_viewed(&mut self, list: &HostList) {
        let Some(host) = crate::host::host() else {
            return;
        };
        #[cfg(feature = "diagnostics")]
        CELLS_READ.with(|c| c.set((0, 0, 0)));
        self.targets_noted = None;
        self.targets.clear();
        let mut rtvs = std::mem::take(&mut self.scratch.rtvs);
        rtvs.clear();
        for record in &self.target_views {
            let Some(texture) = crate::resource::host_resource(record.resource) else {
                // A typed null view (or a target without a host copy) still
                // takes its slot: left out, the next live target would move
                // into it and the pixel shader's outputs reach the wrong
                // targets.
                // shortcut: a view without a description or a format has no
                // null view to stand for it and is left out, as before.
                let null = record
                    .desc()
                    .filter(|d| d.Format.0 != 0 && d.ViewDimension.0 != 0);
                if let Some(desc) = null {
                    rtvs.push(host.rtv(rtvs.len() as u32, None, Some(&desc)));
                }
                continue;
            };
            self.targets.push(record.resource as usize);
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(record.resource);
            rtvs.push(host.rtv(rtvs.len() as u32, Some(texture), record.desc().as_ref()));
        }
        self.depth = 0;
        self.depth_state = DEPTH_WRITE;
        let dsv = self.depth_view.and_then(|record| {
            let texture = crate::resource::host_resource(record.resource)?;
            self.depth = record.resource as usize;
            self.depth_state = depth_state(texture, record.depth_desc().as_ref());
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(record.resource);
            Some(host.dsv(texture, record.depth_desc().as_ref()))
        });
        if self.target_views.len() == 6 && crate::anr::requested() == crate::anr::abi::RR {
            crate::anr::guides::targets(&self.target_views, self.depth);
        }
        self.targets_key = self
            .targets
            .iter()
            .fold(self.depth as u64, |key, &t| key.rotate_left(17) ^ t as u64)
            << 2
            | 2;
        // SAFETY: an open list; the views were just made.
        unsafe {
            list.list.OMSetRenderTargets(
                rtvs.len() as u32,
                (!rtvs.is_empty()).then_some(rtvs.as_ptr()),
                false,
                dsv.as_ref().map(std::ptr::from_ref),
            )
        };
        self.scratch.rtvs = rtvs;
    }

    /// The bound targets for a zone's name (`crate::cardzones`): the size
    /// of the first one's texture (the depth texture's with none), and how
    /// many there are.
    fn targets_name(&self) -> std::borrow::Cow<'static, str> {
        let first = self
            .targets
            .first()
            .copied()
            .or((self.depth != 0).then_some(self.depth));
        let Some(texture) =
            first.and_then(|t| crate::resource::host_resource(t as crate::object::This))
        else {
            return "draws, no target".into();
        };
        // SAFETY: a live host texture.
        let desc = unsafe { texture.GetDesc() };
        let depth = if self.depth != 0 { " and depth" } else { "" };
        match self.targets.len() {
            0 => format!("draws {}x{}, depth only", desc.Width, desc.Height).into(),
            1 => format!("draws {}x{}, 1 target{depth}", desc.Width, desc.Height).into(),
            n => format!("draws {}x{}, {n} targets{depth}", desc.Width, desc.Height).into(),
        }
    }

    /// Viewports, scissors, the blend factor and the stencil reference: set
    /// on the host list at once, and kept for [`State::replay`].
    pub(crate) fn set_viewports(&mut self, list: &HostList, viewports: &[D3D12_VIEWPORT]) {
        if !self.viewports.is_empty() && self.viewports.as_slice() == viewports {
            return;
        }
        self.viewports.clear();
        self.viewports.extend_from_slice(viewports);
        crate::draw::viewports(list, viewports);
    }

    pub(crate) fn set_scissors(&mut self, list: &HostList, rects: &[RECT]) {
        if !self.scissors.is_empty() && self.scissors.as_slice() == rects {
            return;
        }
        self.scissors.clear();
        self.scissors.extend_from_slice(rects);
        crate::draw::scissors(list, rects);
    }

    pub(crate) fn set_blend_factor(&mut self, list: &HostList, factor: Option<&[f32; 4]>) {
        let next = factor.copied();
        if self.blend.is_some() && self.blend == next {
            return;
        }
        self.blend = next;
        crate::draw::blend_factor(list, factor);
    }

    pub(crate) fn set_stencil_ref(&mut self, list: &HostList, reference: u32) {
        if self.stencil == Some(reference) {
            return;
        }
        self.stencil = Some(reference);
        crate::draw::stencil_ref(list, reference);
    }

    pub(crate) fn set_depth_bounds(&mut self, list: &HostList, min: f32, max: f32) {
        if self.depth_bounds == Some([min, max]) {
            return;
        }
        self.depth_bounds = Some([min, max]);
        crate::draw::depth_bounds(list, min, max);
    }

    /// Work of the layer's recorded on the host list set its own compute root signature and
    /// pipeline (`crate::rt`): the next dispatch sets the title's again.
    pub(crate) fn host_compute_lost(&mut self) {
        self.host_pipeline = 0;
        self.host_depth_bias = None;
        self.host_roots[1] = 0;
    }

    /// `list` is a new host list that continues the title's list (it was
    /// cut at a wait for a memory value, `crate::list::cut`): a new host
    /// list has nothing set, so what the title set so far is set again.
    /// The pipeline, the root signatures and the heaps are set by the next
    /// draw or dispatch (`bind`, which is told here that the host list has
    /// none); root arguments, vertex and index buffers are set by every
    /// draw anyway. The dynamic descriptor slots and the lists that name
    /// them stay: the parts before the cut have not run yet, and they are
    /// given back when the title's list has run or is reset.
    pub(crate) fn replay(&mut self, list: &HostList) {
        crate::cardzones::own(list, crate::cardzones::START);
        self.part += 1;
        for block in &mut self.upload_blocks {
            block.copy = None;
        }
        self.set_again(list);
    }

    /// Something not of ours recorded into `list` and left it in a state of
    /// its own (NGX, `crate::dlss`): as for a new list ([`Self::replay`]),
    /// the next draw or dispatch sets the heaps, root signatures and
    /// pipeline, and the fixed-function state the title set is set again.
    pub(crate) fn after_foreign(&mut self, list: &HostList) {
        self.reflection = None;
        self.set_again(list);
    }

    /// The host list has none of the state the title set: the pipeline, root
    /// signatures and heaps are set by the next bind, the rest here.
    fn set_again(&mut self, list: &HostList) {
        self.host_pipeline = 0;
        self.host_depth_bias = None;
        self.host_roots = [0; 2];
        self.host_heaps = [0; 2];
        self.input_vertex = None;
        self.input_index = None;
        // A compute list (`crate::queues::hw_compute`) takes none of the
        // graphics state: the title records no draw on it.
        if list.kind == crate::allocators::COMPUTE {
            return;
        }
        if self.topology_set {
            self.topology_set = false;
            self.set_topology(list, self.topology);
        }
        if self.targets_set {
            self.targets_viewed(list);
        } else {
            // The title set none: none of ours stays set (the depth target
            // of the pass that draws a twin into its depth plane).
            // SAFETY: an open list.
            unsafe { list.list.OMSetRenderTargets(0, None, false, None) };
        }
        if !self.viewports.is_empty() {
            crate::draw::viewports(list, &self.viewports);
        }
        if !self.scissors.is_empty() {
            let rects = std::mem::take(&mut self.scissors);
            self.set_scissors(list, &rects);
        }
        if let Some(factor) = self.blend {
            crate::draw::blend_factor(list, Some(&factor));
        }
        if let Some(reference) = self.stencil {
            crate::draw::stencil_ref(list, reference);
        }
        if let Some([min, max]) = self.depth_bounds {
            crate::draw::depth_bounds(list, min, max);
        }
    }

    /// The user-data value of a root argument, as translated shaders read
    /// it: a table's byte offset in its heap, a constant's value.
    fn user_value(&self, compute: bool, slot: u8, root: RootType, dword: u32) -> u32 {
        match (self.roots_ref(compute).get(usize::from(slot)), root) {
            (Some(Root::Table(handle)), RootType::Table) => match self.heap_of(*handle) {
                Some(heap) => (handle - heap.start) as u32,
                None => {
                    once!(
                        handle = format_args!("{handle:#x}"),
                        "descriptor table: outside the bound heaps, read as 0"
                    );
                    0
                }
            },
            (Some(Root::Constants(c)), RootType::Constants) => {
                c.get(dword as usize).copied().unwrap_or(0)
            }
            // The host's own ([`Self::host_word`]): no root argument.
            (_, RootType::Other(_)) => 0,
            _ => {
                once!(
                    slot,
                    ?root,
                    "root argument: a shader reads one the title did not set, it reads 0"
                );
                0
            }
        }
    }

    /// The title address of the ray-tracing structure the view at dword `dword` of the
    /// descriptor table of root parameter `slot` names (`crate::bvh::structure_view`).
    fn structure_view_address(&self, compute: bool, slot: u8, dword: u32) -> Option<u64> {
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
            return None;
        };
        crate::descriptor::view(table + u64::from(dword) * 4)
            .as_ref()
            .and_then(crate::bvh::structure_view)
    }

    /// A user-data dword the host computes for a translated shader
    /// (`jaxe_shader::emit::USER_MEMORY_BASE`, `USER_VIEW_ADDRESS`).
    fn host_word(
        &self,
        compute: bool,
        kind: u32,
        slot: u8,
        dword: u32,
        memory: Option<&crate::memory::Ready>,
    ) -> u32 {
        use jaxe_shader::emit::{
            USER_GROUP_BASE, USER_MEMORY_BASE, USER_QUAD_MASK, USER_VIEW_ADDRESS, USER_VIEW_BIAS,
        };
        if kind == crate::corona::FOCUS_WORD {
            return crate::corona::bloom_reduction();
        }
        if kind == crate::sampler::ROAD_WORD {
            return (self.heaps[1] != 0)
                .then(|| crate::descriptor::heap(self.heaps[1] as This))
                .and_then(|heap| heap.host())
                .and_then(|h| crate::sampler::road_slot(h.count()))
                .unwrap_or(0);
        }
        // Set between the parts of a large dispatch (`group_base`).
        if kind == USER_GROUP_BASE {
            return 0;
        }
        // The pixels of the quad the draw enables ([`State::quad_pipeline`]).
        if kind == USER_QUAD_MASK {
            return self.quad_bits;
        }
        if kind == USER_MEMORY_BASE {
            return memory.map_or(0, |m| m.base);
        }
        if kind == USER_VIEW_BIAS {
            // ([`view_bias`]; a bind takes it with the list's memo,
            // `State::bind`.)
            return view_bias(self.roots_ref(compute), &self.upload_blocks, slot, |a| {
                crate::shadow::find(a, 1)
            });
        }
        if kind.wrapping_sub(jaxe_shader::emit::sites::USER_RTAS)
            < u32::from(jaxe_shader::emit::sites::RTAS_VIEWS)
        {
            // The host structure view a ray query traces (`bind` binds it); the shader
            // does not read the dword.
            return 0;
        }
        if kind != USER_VIEW_ADDRESS && kind != USER_VIEW_ADDRESS + 1 {
            once!(
                kind,
                "host value: a shader reads one this build does not know, it reads 0"
            );
            return 0;
        }
        // The title address of the buffer view at that dword of the table,
        // or of the ray-tracing structure a view names (the passes that walk
        // structures read the view's address dwords as numbers).
        let view = match self.roots_ref(compute).get(usize::from(slot)) {
            Some(&Root::Table(table)) => crate::descriptor::view(table + u64::from(dword) * 4),
            _ => None,
        };
        let address = view
            .as_ref()
            .and_then(|view| {
                crate::descriptor::host::buffer_range(view)
                    .map(|range| range.0)
                    .or_else(|| crate::bvh::structure_view(view))
            })
            .unwrap_or(0);
        if address == 0 {
            once!(slot, dword, view = ?view, "buffer view address: a shader takes it of a view that is not there, it reads 0");
        }
        if kind == USER_VIEW_ADDRESS {
            address as u32
        } else {
            (address >> 32) as u32
        }
    }

    /// For a shader that reads title memory by address
    /// ([`crate::memory`]): its directory, fault notes and view slots,
    /// with the pages of the root views the list has set made ready.
    fn memory_ready(
        &mut self,
        list: &HostList,
        compute: bool,
        writes: bool,
    ) -> Option<crate::memory::Ready> {
        let heap = match self.heaps[0] {
            0 => None,
            h => crate::descriptor::heap(h as This).host(),
        }?;
        let mut addresses = std::mem::take(&mut self.scratch.addresses);
        let mut constants = std::mem::take(&mut self.scratch.constants);
        addresses.clear();
        constants.clear();
        for root in self.roots_ref(compute) {
            match root {
                Root::View(address, _) => addresses.push(*address),
                Root::Constants(values) => constants.extend_from_slice(values),
                _ => {}
            }
        }
        let ready = crate::memory::ready(list, heap, &addresses, &constants, writes);
        self.scratch.addresses = addresses;
        self.scratch.constants = constants;
        ready
    }

    /// The bound heap holding `handle`.
    fn heap_of(&self, handle: u64) -> Option<&'static crate::descriptor::Heap> {
        self.heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| h.index(handle).is_some())
    }

    /// Brings the host list up to date for a draw; false if the draw cannot
    /// run on the host.
    fn prepare(&mut self, list: &HostList, indexed: bool) -> Result<(), Miss> {
        self.prepare_for(list, indexed, None).map(|_| ())
    }

    /// Returns whether a mesh barrier was recorded for this specific call.
    /// The selected quad pipeline may have different replacement shaders.
    fn prepare_for(
        &mut self,
        list: &HostList,
        indexed: bool,
        mesh_call: Option<(crate::barriers::MeshCall, &mut Option<crate::host::intel::PendingMesh>)>,
    ) -> Result<bool, Miss> {
        let (call, pending) = mesh_call.unzip();
        let mesh = call.is_some();
        if crate::perf_flags::stage_barriers() {
            list.stages.shader(false);
        }
        self.reflection = None;
        if crate::pipeline::is_skipped(self.pipeline as This) {
            return Err(Miss::Skipped);
        }
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return Err(crate::pipeline::missing_cause(self.pipeline as This));
        };
        if p.compute || p.mesh != mesh {
            once!(
                mesh,
                "draw: a draw or mesh dispatch with another kind of pipeline is dropped"
            );
            return Err(Miss::Kind);
        }
        if p.mesh_emu.is_some() {
            // Published since the caller chose the native path (`mesh_runs_as_compute`): its
            // graphics half has no mesh stage. The next draw takes the compute path.
            return Err(Miss::Pending);
        }
        if p.rects && self.topology != RECTANGLES {
            // Its geometry stage would turn each triangle into a rectangle.
            once!("rectangle pipeline: drawn with another topology");
        }
        let p = self.quad_pipeline(p);
        let tb = rec_tsc();
        let bound = self.bind_pass::<false>(list, p, false, pending);
        REC_PARTS[0].fetch_add(rec_tsc().wrapping_sub(tb), Ordering::Relaxed);
        if !bound {
            return Err(Miss::Bind);
        }
        let ti = rec_tsc();
        if !self.input_buffers(list, p.slots, indexed) {
            REC_PARTS[2].fetch_add(rec_tsc().wrapping_sub(ti), Ordering::Relaxed);
            return Err(Miss::Input);
        }
        self.targets_used(list);
        if self.depth != 0 && self.depth_state != DEPTH_READ && self.targets.is_empty() {
            list.local_shadow.drawn(list, self.depth, p);
        }
        // Shared by direct and indirect mesh calls, before their DRED markers.
        let ordered = call.is_some_and(|call| p.mesh_order.record(list, call, &p.name));
        REC_PARTS[2].fetch_add(rec_tsc().wrapping_sub(ti), Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        {
            use std::hash::{Hash, Hasher};
            let mut key = std::collections::hash_map::DefaultHasher::new();
            (&self.target_handles, self.depth_handle).hash(&mut key);
            crate::barriers::drawn(list, key.finish());
        }
        Ok(ordered)
    }

    /// The vertex buffers the pipeline's input layout reads (`slots`) and,
    /// for an indexed draw, the index buffer, on the host list, each brought
    /// up to date when the list is submitted. Recorded where the title set
    /// them anew or what a recording rests on moved ([`InputKey`]); a draw
    /// that finds both as recorded notes its use of the copies and records
    /// nothing. False if the index buffer has no host copy (the draw is
    /// dropped).
    fn input_buffers(&mut self, list: &HostList, slots: u32, indexed: bool) -> bool {
        let l = &list.list;
        // Before the finds: a change they do not see moves the count after.
        let at = (
            list.refresh_key(),
            crate::descriptor::stage::seq(),
            crate::frame::current(),
        );
        let vertex_key = (at.0, at.1, at.2, slots);
        let index_key = (at.0, at.1, at.2, 0);
        let vertex_stands = self.input_vertex == Some(vertex_key);
        let index_stands = !indexed || self.input_index == Some(index_key);
        // What stands: its copies' use noted.
        for (index, shadow, address, len) in &self.input_copies {
            let (stands, who) = if *index {
                (indexed && index_stands, Who::Index)
            } else {
                (vertex_stands, Who::Vertex)
            };
            if stands {
                shadow.used_by(list, *address, *len, Ask::sized(who, *len));
            }
        }
        #[cfg(feature = "diagnostics")]
        INPUT_SETS[usize::from(vertex_stands && index_stands)].fetch_add(1, Ordering::Relaxed);
        if !vertex_stands {
            self.input_vertex = None;
            self.input_copies.retain(|c| c.0);
            // Whether every slot the layout reads got its host copy (one
            // without is asked again by the next draw).
            let mut whole = true;
            let mut views = [D3D12_VERTEX_BUFFER_VIEW::default(); 32];
            let mut count = 0;
            for (slot, (view, &v)) in views.iter_mut().zip(&self.vertex).enumerate() {
                if slots & 1 << slot == 0 {
                    continue;
                }
                count = slot + 1;
                if v.address == 0 || v.size == 0 {
                    continue;
                }
                let Some(shadow) = self.memo.find(v.address, u64::from(v.size), Asker::Vertex)
                else {
                    whole = false;
                    continue;
                };
                self.memo.refresh(
                    list,
                    &shadow,
                    v.address,
                    u64::from(v.size),
                    Ask::sized(Who::Vertex, u64::from(v.size)),
                );
                *view = D3D12_VERTEX_BUFFER_VIEW {
                    BufferLocation: shadow.gpu(v.address),
                    SizeInBytes: v.size,
                    StrideInBytes: v.stride,
                };
                self.input_copies
                    .push((false, shadow, v.address, u64::from(v.size)));
            }
            // SAFETY: an open list; the views name live host buffers.
            unsafe {
                if count > 0 {
                    l.IASetVertexBuffers(0, Some(&views[..count]));
                }
            }
            if whole {
                self.input_vertex = Some(vertex_key);
            }
        }
        if !index_stands {
            self.input_index = None;
            self.input_copies.retain(|c| !c.0);
            let v = self.index;
            let Some(shadow) = self.memo.find(v.address, u64::from(v.size), Asker::Index) else {
                return false;
            };
            self.memo.refresh(
                list,
                &shadow,
                v.address,
                u64::from(v.size),
                Ask::sized(Who::Index, u64::from(v.size)),
            );
            let view = D3D12_INDEX_BUFFER_VIEW {
                BufferLocation: shadow.gpu(v.address),
                SizeInBytes: v.size,
                Format: DXGI_FORMAT(v.format as i32),
            };
            // SAFETY: an open list; the view names a live host buffer.
            unsafe { l.IASetIndexBuffer(Some(&view)) };
            self.input_copies
                .push((true, shadow, v.address, u64::from(v.size)));
            self.input_index = Some(index_key);
        }
        true
    }

    /// The render targets and the depth texture noted as the draw uses
    /// them (`HostList::uses`: the title's barriers have them in the
    /// layouts it needs), unless the list's last uses are as the last note
    /// of these targets left them.
    fn targets_used(&mut self, list: &HostList) {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        const RENDER_TARGET: u32 = 0x4;
        let depth_state = if self.depth == 0 { 0 } else { self.depth_state };
        if self.targets_noted == Some((list.uses_key(), depth_state)) {
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::TARGETS_SKIPPED, 1);
                self.check_targets(list, RENDER_TARGET, depth_state);
            }
            return;
        }
        for &t in &self.targets {
            crate::list::uses(list, t as This, RENDER_TARGET);
        }
        if self.depth != 0 {
            crate::list::uses(list, self.depth as This, depth_state);
        }
        self.targets_noted = Some((list.uses_key(), depth_state));
        #[cfg(feature = "diagnostics")]
        drawstat::add(drawstat::TARGETS_NOTED, 1);
    }

    /// Diagnostics builds, at skipped notes: each target and the
    /// depth texture looked up in the list's last uses; one whose last use
    /// is another than the draw's counted, the first 16 said.
    #[cfg(feature = "diagnostics")]
    fn check_targets(&self, list: &HostList, target_state: u32, depth_state: u32) {
        use crate::descriptor::host::drawstat;
        let wanted = self
            .targets
            .iter()
            .map(|&t| (t, target_state))
            .chain((self.depth != 0).then_some((self.depth, depth_state)));
        for (t, state) in wanted {
            let Some(copy) = crate::resource::host_copy_made(t as This) else {
                continue;
            };
            drawstat::add(drawstat::TARGETS_COMPARED, 1);
            let want = crate::host::use_class(crate::host::legal_for(copy.flags(), state));
            let found = list.last_use(&copy);
            if found == Some(want) {
                continue;
            }
            drawstat::add(drawstat::TARGETS_DIFFERENT, 1);
            static SAID: AtomicU64 = AtomicU64::new(0);
            if SAID.fetch_add(1, Ordering::Relaxed) < 16 {
                tracing::warn!(
                    texture = format_args!("{t:#x}"),
                    wanted = format_args!("{want:#x}"),
                    found = ?found,
                    key = ?list.uses_key(),
                    "bind path check: a draw skipped the note of its targets with a target last used otherwise (the \
                     first 16 are said)"
                );
            }
        }
    }

    /// A descriptor a shader reads through a table: its host slot made if
    /// it changed, constant data copied, textures made readable.
    /// What draws and dispatches share: heaps, our root signature, the
    /// pipeline, and per stage the user data, root views and the
    /// descriptors its tables hold.
    /// False if the draw or dispatch must not run: a root SRV it reads
    /// could not be given a view.
    pub(crate) fn bind(&mut self, list: &HostList, p: &HostPipeline, compute: bool) -> bool {
        self.bind_pass::<false>(list, p, compute, None)
    }

    // Emulated mesh reads the game's graphics roots and binds them to a compute PSO.
    fn bind_pass<const MESH_CS: bool>(
        &mut self,
        list: &HostList,
        p: &HostPipeline,
        compute: bool,
        deferred: Option<&mut Option<crate::host::intel::PendingMesh>>,
    ) -> bool {
        let host_compute = compute || MESH_CS;
        let (root_sig, pso, stages) = if MESH_CS {
            let emu = p.mesh_emu.as_ref().expect("emulated mesh");
            (
                &emu.cs_root,
                &emu.cs_pso,
                std::slice::from_ref(&emu.cs_stage),
            )
        } else {
            (&p.root, &p.pso, p.stages.as_slice())
        };
        let now_tsc = rec_tsc();
        let mut _bind_guard = TscAdd(&DRAW_PARTS[3], now_tsc);
        let t_hdr = now_tsc;
        let _zone = jaxe_tracy::zone_fine!("draw: bind (pipeline, roots, tables)");
        // The pass that gave a depth plane what shaders wrote to its twin
        // (`HostList::twin_out`) left the list with state of its own.
        if list.pass_state_left() {
            self.set_again(list);
        }
        if compute || crate::cardzones::draws_by_pipeline() {
            crate::cardzones::mark(list, p.pso.as_raw() as u64, || {
                crate::cardzones::pipeline(p)
            });
        } else {
            crate::cardzones::mark(list, self.targets_key | 2, || self.targets_name());
        }
        let l = &list.list;
        CAST_USE.with_borrow_mut(CastUse::clear);
        #[cfg(feature = "diagnostics")]
        self.watch_picks(p, compute);
        // Heaps first: a root signature with directly indexed heaps must be
        // set after them.
        if self.host_heaps != self.heaps {
            let mut heaps = [None, None];
            let mut count = 0usize;
            for &h in &self.heaps {
                if h != 0
                    && let Some(host) = crate::descriptor::heap(h as This).host()
                {
                    let raw = host.heap.as_raw() as usize;
                    if self.kept_list != list.id() {
                        self.kept_list = list.id();
                        self.kept_ptrs.clear();
                    }
                    if self.kept_ptrs.insert(raw) {
                        list.keep(&host.heap);
                    }
                    heaps[count] = Some(host.heap.clone());
                    count += 1;
                }
            }
            // SAFETY: an open list and shader-visible heaps.
            unsafe { l.SetDescriptorHeaps(&heaps[..count]) };
            self.host_heaps = self.heaps;
            self.host_roots = [0; 2];
        }
        let root = root_sig.as_raw() as usize;
        if self.host_roots[usize::from(host_compute)] != root {
            // SAFETY: an open list and a live root signature.
            unsafe {
                if host_compute {
                    l.SetComputeRootSignature(root_sig);
                } else {
                    l.SetGraphicsRootSignature(root_sig);
                }
            }
            self.host_roots[usize::from(host_compute)] = root;
            self.sent.begin(host_compute);
        }
        // The title can change its blend factor without changing the pipeline.
        if !host_compute
            && let Some(factor) = self.corona.factor(p.corona, self.blend)
        {
            crate::draw::blend_factor(list, Some(&factor));
        }
        // By host object: a title pipeline released and another made at its
        // address is another host pipeline (the list keeps the old one).
        let active = if MESH_CS {
            pso
        } else if let Some(wire) = inspection_state(p.wire.as_ref(), crate::frame_work::wire) {
            crate::frame_work::note(crate::frame_work::Wire);
            wire
        } else {
            pso
        };
        let changed_pipeline = self.host_pipeline != active.as_raw() as usize;
        if changed_pipeline {
            if let Some(slot) = deferred
                && let Some(pending) = crate::host::intel::PendingMesh::new(active, p.depth_bias)
            {
                *slot = Some(pending);
                // The scoped binding leaves a different PSO on the list.
                self.host_pipeline = 0;
                self.host_depth_bias = None;
            } else {
                // SAFETY: an open list and a live pipeline.
                unsafe { l.SetPipelineState(active) };
                self.host_pipeline = active.as_raw() as usize;
            }
            // The title may release the pipeline before it submits the list.
            if self.kept_list != list.id() {
                self.kept_list = list.id();
                self.kept_ptrs.clear();
            }
            let new_pso = self.kept_ptrs.insert(active.as_raw() as usize);
            let new_root = self.kept_ptrs.insert(root);
            if crate::host::draw_fast() && new_pso && new_root {
                list.keep_pair(active, root_sig);
                list.used_pipeline(&p.name);
            } else {
                if new_pso {
                    list.keep(active);
                    list.used_pipeline(&p.name);
                }
                if new_root {
                    list.keep(root_sig);
                }
            }
        }
        // Binding a PSO resets its bias; two title variants can also share the bound PSO.
        if let Some(bias) = p.depth_bias
            && self.host_pipeline != 0
            && (changed_pipeline || self.host_depth_bias != Some(bias))
            && let Some(list9) = list.list9.as_ref()
        {
            // SAFETY: the bound PSO was created with dynamic depth bias on this device.
            unsafe { list9.RSSetDepthBias(bias[0], bias[1], bias[2]) };
            self.host_depth_bias = Some(bias);
        }
        SC_STATS[0].fetch_add(rec_tsc().wrapping_sub(t_hdr), Ordering::Relaxed);
        for stage in stages {
            let t = stage.translated();
            let plan = &stage.plan;
            // Diagnostics, with the fed heap's check: what the stage's roots
            // and tables ask of the fed heap is this program's.
            #[cfg(feature = "diagnostics")]
            let _fed = crate::heapfeed::Binding::stage(stage.shader.stage, &stage.shader.hash);
            #[cfg(feature = "diagnostics")]
            if plan.memory || plan.structures {
                crate::bvh::walker_bound(&stage.shader.hash);
            }
            if stage.walks_listed && (plan.memory || !jaxe_shader::emit::ray_misses()) {
                crate::rt::walks_bound(&stage.shader.hash);
            }
            // Structures it picks from the view heap: kept for the list, or the dispatch is
            // dropped before the host side is ready.
            if stage.heap_structures
                && (crate::frame_work::PAUSE_RAYS.load(std::sync::atomic::Ordering::Relaxed)
                    || !crate::rt::heap_structures(list, &stage.shader.hash))
            {
                return false;
            }
            // A program that reads title memory by address and traces no host structure walks
            // the console's structures, which nothing builds.
            if plan.memory && !plan.structures && !crate::rt::walks_unbuilt(&stage.shader.hash) {
                return false;
            }
            STORES.set(t.stores);
            #[cfg(feature = "diagnostics")]
            crate::nullviews::begin();
            // A stage that reads a view descriptor through a table reads
            // its view tables through lists (`t<SLOT_TABLES>`).
            let mut made = std::mem::take(&mut self.scratch.made);
            made.clear();
            let list_view = if plan.lists {
                let t_tl = rec_tsc();
                let got = self.table_lists(list, t, plan, compute, &mut made);
                _bind_guard.1 = _bind_guard.1.wrapping_add(rec_tsc().wrapping_sub(t_tl));
                match got {
                    Some(view) => Some(view),
                    None => {
                        made.clear();
                        made.push((0, u32::MAX));
                        None
                    }
                }
            } else {
                #[cfg(feature = "diagnostics")]
                if !plan.table_used.is_empty() {
                    crate::descriptor::host::drawstat::add(
                        crate::descriptor::host::drawstat::LIST_NONE,
                        1,
                    );
                }
                {
                    let _samp = TscAdd(&SC_STATS[3], rec_tsc());
                    self.sampler_tables(list, &plan.table_used, compute);
                }
                None
            };
            #[cfg(feature = "diagnostics")]
            crate::nullviews::end(stage.shader.stage, &stage.shader.hash);
            STORES.set(true);
            if made.iter().any(|m| m.1 == u32::MAX) {
                once!(
                    "draw: dropped, its tables' lists could not be made (a table nothing described, no scratch memory or \
                     no free slot)"
                );
                return false;
            }
            // What the shader stores through root views and raw addresses is
            // copied back into title memory afterwards.
            let writes = t.stores;
            // Title memory by address: what the shader finds it by.
            let memory = if plan.memory {
                // A shader that stores only through its views declares no copy of title memory
                // by address written (every one was, each list: GBs a frame compared on the
                // CPU).
                let writes = writes && t.stores_by_address;
                let Some(ready) = self.memory_ready(list, compute, writes) else {
                    once!(
                        "draw: dropped, its shader reads title memory by address and no view heap holds its views"
                    );
                    return false;
                };
                Some(ready)
            } else {
                None
            };
            if let Some((param, dwords)) = stage.user_data {
                let _user = TscAdd(&SC_STATS[1], rec_tsc());
                let dlen = dwords as usize;
                let mut stack_vals = [0u32; 32];
                let mut heap_vals = if dlen > 32 {
                    let mut v = std::mem::take(&mut self.scratch.values);
                    v.clear();
                    v.resize(dlen, 0);
                    Some(v)
                } else {
                    None
                };
                let values: &mut [u32] = match heap_vals.as_mut() {
                    Some(v) => v.as_mut_slice(),
                    None => &mut stack_vals[..dlen],
                };
                for u in &t.host.user_data {
                    if u.root == RootType::Other(jaxe_shader::emit::USER_VIEW_BIAS) {
                        let roots = if compute {
                            &self.compute
                        } else {
                            &self.graphics
                        };
                        values[u.index as usize] = view_bias_memo(
                            roots,
                            &self.upload_blocks,
                            self.upload_min,
                            self.upload_max,
                            u.slot,
                            &mut self.memo,
                        );
                        continue;
                    }
                    if let RootType::Other(kind) = u.root {
                        values[u.index as usize] =
                            self.host_word(compute, kind, u.slot, u.dword, memory.as_ref());
                        continue;
                    }
                    let listed = made
                        .iter()
                        .find(|m| m.0 == u.slot && u.root == RootType::Table);
                    values[u.index as usize] = match listed {
                        Some(&(_, offset)) => offset,
                        None => self.user_value(compute, u.slot, u.root, u.dword),
                    };
                }
                // SAFETY: an open list; `values` covers the parameter.
                unsafe { self.sent.constants(list, host_compute, param, values) };
                if let Some(v) = heap_vals {
                    self.scratch.values = v;
                }
            }
            self.scratch.made = made;
            let _roots = TscAdd(&SC_STATS[2], rec_tsc());
            #[cfg(not(feature = "diagnostics"))]
            self.root_cache.sync((
                list.id(),
                list.refresh_key(),
                crate::descriptor::stage::seq(),
                crate::frame::current(),
                self.upload_blocks.len(),
            ));
            // The instance arrays of the top levels bound to the structure views (`crate::rt`).
            let mut arrays = [None; jaxe_shader::emit::sites::RTAS_VIEWS as usize];
            let done = self.bind_cached(list, compute, host_compute, &stage.native_reads);
            let cbvs = stage.root_cbvs.len();
            for (views, srv) in [
                (&stage.root_cbvs[done.min(cbvs)..], false),
                (&stage.root_srvs[done.saturating_sub(cbvs)..], true),
            ] {
                for &(slot, param) in views {
                    if srv && slot == jaxe_shader::emit::SLOT_MEMORY {
                        // Ours: the directory of title memory by address.
                        if let Some(m) = &memory {
                            // SAFETY: an open list; the directory lives as
                            // long as the process and the list holds it.
                            unsafe {
                                self.sent
                                    .set(list, host_compute, param, Arg::Srv, m.directory)
                            };
                        }
                        continue;
                    }
                    if srv && jaxe_shader::emit::sites::is_rtas_slot(slot) {
                        // Ours: the host top level of the structure view the shader's
                        // query traces (`crate::rt`).
                        let k = u32::from(slot - jaxe_shader::emit::sites::SLOT_RTAS);
                        let title = plan.structure_user[k as usize].and_then(|(slot, dword)| {
                            self.structure_view_address(compute, slot, dword)
                        });
                        let Some((gpu, array)) =
                            crate::rt::structure(list, title, &stage.shader.hash, k)
                        else {
                            return false;
                        };
                        // (its instance array, from the same look-up, for `u<SLOT_INSTANCES + k>`)
                        arrays[k as usize] = Some(array);
                        // SAFETY: an open list; the structure lives while the list holds it.
                        unsafe { self.sent.set(list, host_compute, param, Arg::Srv, gpu) };
                        continue;
                    }
                    if srv && slot == jaxe_shader::emit::SLOT_TABLES {
                        // Ours: the stage's table lists, a one-view table of
                        // the scratch chunk that holds them.
                        if let Some(handle) = list_view {
                            // SAFETY: an open list; the slot is in the bound
                            // view heap and the list holds the chunk.
                            unsafe {
                                self.sent
                                    .set(list, host_compute, param, Arg::Table, handle.ptr)
                            };
                        }
                        continue;
                    }
                    if srv && slot == jaxe_shader::emit::SLOT_STRIDES {
                        // Ours, not the title's: the shader picks buffers
                        // from the view heap by an index it computes.
                        match self.heap_buffers(list) {
                            // SAFETY: an open list; the table lives as long
                            // as the heap the list holds.
                            Some(gpu) => unsafe {
                                self.sent.set(list, host_compute, param, Arg::Srv, gpu)
                            },
                            None => {
                                once!("view heap: a shader picks buffers from one that is not set")
                            }
                        }
                        continue;
                    }
                    if srv && slot == jaxe_shader::emit::SLOT_SHIFTS {
                        // Ours, not the title's: the bytes each raw buffer
                        // view of the bound view heap begins before the
                        // title's view, which the shader adds to its offsets.
                        match self.view_shifts(list) {
                            // SAFETY: an open list; the list holds the table.
                            Some(gpu) => unsafe {
                                self.sent.set(list, host_compute, param, Arg::Srv, gpu)
                            },
                            None => once!(
                                "view heap: a shader reads buffers through one that is not set"
                            ),
                        }
                        continue;
                    }
                    let Some(&Root::View(address, size)) =
                        self.roots_ref(compute).get(usize::from(slot))
                    else {
                        once!(slot, "root view: a shader reads one the title did not set");
                        // A root view left unset is undefined: zeros.
                        if srv {
                            let Some(z) = crate::shadow::zeros() else {
                                return false;
                            };
                            // SAFETY: an open list; zeros buffer lives for process.
                            unsafe { self.sent.set(list, host_compute, param, Arg::Srv, z) };
                        }
                        continue;
                    };
                    if srv {
                        let biased = plan.biased(slot);
                        let kind = 1 + usize::from(biased);
                        #[cfg(not(feature = "diagnostics"))]
                        if let Some(resolved) =
                            self.root_cache.get(compute, slot, kind, address, size)
                        {
                            unsafe { self.sent.set(list, host_compute, param, Arg::Srv, resolved) };
                            continue;
                        }
                        #[cfg(feature = "diagnostics")]
                        crate::nullviews::clear();
                        // The shader adds the bytes a raw view begins early by.
                        let (gpu, cacheable) = self.root_srv_cacheable(list, address, size, biased);
                        let Some(resolved) = gpu.or_else(crate::shadow::zeros) else {
                            return false;
                        };
                        #[cfg(not(feature = "diagnostics"))]
                        if cacheable {
                            self.root_cache
                                .put(compute, slot, kind, address, size, resolved);
                        }
                        #[cfg(feature = "diagnostics")]
                        let _ = cacheable;
                        // SAFETY: an open list; resolved lives for list or process.
                        unsafe { self.sent.set(list, host_compute, param, Arg::Srv, resolved) };
                        #[cfg(feature = "diagnostics")]
                        crate::nullviews::root_made(stage.shader.stage, &stage.shader.hash);
                        continue;
                    }
                    #[cfg(not(feature = "diagnostics"))]
                    if let Some(gpu) = self.root_cache.get(compute, slot, 0, address, size) {
                        unsafe { self.sent.set(list, host_compute, param, Arg::Cbv, gpu) };
                        continue;
                    }
                    // A constant buffer view inside a block the list handed
                    // out: the block's bytes (on 256 bytes of it only).
                    let block = self
                        .upload_view(list, address)
                        .map(|(_, gpu, _)| gpu)
                        .filter(|gpu| gpu % 256 == 0);
                    let (gpu, cacheable) = if let Some(gpu) = block {
                        (Some(gpu), true)
                    } else {
                        let (gpu, _copied, cacheable) =
                            root_view_fast(list, &mut self.memo, address, size);
                        (gpu, cacheable)
                    };
                    let Some(gpu) = gpu else {
                        continue;
                    };
                    #[cfg(not(feature = "diagnostics"))]
                    if cacheable {
                        self.root_cache.put(compute, slot, 0, address, size, gpu);
                    }
                    #[cfg(feature = "diagnostics")]
                    let _ = cacheable;
                    // SAFETY: an open list; the address is in live memory.
                    unsafe { self.sent.set(list, host_compute, param, Arg::Cbv, gpu) };
                }
            }
            for &(slot, param) in &stage.root_uavs {
                if crate::rt::is_positions_slot(slot) {
                    // Ours: the positions' pool, or the instance array of the top level bound
                    // to structure view k (`crate::rt`; a replacement that declares positions).
                    let gpu = match crate::rt::instances_view(slot) {
                        Some(k) => arrays[k],
                        None => crate::rt::pool(),
                    };
                    let Some(gpu) = gpu else {
                        once!(
                            slot,
                            "dispatch: dropped, its shader reads positions the host side does not have (or its structure view is not bound)"
                        );
                        return false;
                    };
                    // SAFETY: an open list; the pool lives as long as the process, the array
                    // while the list holds it.
                    unsafe { self.sent.set(list, host_compute, param, Arg::Uav, gpu) };
                    continue;
                }
                if slot == jaxe_shader::emit::sites::SLOT_RT_COUNTS {
                    // Ours: comparison mode's counters (`crate::rt`).
                    let Some(gpu) = crate::rt::counters() else {
                        return false;
                    };
                    // SAFETY: an open list; the buffer lives as long as the process.
                    unsafe { self.sent.set(list, host_compute, param, Arg::Uav, gpu) };
                    continue;
                }
                if slot == jaxe_shader::emit::SLOT_FAULTS {
                    // Ours: where shaders note the pages they found empty.
                    if let Some(m) = &memory {
                        // SAFETY: an open list; the buffer lives as long as
                        // the process and the list holds it.
                        unsafe { self.sent.set(list, host_compute, param, Arg::Uav, m.faults) };
                    }
                    continue;
                }
                let address = match self.roots_ref(compute).get(usize::from(slot)) {
                    Some(&Root::View(address, _)) => Some(address),
                    _ => {
                        once!(
                            slot,
                            "root view: a shader writes through one the title did not set"
                        );
                        None
                    }
                };
                #[cfg(feature = "diagnostics")]
                crate::nullviews::clear();
                if !self.root_uav(list, address, param, host_compute, writes) {
                    return false;
                }
                #[cfg(feature = "diagnostics")]
                crate::nullviews::root_made(stage.shader.stage, &stage.shader.hash);
            }
        }
        #[cfg(feature = "diagnostics")]
        if CAST_USE.with_borrow(|c| c.both) {
            crate::formatviews::both_ways(&p.name);
        }
        true
    }

    /// Binds a root UAV: a raw unordered access view of the title buffer's
    /// host copy from `address` on, as a one-view table (a null view
    /// without an address, without a host copy shaders can write, or at an
    /// address not on 16 bytes). With `writes`, what the shader stored is copied
    /// back into title memory when the list has run. False if the draw
    /// must be dropped.
    /// shortcut: a root view has no size: the view, the refresh and the
    /// copy back cover all that is left of the title's buffer.
    fn root_uav(
        &mut self,
        list: &HostList,
        address: Option<u64>,
        param: u32,
        compute: bool,
        writes: bool,
    ) -> bool {
        const UNORDERED: i32 = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0;
        let find = |a: u64| {
            let s = crate::shadow::find(a, 1)?;
            let flags = s.host_shape().1;
            if flags.0 & UNORDERED == 0 {
                once!("root UAV: of a buffer whose host copy shaders cannot write");
                return None;
            }
            Some(s)
        };
        let ready = |memo: &mut Memo, a: u64, s: &std::sync::Arc<crate::shadow::Shadow>| {
            let len = s.left(a);
            #[cfg(feature = "diagnostics")]
            crate::rootsize::used(true, a, 0, len, s.left(a));
            memo.refresh(list, s, a, len, Ask::sizeless(Who::RootUav));
            if writes {
                s.gpu_writes(list, a, len);
            }
        };
        let heap = match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        };
        let Some((heap, host)) = heap.and_then(|h| Some((h, h.host()?))) else {
            once!("draw: dropped, a root UAV without a bound view heap");
            return false;
        };
        let key = (std::ptr::from_ref(heap) as usize, address.unwrap_or(0), 0);
        let (index, shadow) = match self.root_uav_slots.get(&key) {
            Some((index, shadow)) => (*index, address.zip(shadow.clone())),
            None => {
                let shadow = address.and_then(|a| find(a).map(|s| (a, s)));
                let Some(index) = host.dynamic(1) else {
                    return false;
                };
                #[cfg(feature = "diagnostics")]
                crate::descriptor::host::drawstat::add(
                    crate::descriptor::host::drawstat::SLOTS_ROOT_UAVS,
                    1,
                );
                self.dynamic.push((key.0, index, 1));
                if let Some((a, s)) = &shadow {
                    // SAFETY: a live buffer.
                    let base = unsafe { s.buffer.GetGPUVirtualAddress() };
                    let offset = s.gpu(*a) - base;
                    // Raw views start on 16 bytes: from the 16 bytes
                    // below, and the shader adds the rest to its offsets
                    // (`jaxe_shader::emit::USER_VIEW_BIAS`).
                    let bias = offset & 15;
                    let len = s.left(*a);
                    host.raw_uav_at(index, &s.buffer, offset - bias, len + bias);
                }
                if shadow.is_none() {
                    host.null_raw_uav_at(index);
                    #[cfg(feature = "diagnostics")]
                    if let Some(a) = address {
                        use crate::descriptor::host::buffer_null as w;
                        crate::nullviews::path(crate::nullviews::PATH_ROOT);
                        crate::nullviews::made_null(if crate::shadow::find(a, 1).is_some() {
                            w::NOT_WRITABLE
                        } else {
                            w::NO_COPY
                        });
                    }
                }
                self.root_uav_slots
                    .insert(key, (index, shadow.as_ref().map(|(_, s)| s.clone())));
                (index, shadow)
            }
        };
        if let Some((a, s)) = &shadow {
            ready(&mut self.memo, *a, s);
        }
        let handle = host.gpu_handle(index);
        // SAFETY: an open list; the slot is in the bound view heap.
        unsafe { self.sent.set(list, compute, param, Arg::Table, handle.ptr) };
        true
    }

    /// The host address a root SRV at `address` is bound at
    /// ([`root_srv_at`]): of its bytes in a block the list handed out
    /// (`UploadBlock`: the block's bytes in this host list's upload memory,
    /// no copy of title memory, nothing to bring up to date), or in the
    /// title buffer's host copy, brought up to date and held by the list
    /// ([`refresh_root_srv`]); from the 16 bytes below for a shader that
    /// adds the rest (`jaxe_shader::emit::USER_VIEW_BIAS`). None, for
    /// zeros: a null address, no host copy, or an address not on 16 bytes
    /// of a shader that adds nothing (its every read would be shifted).
    ///
    /// A root descriptor, not a view: the title binds a root SRV at every
    /// draw by its address alone, and a descriptor is that address in the
    /// host copy, with no slot taken and no view made for a bind. Nothing
    /// bounds the shader's reads; the copy reaches to its buffer's end.
    /// shortcut: a root view has no size; without the engine's
    /// (`crate::rootsize`) all that is left of its buffer is brought up to
    /// date. (Root views were taken as 1 MiB: 1,452 of the 2,021 mesh vertex
    /// streams of a cutscene frame reach further, and what lay past the
    /// first megabyte was never brought up to date - meshes without bodies,
    /// exploded triangles.)
    fn root_srv_cacheable(
        &mut self,
        list: &HostList,
        address: u64,
        size: u64,
        biased: bool,
    ) -> (Option<u64>, bool) {
        #[cfg(feature = "diagnostics")]
        let null = |why: u8| {
            crate::nullviews::path(crate::nullviews::PATH_ROOT);
            crate::nullviews::made_null(why);
        };
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::buffer_null;
        if crate::shadow::in_null_page(address) {
            return (None, true);
        }
        let (gpu, offset, cacheable) =
            if let Some((offset, gpu, _)) = self.upload_view(list, address) {
                (gpu, offset, true)
            } else {
                let (slots, refresher) = (&mut self.memo.slots, &mut self.memo.refresher);
                let Some((s, base)) = slots.find_ref(address, 1, Asker::RootSrv) else {
                    #[cfg(feature = "diagnostics")]
                    null(buffer_null::NO_COPY);
                    return (None, true);
                };
                refresh_root_srv(refresher, list, s, address, size, s.left(address));
                let gpu = s.gpu(address);
                if s.needs_padded_root(address, size) {
                    let Some(padded) = list.padded_root(s, address, true) else {
                        return (None, false);
                    };
                    (padded, gpu - base, false)
                } else {
                    (gpu, gpu - base, !s.is_window())
                }
            };
        let out = match (biased, offset & 15) {
            (true, bias) => Some(gpu - bias),
            (false, 0) => Some(gpu),
            (false, _) => {
                once!(
                    address = format_args!("{address:#x}"),
                    "root SRV: not on 16 bytes, it reads zeros"
                );
                #[cfg(feature = "diagnostics")]
                null(buffer_null::ROOT_OFF_16);
                None
            }
        };
        (out, cacheable)
    }

    /// For a shader that reads buffers through descriptors from tables or
    /// the view heap: the GPU address of the bound view heap's table of raw
    /// view shifts by host slot (`jaxe_shader::emit::SLOT_SHIFTS`), held
    /// by `list`.
    fn view_shifts(&mut self, list: &HostList) -> Option<u64> {
        let lid = list.id();
        if self.heap_tables[1].0 == lid && self.heap_tables[1].1 == self.heaps {
            return Some(self.heap_tables[1].2);
        }
        let heap = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())?;
        let host = heap.host()?;
        let gpu = host.shifts_gpu()?;
        self.heap_tables[1] = (lid, self.heaps, gpu);
        // The list may outlive the title's heap object, which owns the table.
        if let Some(buffer) = host.shifts_buffer()
            && list.first_use(buffer.as_raw() as usize)
        {
            list.keep(buffer);
        }
        Some(gpu)
    }

    /// For a shader that picks buffers from the view heap by an index it
    /// computes (SM 6.6 dynamic resources): the GPU address of the heap's
    /// table of element strides, with every buffer view of the heap given
    /// its host slot and its memory brought up to date when `list` is
    /// submitted. Tables tell us which views a draw reads; nothing tells
    /// us which of the heap's a computed index names, so all of them are
    /// made ready, once per list.
    /// shortcut: the buffers are read, not written: what such a shader
    /// writes through a picked unordered access view stays in the host
    /// copy. A list refreshes them where it first runs such a shader;
    /// title writes recorded later in the same list are not seen.
    fn heap_buffers(&mut self, list: &HostList) -> Option<u64> {
        let _zone = jaxe_tracy::zone_fine!("draw: heap buffer views pass");
        let lid = list.id();
        if self.heap_tables[0].0 == lid && self.heap_tables[0].1 == self.heaps {
            return Some(self.heap_tables[0].2);
        }
        let heap = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())?;
        let host = heap.host()?;
        let gpu = host.strides_gpu()?;
        self.heap_tables[0] = (lid, self.heaps, gpu);
        // Every bound table must live until execution, including a second
        // heap bound after the first sweep.
        if let Some(buffer) = host.strides_buffer() {
            list.keep(buffer);
        }
        // One pass per heap per frame: per list it ran up to 51 times a
        // frame over 81,000 views and 4,100 host copies, 18 s of every
        // frame.
        // shortcut: what the title writes into such buffers between lists
        // of one frame is seen a frame late.
        // As in Revive #87, readers must observe completion, not the start
        // of a sweep. A different heap on the same list needs its own pass.
        let observed = host.buffer_views_frame.load(Ordering::Acquire);
        if observed == crate::frame::current() {
            return Some(gpu);
        }
        let started = std::time::Instant::now();
        // Diagnostics: the pass is a phase of its own (`crate::vmcalls`).
        let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::HeapPass);
        // Per host heap: what each slot's buffer view reads, kept from pass
        // to pass ([`Picks`]; to look at all 83,000 slots takes 0.1 s at
        // best). A pass looks again at the slots something named since the
        // last one: the title wrote the slot (`HostHeap::buffer_changes`),
        // a release ended its view (`descriptor::ended_in`), or the host
        // copies of its memory changed (`descriptor::stage::changes_in`).
        // At a heap's first pass, and after more releases or changes than
        // their logs keep, it looks at all of them.
        let mut kept = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
        let frame = crate::frame::current();
        if host.buffer_views_frame.load(Ordering::Acquire) == frame {
            drop(kept);
            record_sweep_overlap(observed, frame);
            return Some(gpu);
        }
        host.buffer_views_frame
            .store(HEAP_SWEEP_ACTIVE, Ordering::Release);
        let picks = kept
            .get_or_insert_with(Default::default)
            .entry(std::ptr::from_ref(host) as usize)
            .or_default();
        // The counts before anything is resolved: what this pass finds
        // shows every change and release up to them, and a later one names
        // its slots at the next pass.
        let seq = crate::descriptor::stage::seq();
        let ended = crate::descriptor::ended_count();
        let _z_logs = jaxe_tracy::zone_fine!("heap pass: logs read");
        let changes = crate::descriptor::stage::changes_in(picks.seq, seq);
        let entries = crate::descriptor::ended_in(picks.ended, ended);
        drop(_z_logs);
        let _z_collect = jaxe_tracy::zone_fine!("heap pass: slots collected");
        // The hint says whether any slot was written since the last pass: the
        // lock is taken only then (a stale `true` costs the pass a look, a
        // stale `false` cannot happen - the flag is set before the slot is
        // recorded).
        let mut slots = if host.has_buffer_changes() {
            host.buffer_changes()
        } else {
            Vec::new()
        };
        let mut why = [0u64; 5];
        let all = match (picks.passes, changes, entries) {
            (1.., Some(changes), Some(entries)) => {
                let written = slots.len();
                let _z_ent =
                    jaxe_tracy::zone_fine!("heap pass: ended entries", "{}", entries.len());
                for entry in entries {
                    slots.extend(
                        picks
                            .by_entry
                            .range((entry, 0)..=(entry, u32::MAX))
                            .map(|&(_, slot)| slot),
                    );
                }
                drop(_z_ent);
                let released = slots.len();
                let _z_ch = jaxe_tracy::zone_fine!(
                    "heap pass: changes met",
                    "{} changes, {} watches",
                    changes.len(),
                    picks.by_watch.len()
                );
                if !changes.is_empty() {
                    let changes = joined(changes);
                    picks.watched_meeting(&changes, &mut slots);
                }
                why[0] = written as u64;
                why[1] = (released - written) as u64;
                why[2] = (slots.len() - released) as u64;
                false
            }
            _ => {
                slots.extend(host.buffer_slots());
                slots.extend(picks.slots.keys().copied());
                true
            }
        };
        slots.sort_unstable();
        slots.dedup();
        drop(_z_collect);
        if all {
            why[3] = slots.len() as u64;
        }
        picks.seq = seq;
        picks.ended = ended;
        picks.passes += 1;
        // In a diagnostics build, the sweep: a share of the heap's buffer
        // slots at every pass, named or not, so that each is looked at once
        // in `SWEEP_PASSES` passes. It checks the events above: a slot it
        // finds changed that none of them named is counted and said
        // (`HEAP_SWEEP_FOUND`), and brought up to date as a named one is.
        // (One run: none found in 45 reports, 16,000 slots swept a frame.)
        // Without it a slot is looked at when an event names it, and at no
        // other time.
        #[cfg(feature = "diagnostics")]
        let named = slots.len();
        #[cfg(feature = "diagnostics")]
        if !all {
            let share = host.buffer_slot_count().div_ceil(SWEEP_PASSES);
            let swept = host.buffer_slots_from(picks.cursor, share);
            picks.cursor = match swept.last() {
                Some(&last) if swept.len() == share => last.saturating_add(1),
                _ => 0,
            };
            for slot in swept {
                if slots[..named].binary_search(&slot).is_err() {
                    slots.push(slot);
                }
            }
            why[4] = (slots.len() - named) as u64;
        }
        for (count, n) in HEAP_PASS_WHY.iter().zip(why) {
            count.fetch_add(n, Ordering::Relaxed);
        }
        // Whether the device was there before the pass: a view that removes
        // it is named below.
        static GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let mut alive =
            !GONE.load(Ordering::Relaxed) && crate::descriptor::host::device_removed().is_none();
        let by = if crate::perf_flags::aim_streaming() {
            crate::descriptor::host::By::HeapPass
        } else {
            crate::descriptor::host::By::Draw
        };
        for (n, &index) in slots.iter().enumerate() {
            let _z_slot = jaxe_tracy::zone_fine!("heap pass: a slot");
            let _before = picks.take(index);
            // For a slot of the sweep's share: whether the title wrote it
            // since the pass began, and the counts now. Taken before the
            // look, which may make a copy itself.
            #[cfg(feature = "diagnostics")]
            let swept = (n >= named).then(|| {
                (
                    host.buffer_changed(index),
                    crate::descriptor::stage::seq(),
                    crate::descriptor::ended_count(),
                )
            });
            let handle = heap.handle(index);
            let view = handle.and_then(|handle| host.mirror_by(index, handle, by));
            let now = match (&view, handle) {
                (Some(view), Some(handle)) => {
                    // Every 64 views while the device lives (a cheap query).
                    if alive
                        && n % 64 == 63
                        && let Some(why) = crate::descriptor::host::device_removed()
                    {
                        alive = false;
                        GONE.store(true, Ordering::Relaxed);
                        let last: Vec<String> = slots[n - 63..=n]
                            .iter()
                            .filter_map(|&i| {
                                crate::descriptor::view(heap.handle(i)?)
                                    .map(|v| format!("{i}: {v:?}"))
                            })
                            .map(|s| s.chars().take(200).collect())
                            .collect();
                        tracing::error!(
                            why,
                            slot = index,
                            "host device: removed while buffer views of the heap were made; one of: {last:#?}"
                        );
                        crate::host::log_removal_context();
                    }
                    // The copy the slot shows (`buffer_copy`), not the one
                    // the view's range alone would find.
                    let _z_copy = jaxe_tracy::zone_fine!("heap pass: slot's copy found");
                    crate::descriptor::host::buffer_copy_watched(view).map(|(found, watch)| {
                        let copy = found.map(|((shadow, address, len), _)| {
                            #[cfg(feature = "diagnostics")]
                            if host.shows(index, &shadow.buffer) == Some(false) {
                                HEAP_VIEWS_ELSEWHERE.fetch_add(1, Ordering::Relaxed);
                            }
                            (shadow.shared(), address, address + len)
                        });
                        Picked {
                            copy,
                            watch,
                            entry: crate::descriptor::entry_at(handle),
                        }
                    })
                }
                _ => None,
            };
            #[cfg(feature = "diagnostics")]
            if let Some((written, seq_then, ended_then)) = swept
                && let before = &_before
                && let Some(what) = Picks::unheard(before.as_ref(), view.is_some(), now.as_ref())
                && !written
            {
                // Named since the pass began, for the next pass: by a
                // change of the copies of its memory, or by a release that
                // ended its view. (A log that lost some counts as naming.)
                let watches = [
                    before.as_ref().map(|p| p.watch),
                    now.as_ref().map(|p| p.watch),
                ];
                let changed =
                    crate::descriptor::stage::changes_in(seq, seq_then).is_none_or(|told| {
                        let told = joined(told);
                        watches.iter().flatten().any(|watch| meets(&told, *watch))
                    });
                let released = crate::descriptor::ended_in(ended, ended_then).is_none_or(|gone| {
                    before
                        .as_ref()
                        .and_then(|p| p.entry)
                        .is_some_and(|entry| gone.contains(&entry))
                });
                if !changed && !released {
                    HEAP_SWEEP_FOUND[what].fetch_add(1, Ordering::Relaxed);
                    static SAID: AtomicU64 = AtomicU64::new(0);
                    if SAID.fetch_add(1, Ordering::Relaxed) < 32 {
                        const WHAT: [&str; 5] = [
                            "its view had ended",
                            "its memory has no copy any more",
                            "its memory has a copy where it had none",
                            "its memory has another copy",
                            "its view reads another range of the same copy",
                        ];
                        let text: String = view
                            .as_ref()
                            .map(|v| format!("{v:?}"))
                            .unwrap_or_default()
                            .chars()
                            .take(200)
                            .collect();
                        tracing::warn!(
                            slot = index,
                            found = WHAT[what],
                            watched = ?before.as_ref().map(|p| format!("{:#x}..{:#x}", p.watch.0, p.watch.1)),
                            entry = ?before.as_ref().and_then(|p| p.entry),
                            view = %text,
                            "buffer views picked by index: the sweep found a slot changed that no event had named (the \
                             first 32 are said)"
                        );
                    }
                }
            }
            if let Some(now) = now {
                picks.put(index, now);
            }
        }
        let _z_spans = jaxe_tracy::zone_fine!("heap pass: spans refreshed");
        // Per host copy, the span its picked views cover ([`Picks`]' own).
        let views = picks.views;
        // The copies whose card buffer is the layer's are only held
        // ([`Shadow::owned_use`]): as one batch, with the list's lock taken
        // once. The others are refreshed one by one.
        let published = picks.publish();
        list.hold_owned_batch(&published.owned, crate::askwhy::Who::HeapViews);
        // Read where they are, the pass's lock held (no other code takes it): a copy of the ~6,300 spans with a
        // clone of each copy's shared count cost 2 ms a frame on the recording thread.
        let spans = published
            .unowned
            .iter()
            .map(|(shadow, from, to)| (shadow, *from, *to));
        let (mut bytes, mut span_count) = (0u64, 0usize);
        // Memory that is not write-watched is copied whole by every refresh.
        // It was once refreshed only every 120 frames (unmapped pages read
        // one by one cost 14 GB a frame in one run, before they were
        // remembered): streamed geometry then drew from stale buffers, and
        // the garbage ended runs (the card stopped answering 14-90 frames
        // into the opening cutscene; with every frame it ran on). The pass
        // costs some 30 ms a frame this way.
        static WHOLE: std::sync::Mutex<Option<crate::host::FastMap<usize, (u64, u64, u64)>>> =
            std::sync::Mutex::new(None);
        let mut whole_guard = WHOLE.lock().unwrap_or_else(|e| e.into_inner());
        let whole = whole_guard.get_or_insert_with(Default::default);
        for (shadow, from, to) in spans {
            bytes += to - from;
            span_count += 1;
            if shadow.unwatched() {
                // By the copy's number: a copy made where one let go was
                // (`shadow::let_go_idle`) has never been refreshed.
                let key = shadow.id() as usize;
                // At most one whole refresh of it a frame, and only when the
                // range asked now is inside the range asked then: a wider
                // range later in the frame would otherwise be skipped and the
                // copy would keep stale bytes at the wide end.
                const EVERY: u64 = 1;
                let skip = match whole.get(&key) {
                    Some(&(last_frame, last_from, last_to))
                        if frame < last_frame + EVERY && from >= last_from && to <= last_to =>
                    {
                        true
                    }
                    _ => {
                        whole.insert(key, (frame, from, to));
                        false
                    }
                };
                if skip {
                    continue;
                }
            }
            shadow.refresh(list, from, to - from, Ask::sized(Who::HeapViews, to - from));
        }
        drop(whole_guard);
        // Publish only after mirroring descriptors and recording all refreshes.
        host.buffer_views_frame.store(frame, Ordering::Release);
        drop(kept);
        record_sweep_overlap(observed, frame);
        HEAP_PASS_VIEWS[0].fetch_add(slots.len() as u64, Ordering::Relaxed);
        HEAP_PASS_VIEWS[1].fetch_add(span_count as u64, Ordering::Relaxed);
        HEAP_BUFFER_PASSES.fetch_add(1, Ordering::Relaxed);
        HEAP_BUFFER_MICROS.fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        static LOGGED: AtomicU64 = AtomicU64::new(0);
        // The first pass and every growth of the set by half.
        let seen = LOGGED.load(Ordering::Relaxed);
        if u64::from(views) > seen + seen / 2 {
            LOGGED.store(u64::from(views), Ordering::Relaxed);
            tracing::debug!(
                slots = slots.len(),
                views,
                copies = span_count,
                mb = bytes >> 20,
                ms = started.elapsed().as_millis(),
                "buffer views picked by index: those of the heap made ready"
            );
        }
        Some(gpu)
    }

    /// For the frame listing, after a dropped dispatch's line: its group
    /// counts and the compute root arguments it was recorded with (root
    /// constants as hex dwords, root views with the title buffer they
    /// point into). A program that does not translate has no bindings to
    /// list; these say which memory it would have read and written.
    #[cfg(feature = "diagnostics")]
    fn list_dropped_roots(&self, groups: [u32; 3]) {
        crate::capture::op(0, || {
            use std::fmt::Write;
            let [x, y, z] = groups;
            let mut text = format!("  its roots ({x}x{y}x{z}):");
            for (slot, root) in self.compute.iter().enumerate() {
                match root {
                    Root::None => {}
                    Root::Table(a) => {
                        let _ = write!(text, " {slot}=table {a:#x}");
                    }
                    Root::Constants(v) => {
                        let _ = write!(text, " {slot}=constants {:x?}", &v[..v.len().min(48)]);
                    }
                    Root::View(a, size) => {
                        let _ = write!(text, " {slot}=view {a:#x}");
                        if *size != 0 {
                            let _ = write!(text, " of {size} bytes");
                        }
                        match crate::shadow::extent(*a) {
                            Some((start, len)) => {
                                let _ = write!(text, " in buffer {start:#x}+{len:#x}");
                            }
                            None => text.push_str(" in no buffer"),
                        }
                    }
                }
            }
            text
        });
    }

    /// Diagnostics: a draw, dispatch or indirect execution was recorded
    /// into `list` (`compute`: with the compute roots). Its unordered access
    /// views ([`State::view_keys`]) are compared with those bound earlier in
    /// the host list (`crate::barriers` counts):
    /// - `indirect`, an indirect execution of the title's record: `None`
    ///   when clamped, else the record's range. As
    ///   [`crate::barriers::Execution`] has it: the record in a view bound
    ///   earlier in the list, and
    ///   whether a title barrier ordering execute-indirect stands after the
    ///   last such bind; or bound nowhere earlier in it.
    /// - Whether a command that may store bound one of the views earlier in
    ///   the list with no barrier call since: on the host nothing orders the
    ///   two (texture transitions the layer records at binds are not
    ///   counted as barrier calls: an upper bound).
    #[cfg(feature = "diagnostics")]
    fn note_views(&mut self, list: &HostList, compute: bool, indirect: Option<Option<(u64, u64)>>) {
        let (calls, ordering) = crate::barriers::epochs(list);
        let id = list.id();
        let mut views = std::mem::take(&mut self.views);
        if views.list != id {
            views.bound.clear();
            views.indirect = false;
            views.list = id;
        }
        views.keys.clear();
        let stores = self.view_keys(compute, &mut views.keys);
        if let Some(record) = indirect {
            use crate::barriers::Execution;
            let first = !std::mem::replace(&mut views.indirect, true);
            let e = match record {
                None => Execution::Clamped,
                Some((at, len)) => {
                    let r = ViewKey::Range(at, at.saturating_add(len.max(1)));
                    match views
                        .bound
                        .iter()
                        .filter(|b| b.key.meets(&r))
                        .map(|b| b.ordering)
                        .max()
                    {
                        Some(last) => Execution::Bound(last < ordering),
                        None => Execution::Elsewhere,
                    }
                }
            };
            crate::barriers::execution(e, first);
        }
        if views.keys.iter().any(|k| {
            views
                .bound
                .iter()
                .any(|b| b.stored == Some(calls) && b.key.meets(k))
        }) {
            crate::barriers::unordered(indirect.is_some());
        }
        let Views { bound, keys, .. } = &mut views;
        for k in keys.iter() {
            match bound.iter_mut().find(|b| b.key == *k) {
                Some(b) => {
                    b.ordering = ordering;
                    if stores {
                        b.stored = Some(calls);
                    }
                }
                None => bound.push(Bound {
                    key: *k,
                    ordering,
                    stored: stores.then_some(calls),
                }),
            }
        }
        self.views = views;
    }

    /// Diagnostics: the unordered access views the bound pipeline's stages
    /// name, into `keys`: root views by the title's address and the size
    /// its setter stored (4 bytes when none), the first view of each table
    /// entry the program reads as unordered access (buffers by the range
    /// they view, textures by resource); the layer's own slots and the views
    /// a program picks from the heap by index are not seen. Whether a stage
    /// may store.
    #[cfg(feature = "diagnostics")]
    fn view_keys(&self, compute: bool, keys: &mut Vec<ViewKey>) -> bool {
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return false;
        };
        let roots = self.roots_ref(compute);
        let mut stores = false;
        for stage in &p.stages {
            let t = stage.translated();
            stores |= t.stores || t.stores_images;
            for &(slot, _) in &stage.root_uavs {
                if slot >= jaxe_shader::emit::sites::SLOT_RTAS {
                    continue;
                }
                if let Some(&Root::View(address, size)) = roots.get(usize::from(slot)) {
                    keys.push(ViewKey::Range(address, address.saturating_add(size.max(4))));
                }
            }
            for u in t
                .used
                .iter()
                .filter(|u| u.root == RootType::Table && u.kind == ResourceType::Uav)
            {
                let Some(&Root::Table(table)) = roots.get(usize::from(u.slot)) else {
                    continue;
                };
                let Some(view) =
                    crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4)
                else {
                    continue;
                };
                let key = match (crate::descriptor::host::buffer_range(&view), &view) {
                    (Some((at, len)), _) => ViewKey::Range(at, at.saturating_add(len.max(1))),
                    (None, View::Unordered(r, _, desc)) => {
                        match crate::resource::buffer_bytes(*r as This) {
                            Some((base, size)) if desc.is_none() => ViewKey::Range(
                                base as u64,
                                (base as u64).saturating_add(size.max(1)),
                            ),
                            _ => ViewKey::Texture(*r),
                        }
                    }
                    (None, View::Placed(true, _, desc)) => {
                        ViewKey::Texture((u64::from(desc[10]) | u64::from(desc[11]) << 32) as usize)
                    }
                    _ => continue,
                };
                keys.push(key);
            }
        }
        stores
    }

    // Adapted for Jaxe from xmorvay/Morfin 596682cc (GPL-3.0), 2026-12-16.
    fn reflection_dispatch(
        &mut self,
        list: &HostList,
        p: &HostPipeline,
        work: crate::reflection::Work<'_>,
        prior: Option<Box<(u64, crate::reflection::Pair)>>,
    ) -> bool {
        let bound = self.reflection_filters(list, p, work, prior);
        if bound && list.kind == crate::allocators::DIRECT
            && crate::anr::requested() == crate::anr::abi::RR
            && let Some(stage) = p.stages.first()
            && stage.shader.hash.as_str() == "71883e40620a567a"
            && let [Root::Table(scene), Root::Table(table), ..] = self.roots_ref(true).as_slice()
            && crate::anr::guides::capture(list, *scene, *table, &stage.translated().used).is_some()
        {
            self.after_foreign(list);
            return self.bind(list, p, true);
        }
        bound
    }

    fn reflection_filters(
        &mut self,
        list: &HostList,
        p: &HostPipeline,
        work: crate::reflection::Work<'_>,
        prior: Option<Box<(u64, crate::reflection::Pair)>>,
    ) -> bool {
        // Both filters consume the same radiance. An explicit Radeon filter
        // keeps its previous path and never stacks with hybrid despeckling.
        let reflection = crate::reflection::enabled();
        if list.kind != crate::allocators::DIRECT
            || (!reflection && !crate::shader_replace::final_light_active())
        {
            return true;
        }
        let Some(stage) = p.stages.first() else {
            return true;
        };
        let hash = stage.shader.hash.as_str();
        if !reflection && !matches!(hash, "ff6fdf23ce0b9048" | "71883e40620a567a") {
            return true;
        }
        if reflection && hash == "71883e40620a567a"
            && prior.as_ref().is_none_or(|pair| pair.0 != list.id())
        {
            static UNPAIRED: std::sync::Once = std::sync::Once::new();
            UNPAIRED.call_once(|| tracing::info!("AMD reflection filter skipped: no eligible spatial resources on this list"));
        }
        // A non-writing dispatch or a pass with verified unrelated UAVs
        // does not invalidate the producer. Unknown writes fail closed.
        if prior.as_ref().is_some_and(|pair|pair.0==list.id())
            && crate::reflection::track_resources()
            && !matches!(stage.shader.hash.as_str(),"63381c3250b287fa"|"ff6fdf23ce0b9048"|"71883e40620a567a")
        {
            let pair=&prior.as_ref().unwrap().1;
            let t=stage.translated();
            let mut found=false;
            let disjoint=t.used.iter().filter(|u|u.kind==jaxe_shader::ResourceType::Uav).all(|u|{
                found=true;
                if u.root!=RootType::Table {return false;}
                let Some(&Root::Table(table))=self.roots_ref(true).get(usize::from(u.slot)) else{return false;};
                if table==0 {return false;}
                let Some(address)=table.checked_add(u64::from(u.table_offset_dwords)*4) else{return false;};
                let Some(view)=crate::descriptor::view(address) else{return false;};
                if crate::descriptor::host::buffer_copy(&view).is_some(){return true;}
                crate::reflection::table_texture(table,u.table_offset_dwords,true)
                    .is_some_and(|tex|!pair.overlaps(&tex))
            });
            let safe=disjoint && (!t.stores || found) && !t.replaced
                && stage.plan.tables.iter().all(|t|t.indexed.is_empty());
            if safe {self.reflection=prior;}
            else {
                static SKIP:std::sync::Once=std::sync::Once::new();
                SKIP.call_once(||tracing::info!(hash=%stage.shader.hash,"AMD reflection pair dropped: intervening writer or uncertain binding"));
            }
            return true;
        }
        let Some(role) = work.role(
            stage.shader.hash.as_str(),
            prior.as_ref().is_some_and(|pair| pair.0 == list.id()),
        ) else {
            return true;
        };
        let args = work.args();
        let producer = matches!(role, crate::reflection::Role::Spatial);
        let kind = if producer {
            jaxe_shader::ResourceType::Uav
        } else {
            jaxe_shader::ResourceType::Srv
        };
        let translated = stage.translated();
        if translated.replaced {
            return true;
        }
        let depth = if reflection {
            None
        } else {
            let Some(&Root::Table(table)) = self.roots_ref(true).first() else {
                return true;
            };
            let Some(depth) = crate::reflection::scene_depth(table, &translated.used) else {
                static SKIP: std::sync::Once = std::sync::Once::new();
                SKIP.call_once(|| tracing::info!(hash, "hybrid final-light pass skipped, no compatible scene depth"));
                return true;
            };
            Some(depth)
        };
        let resources = translated.used.iter().filter_map(|u| {
            if u.root != RootType::Table || u.kind != kind {
                return None;
            }
            let &Root::Table(table) = self.roots_ref(true).get(usize::from(u.slot))? else {
                return None;
            };
            let copy =
                crate::reflection::table_texture(table, u.table_offset_dwords, producer)?;
            Some((u.slot, u.table_offset_dwords, copy))
        });
        if producer {
            let radiance = translated.used.iter().find_map(|u| {
                if u.root != RootType::Table || u.kind != jaxe_shader::ResourceType::Srv
                    || (u.slot, u.table_offset_dwords) != (1, 64) { return None; }
                let &Root::Table(table) = self.roots_ref(true).get(1)? else {return None;};
                let src = crate::reflection::table_texture(table, 64, false)?;
                // SAFETY: the retained SRV owns the live texture.
                let d = unsafe { src.texture.GetDesc() };
                if d.Format.0 != 26 || d.DepthOrArraySize != 1 || d.SampleDesc.Count != 1 {
                    return None;
                }
                Some([u32::try_from(d.Width).ok()?, d.Height])
            });
            self.reflection =
                crate::reflection::Pair::from_outputs(resources, radiance, depth.as_ref())
                    .and_then(|pair| pair.snapshot(list, args, false))
                    .map(|pair| Box::new((list.id(), pair)));
            if self.reflection.is_none() {
                static SKIP: std::sync::Once = std::sync::Once::new();
                SKIP.call_once(|| tracing::info!("radiance filter skipped: missing compatible outputs or indirect snapshot"));
            }
        } else if let Some((_, pair)) = prior.map(|b| *b)
            && let Some(pair) = pair.snapshot(list, args, true)
            && pair.resolve(list, resources, depth.as_ref())
        {
            self.after_foreign(list);
            return self.bind(list, p, true);
        } else {
            static SKIP: std::sync::Once = std::sync::Once::new();
            SKIP.call_once(|| tracing::info!("radiance filter skipped: incompatible resolve inputs, layout, or snapshot"));
        }
        true
    }

    // Take the first half up front. A dropped or failed second dispatch
    // must not leave the pair armed for a later use of the same table.
    fn pending_fog(&mut self) -> Option<crate::fog::Pending> {
        crate::fog::enabled().then(|| std::mem::take(&mut self.fog))
    }

    fn smooth_fog(&mut self, list: &HostList, p: &HostPipeline, mut prior: crate::fog::Pending) {
        let Some(stage) = p.stages.first() else { return };
        let hash = stage.shader.hash.as_str();
        if crate::fog::layout(hash).is_none() {
            return;
        }
        let Some(&Root::Table(table)) = self.compute.get(1) else { return };
        let t = stage.translated();
        if prior.after(list, hash, table, t.replaced, &t.used) {
            self.after_foreign(list);
        }
        self.fog = prior;
    }

    fn phone_light(&mut self, list: &HostList, p: &HostPipeline) {
        let Some(stage) = p.stages.first() else {
            return;
        };
        let Some(role) = stage.shader.phone else {
            return;
        };
        let t = stage.translated();
        if t.replaced || !crate::phone::enabled(role) {
            return;
        }
        let table = |slot| match self.roots_ref(true).get(slot) {
            Some(&Root::Table(base)) => Some(base),
            _ => None,
        };
        let Some(base) = table(1) else { return };
        let probes = if role == crate::phone::Role::Probes {
            t.host
                .user_data
                .iter()
                .find(|u| u.index == 6)
                .map_or(0, |u| match u.root {
                    RootType::Other(k) => self.host_word(true, k, u.slot, u.dword, None),
                    _ => self.user_value(true, u.slot, u.root, u.dword),
                })
        } else {
            0
        };
        if crate::phone::record(list, role, table(0), base, &t.used, probes) {
            if role == crate::phone::Role::Room {
                self.after_foreign(list);
            } else {
                self.host_compute_lost();
            }
        }
    }

    /// Runs a dispatch on the host. `threads`: x, y and z count threads
    /// (`DispatchX` with the hardware's `USE_THREAD_DIMENSIONS`), else
    /// thread groups.
    pub(crate) fn dispatch(&mut self, list: &HostList, x: u32, y: u32, z: u32, threads: bool) {
        #[cfg(feature = "bench")]
        let _producer = crate::producer_trace::time(crate::producer_trace::Kind::Compute);
        let fog = self.pending_fog();
        if crate::perf_flags::stage_barriers() {
            list.stages.shader(true);
        }
        let prior = self.reflection.take();
        // Direct grids have exact dimensions. Never infer these from a
        // GPU-populated indirect argument buffer. Consume reflection state
        // just like a dispatch, including on an RT-enabled frame.
        if !cfg!(feature = "diagnostics") && [x, y, z].contains(&0) && crate::gpu_cost::empty() {
            crate::frame_lab::activated("empty");
            crate::gpu_cost::GRIDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        if crate::pipeline::is_skipped(self.pipeline as This) {
            crate::pipeline::chain_drop(self.pipeline as This, "skipped");
            lost_draw(self.pipeline, Miss::Skipped);
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_drop(self.pipeline as This);
            return;
        }
        // The console's structure builder never runs (`crate::bvh`): reached only with its
        // calls not hooked.
        if crate::pipeline::is_builder(self.pipeline as This) {
            lost_draw(self.pipeline, Miss::Builder);
            once!(
                "ray-tracing structure builder: a stage of the console's is dispatched (its calls are not hooked), not run"
            );
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_why_of(
                self.pipeline as This,
                "a stage of the console's ray-tracing structure builder, which never runs"
                    .to_owned(),
            );
            return;
        }
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            crate::pipeline::chain_drop(self.pipeline as This, "no_pipeline");
            once!(
                pipeline = format_args!("{:#x}", self.pipeline),
                "dispatch: dropped, no host pipeline"
            );
            lost_draw(
                self.pipeline,
                crate::pipeline::missing_cause(self.pipeline as This),
            );
            #[cfg(feature = "diagnostics")]
            {
                crate::pipeline::note_drop(self.pipeline as This);
                self.list_dropped_roots([x, y, z]);
            }
            return;
        };
        if !p.compute {
            crate::pipeline::attribute(self.pipeline as This, Miss::Kind);
            once!("dispatch: dropped, with a graphics pipeline");
            return;
        }
        let empty = [x, y, z].contains(&0);
        if (empty || crate::lighting::direct_pruning())
            && let Some(stage) = p.stages.first()
            && let Some(why) = crate::lighting::prune(&stage.shader.hash, empty, || {
                !crate::rt::armed() && (stage.heap_structures || stage.root_srvs.iter()
                    .any(|&(slot, _)| jaxe_shader::emit::sites::is_rtas_slot(slot)))
            })
        {
            if why == crate::lighting::Prune::Unbound {
                crate::lighting::dispatch(list, &stage.shader, false);
                lost_draw(self.pipeline, Miss::Bind);
            } else {
                crate::frame_work::note(crate::frame_work::Empty);
            }
            return;
        }
        if crate::frame_work::enabled()
            && empty_pass([x, y, z], crate::rt::rays_found(), || {
                p.stages
                    .iter()
                    .any(|s| (s.heap_structures || s.plan.structures) && !crate::rt::armed())
            })
        {
            crate::frame_work::note(crate::frame_work::Empty);
            if x != 0 && y != 0 && z != 0 {
                lost_draw(self.pipeline, Miss::Bind);
            }
            return;
        }
        let bound = self.bind(list, p, true);
        if let Some(stage) = p.stages.first() {
            crate::lighting::dispatch(list, &stage.shader, bound);
        }
        if !bound {
            lost_draw(self.pipeline, Miss::Bind);
            return;
        }
        let asked = [x, y, z];
        let [x, y, z] = if threads { groups_of(p, asked) } else { asked };
        if !self.reflection_dispatch(list, p, crate::reflection::Work::Direct([x, y, z]), prior) {
            lost_draw(self.pipeline, Miss::Reflection);
            return;
        }
        // The stand-in for the traced indirect light (`JAXE_AMBIENT`, with `JAXE_RT=off`): in place of
        // the resolve, which without rays only blends leftovers of memory with its own last frame.
        let ambient = (crate::ambient::on() && ![x, y, z].contains(&0))
            .then(|| p.stages.first().and_then(|s| crate::ambient::role(&s.shader.hash)))
            .flatten();
        if ambient == Some(crate::ambient::Role::Resolve) && self.ambient(list, p, crate::ambient::Role::Resolve) {
            self.host_compute_lost();
            crate::lighting::after_dispatch(list, p);
            DISPATCHED.add(1);
            return;
        }
        #[cfg(feature = "diagnostics")]
        if threads {
            let all = |n: [u32; 3]| n.iter().map(|n| u64::from(*n)).product();
            crate::list::note_dispatch_x(all(asked), all([x, y, z]));
        }
        #[cfg(feature = "diagnostics")]
        list.note_op(|| self.op_text(format!("dispatch {x}x{y}x{z}"), true));
        #[cfg(not(feature = "diagnostics"))]
        list.note_program(|| self.program_text("dispatch"));
        #[cfg(feature = "diagnostics")]
        let recorded = self.record_before(list, true, || format!("dispatch {x}x{y}x{z}"));
        let probe = crate::lighting_probe::before(list, p, crate::lighting_probe::trace::Work::Direct([x,y,z]), || self.record_views(p, true));
        let base = group_base(p);
        let packed = base.and_then(|_| {
            packed_strand_groups(p.stages[0].translated().packed_strands, x)
        });
        match (base, packed) {
            (Some((param, dword)), Some(groups)) => {
                // A high bit distinguishes packed direct calls from ordinary
                // indirect group bases. The low bits bound the partial wave.
                // SAFETY: group_base found the active pipeline's root constant.
                // Restore the default before any subsequent or indirect dispatch.
                list.note_gpu_work();
                unsafe {
                    list.list.SetComputeRoot32BitConstant(param, x | 0x8000_0000, dword);
                    list.list.Dispatch(groups, y, z);
                    list.list.SetComputeRoot32BitConstant(param, 0, dword);
                }
                self.sent.forget(true, param);
            }
            (Some((param, dword)), None) if x > crate::indirect::PART => {
                // More than the host runs in one dimension: in parts.
                // SAFETY: an open list with everything set; the parameter
                // and dword are the pipeline's.
                list.note_gpu_work();
                unsafe {
                    let mut base = 0;
                    while base < x {
                        list.list.SetComputeRoot32BitConstant(param, base, dword);
                        list.list
                            .Dispatch((x - base).min(crate::indirect::PART), y, z);
                        base += crate::indirect::PART;
                    }
                    list.list.SetComputeRoot32BitConstant(param, 0, dword);
                }
                self.sent.forget(true, param);
            }
            // SAFETY: an open list with everything set.
            _ => {
                list.note_gpu_work();
                unsafe { list.list.Dispatch(x, y, z) }
            }
        }
        if x != 0 && y != 0 && z != 0 {
            if let Some(prior) = fog {
                self.smooth_fog(list, p, prior);
            }
            self.phone_light(list, p);
            if (crate::lamp_trace::active() || crate::headlights::enabled())
                && let Some(stage) = p.stages.first()
                && stage.shader.hash == crate::lamp_trace::VISIBLE_BLOOM
                && let Some(&Root::Table(table)) = self.compute.get(1)
            {
                let t = stage.translated();
                if crate::lamp_trace::capture(list, t.replaced, &t.used, table, [x, y, z]) {
                    self.after_foreign(list);
                }
            }
        }
        note_rt_source(p, "direct");
        crate::lighting::after_dispatch(list, p);
        crate::lighting_probe::after(list, probe);
        if crate::lighting_probe::guard::enabled()
            && p.stages.first().is_some_and(|s| s.shader.hash == crate::lighting_probe::guard::TEMPORAL)
            && crate::lighting_probe::stats::ready()
        {
            crate::lighting_probe::guard::clear(list);
        }
        #[cfg(feature = "diagnostics")]
        crate::passrec::after(list, recorded);
        #[cfg(feature = "diagnostics")]
        self.note_views(list, true, None);
        if ambient == Some(crate::ambient::Role::Radiance) && self.ambient(list, p, crate::ambient::Role::Radiance) {
            self.host_compute_lost();
        }
        DISPATCHED.add(1);
    }

    /// After a dispatch of `p`, one of the title's programs the stand-in for the traced indirect
    /// light follows (`crate::ambient`, `role`), or in place of it (the resolve): the views it
    /// takes, from the tables the dispatch reads, and two slots of the bound view heap for its own. Whether it recorded anything
    /// (it set its own compute root signature and pipeline then).
    fn ambient(&mut self, list: &HostList, p: &HostPipeline, role: crate::ambient::Role) -> bool {
        use crate::ambient::{DEPTH, LIGHT, RADIANCE, Role};
        if !crate::ambient::ready(role) {
            return false;
        }
        let Some(t) = p.stages.first().map(|s| s.translated()) else {
            return false;
        };
        // The title's view at a place the program reads as `kind`.
        let roots = self.roots_ref(true);
        let view_at = |kind: ResourceType, (slot, offset): (u8, u32)| {
            t.used.iter().find(|u| u.kind == kind && u.root == RootType::Table && (u.slot, u.table_offset_dwords) == (slot, offset))?;
            let Some(&Root::Table(table)) = roots.get(usize::from(slot)) else {
                return None;
            };
            crate::descriptor::view(table.checked_add(u64::from(offset) * 4)?)
        };
        let at = if role == Role::Resolve { LIGHT } else { RADIANCE };
        let Some(image) = crate::ambient::image(role, view_at(ResourceType::Uav, at).as_ref()) else {
            return false;
        };
        let depth = match role {
            Role::Resolve => match crate::ambient::depth(view_at(ResourceType::Srv, DEPTH).as_ref(), image.size) {
                Some(depth) => Some(depth),
                None => return false,
            },
            Role::Radiance => None,
        };
        let mut others: Vec<crate::ambient::Seen> = Vec::new();
        if role == Role::Resolve {
            for u in t.used.iter().filter(|u| u.kind == ResourceType::Uav && u.root == RootType::Table) {
                let view = view_at(ResourceType::Uav, (u.slot, u.table_offset_dwords));
                if let Some(other) = view.as_ref().and_then(crate::ambient::other_image)
                    && !std::iter::once(&image).chain(&others).any(|s| std::sync::Arc::ptr_eq(&s.texture, &other.texture))
                {
                    others.push(other);
                }
            }
        }
        let Some(heap) = (self.heaps[0] != 0).then(|| crate::descriptor::heap(self.heaps[0] as This)) else {
            return false;
        };
        let Some(host) = heap.host() else {
            return false;
        };
        let heap_key = std::ptr::from_ref(heap) as usize;
        let (Some(srv), Some(uav)) = (self.single(heap_key, host), self.single(heap_key, host)) else {
            once!("indirect light's stand-in: no free slot in the view heap, not run");
            return false;
        };
        let slots = [srv, uav].map(|i| (host.cpu(i), host.gpu_handle(i)));
        // Acquire every descriptor before changing the pipeline. On exhaustion
        // the original resolve must still produce its complete set of outputs.
        let mut wipes = Vec::with_capacity(others.len());
        for other in others {
            let Some(i) = self.single(heap_key, host) else { return false };
            wipes.push((other, (host.cpu(i), host.gpu_handle(i))));
        }
        if !crate::ambient::after(list, role, &image, depth.as_ref(), slots) {
            return false;
        }
        crate::ambient::wipe(list, &wipes);
        true
    }

    /// With the pass recorder on (`crate::passrec`), before an execution of
    /// the bound pipeline (`what`: the command as recorded): what it reads
    /// is recorded, and what [`crate::passrec::after`] copies of what it
    /// writes.
    #[cfg(feature = "diagnostics")]
    fn record_before(
        &self,
        list: &HostList,
        compute: bool,
        what: impl FnOnce() -> String,
    ) -> Option<crate::passrec::Token> {
        if !crate::passrec::on() {
            return None;
        }
        let p = crate::pipeline::host_pipeline(self.pipeline as This)?;
        let (targets, depth): (&[usize], _) = if compute {
            (&[], None)
        } else {
            (
                &self.targets,
                Some((self.depth, self.depth_state != DEPTH_READ)),
            )
        };
        crate::passrec::before(
            list,
            p,
            what,
            || self.record_views(p, compute),
            targets,
            depth,
        )
    }

    /// The views the tables of `p`'s stages name, as the title's records
    /// have them now: each table's entries the stage names and those it
    /// picks by a root constant (a range of several views is named by its
    /// first; a view the program reaches by a heap index it computes is not
    /// here).
    fn record_views(&self, p: &HostPipeline, compute: bool) -> Vec<crate::lighting_probe::Named> {
        let roots = self.roots_ref(compute);
        let mut out = Vec::new();
        for stage in &p.stages {
            for table_plan in &stage.plan.tables {
                let Some(&Root::Table(table)) = roots.get(usize::from(table_plan.slot)) else {
                    continue;
                };
                let mut entries: Vec<u32> = table_plan
                    .named
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| n.is_some())
                    .map(|(k, _)| k as u32)
                    .collect();
                for index in &table_plan.indexed {
                    let constant = self.user_value(
                        compute,
                        index.constant_slot,
                        RootType::Constants,
                        index.constant_dword,
                    );
                    entries.push(index.byte_offset.wrapping_add(constant << index.shift) / 32);
                }
                if table_plan.slot == 0 && crate::lighting::gather(&stage.shader.hash)
                    && crate::lighting_probe::enabled() {
                    // The atlas is indexed through a table word even when not statically named.
                    entries.push(79);
                }
                if table_plan.slot == 1 && stage.shader.hash == crate::lighting_probe::guard::TEMPORAL
                    && crate::lighting_probe::borg::requested() && crate::flash::monitor()
                {
                    entries.extend(crate::lighting_probe::borg::ENTRIES);
                }
                if table_plan.slot == 1 && crate::lighting_probe::budget::enabled() {
                    entries.extend(crate::lighting_probe::budget::entries(&stage.shader.hash));
                }
                if crate::lighting_probe::chain_enabled() && table_plan.slot == 1 {
                    match stage.shader.hash.as_str() {
                        "8cb27ccf2d50c606" => entries.extend(6..=14),
                        "6bb493a39685ddcc" => entries.extend(10..=14),
                        "51b2cf55e244b3f5" => entries.extend([1,2]),
                        "34fb51b8a0312e82" => entries.extend([1,3,4,5,9,10,11,12,15,16,17,19,20,22,24,26,28]),
                        "940c2635dc1312f4" | "2dc364df5d3278b8" => entries.extend([11,12,13,14,15,16,18]),
                        "17e736204a05a105" => entries.extend([3,4,6]),
                        "f22a76fcb967ee59" => entries.extend([11,12]),
                        "f607780aa8e502d0" if crate::lighting_probe::trace::enabled() => {
                            entries.extend([0,2,5,6]);
                        }
                        _ => {}
                    }
                }
                if crate::lighting_probe::chain_enabled() && table_plan.slot == 0
                    && stage.shader.hash == "34fb51b8a0312e82" { entries.extend([23,38]); }
                if crate::lighting_probe::chain_enabled() && (crate::lighting_probe::trace::enabled() ||
                    matches!(stage.shader.hash.as_str(),"51b2cf55e244b3f5"|"11eeb27c2d15980d"|"17e736204a05a105"|"8cb27ccf2d50c606")) {
                    entries.extend(stage.translated().used.iter()
                        .filter(|u|u.root==RootType::Table && u.slot==table_plan.slot && u.table_offset_dwords%8==0 && u.kind==jaxe_shader::ResourceType::Uav)
                        .map(|u|u.table_offset_dwords/8));
                }
                entries.sort_unstable();
                entries.dedup();
                for k in entries.into_iter().filter(|&k| k < LIST_MOST) {
                    if let Some(view) = crate::descriptor::view(table + u64::from(k) * 32) {
                        out.push(crate::lighting_probe::Named {
                            stage: stage.shader.stage,
                            slot: table_plan.slot,
                            entry: k,
                            view,
                        });
                    }
                }
            }
        }
        out
    }

    /// Before a draw in a frame whose targets are dumped: the grid of
    /// pixels of its first target (`capture::probe_cells`), read now or as
    /// the draw before it on this list left it. With the draw's line in the
    /// frame's operations, for [`State::cells_after`].
    #[cfg(feature = "diagnostics")]
    fn cells_before(&self, list: &HostList) -> Option<(u64, usize, u64)> {
        let target = *self.targets.first()?;
        let texture = crate::resource::host_made(target as This)?;
        let (on, of, slot) = CELLS_READ.with(std::cell::Cell::get);
        let before = if on == std::ptr::from_ref(list) as usize && of == target {
            slot
        } else {
            crate::capture::probe_cells(&list.list, texture)?
        };
        Some((crate::capture::last_op(), target, before))
    }

    /// After the draw [`State::cells_before`] was called for: reads the
    /// grid again and notes the two for the frame's `frame-<n>-cells.txt`.
    #[cfg(feature = "diagnostics")]
    fn cells_after(&self, list: &HostList, before: Option<(u64, usize, u64)>) {
        CELLS_READ.with(|c| c.set((0, 0, 0)));
        let Some((op, target, before)) = before else {
            return;
        };
        let Some(texture) = crate::resource::host_made(target as This) else {
            return;
        };
        let Some(after) = crate::capture::probe_cells(&list.list, texture) else {
            return;
        };
        crate::capture::cells_of_draw(op, target, before, after);
        CELLS_READ.with(|c| c.set((std::ptr::from_ref(list) as usize, target, after)));
    }

    /// With `JAXE_DUMP_DRAW_BYTES`, in a frame whose targets are dumped,
    /// after the draw's line in the frame's operations and before the draw:
    /// for each stage whose hash the switch names, the views its program
    /// reads, with where the host holds each one's bytes, to
    /// `capture::draw_bytes` (`frame-<n>-bytes.txt`).
    ///
    /// `arguments`: an indirect execution's record, read with the first
    /// named stage. Of a dispatch only that is read.
    #[cfg(feature = "diagnostics")]
    fn draw_bytes(&self, list: &HostList, arguments: Option<crate::capture::ByteView>) {
        let Some(wanted) = crate::capture::bytes_wanted() else {
            return;
        };
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return;
        };
        let mut arguments = arguments;
        // (The draw's line: the dump's own wait adds one.)
        let op = crate::capture::last_op();
        for stage in &p.stages {
            let hash = stage.shader.hash.to_ascii_lowercase();
            let mut entries = wanted
                .iter()
                .filter(|w| hash.starts_with(w.hash.as_str()))
                .peekable();
            if entries.peek().is_none() {
                continue;
            }
            let follows: Vec<&crate::capture::Follow> = entries.flat_map(|w| &w.follows).collect();
            let (notes, mut views) = if p.compute {
                (
                    vec!["a dispatch: only its arguments are read".to_owned()],
                    Vec::new(),
                )
            } else {
                self.bytes_of(stage, &follows)
            };
            if let Some(arguments) = arguments.take() {
                views.insert(0, arguments);
            }
            crate::capture::draw_bytes(list, op, stage.shader.hash.clone(), notes, views);
        }
    }

    /// [`State::draw_bytes`] for one stage of a draw: lines for what is not
    /// read, and the views to read (each with its name in the op record,
    /// its title address, and the host buffer and offset holding its bytes
    /// as the bind found them, or why none is read). Then, per follow, the
    /// source's word and the target's bytes at the offset it gives, or the
    /// bytes of the view its heap pick names.
    #[cfg(feature = "diagnostics")]
    fn bytes_of(
        &self,
        stage: &crate::pipeline::host::Stage,
        follows: &[&crate::capture::Follow],
    ) -> (Vec<String>, Vec<crate::capture::ByteView>) {
        use crate::capture::ByteView;
        // The host buffer, the offset in it, what it is, and the bytes of
        // it from there that hold the view's memory; or why none is read.
        type Host = Result<(ID3D12Resource, u64, String, u64), String>;
        let t = stage.translated();
        let mut notes = Vec::new();
        if t.host.root_srvs.contains(&jaxe_shader::emit::SLOT_MEMORY) {
            notes.push("reads title memory by address too: those reads are not listed".to_owned());
        }
        if t.host.root_srvs.contains(&jaxe_shader::emit::SLOT_STRIDES) {
            notes.push("picks buffers from the view heap by index too: only those user data names are listed".to_owned());
        }
        // A host copy at a title address: its buffer and the address's
        // offset there.
        let copy_at =
            |s: &crate::shadow::Shadow, address: u64| -> (ID3D12Resource, u64, String, u64) {
                // SAFETY: a live buffer.
                let base = unsafe { s.buffer.GetGPUVirtualAddress() };
                let what = format!("copy {} {}", s.id(), s.placement());
                (
                    s.buffer.clone(),
                    s.gpu(address) - base,
                    what,
                    s.left(address),
                )
            };
        // A buffer view's host bytes: the copy the slot's making finds.
        let buffer_view = |view: &View| -> Option<(u64, u64, Host)> {
            let (address, len) = crate::descriptor::host::buffer_range(view)?;
            let host = match crate::descriptor::host::buffer_copy(view) {
                Some((s, a, _)) => Ok(copy_at(&s, a)),
                None if len == 0 => Err("an empty view".to_owned()),
                None => Err("no host copy".to_owned()),
            };
            Some((address, len, host))
        };
        // (name, title address, view bytes if known, host)
        let mut base: Vec<(String, u64, Option<u64>, Host)> = Vec::new();
        for (views, what) in [
            (&stage.root_cbvs, "cbv"),
            (&stage.root_srvs, "srv"),
            (&stage.root_uavs, "uav"),
        ] {
            for &(slot, _) in views {
                if slot >= jaxe_shader::emit::sites::SLOT_RTAS {
                    continue;
                }
                let name = format!("root{slot} {what}");
                let Some(&Root::View(address, size)) = self.roots_ref(false).get(usize::from(slot))
                else {
                    notes.push(format!("{name}: not set"));
                    continue;
                };
                if crate::shadow::in_null_page(address) {
                    notes.push(format!(
                        "{name} {address:#x}: a null address (a buffer of zeros)"
                    ));
                    continue;
                }
                let block = self
                    .upload_blocks
                    .iter()
                    .find(|b| b.start <= address && address - b.start < b.len);
                let host: Host = match block {
                    // A view inside a block the list handed out: the
                    // block's bytes in the list's upload memory.
                    Some(UploadBlock { start, len, copy: Some((buffer, offset, gpu)) })
                        if what != "uav" && (what == "srv" || (gpu + address - start) % 256 == 0) =>
                    {
                        let into = address - start;
                        Ok((buffer.clone(), offset + into, "list upload block".to_owned(), len - into))
                    }
                    Some(UploadBlock { copy: None, .. }) if what != "uav" => {
                        Err("in a list upload block not yet copied".to_owned())
                    }
                    _ => match crate::shadow::find(address, 1) {
                        None => Err("no host copy".to_owned()),
                        // A root constant view not on 256 bytes of a copy
                        // the GPU does not own: filled in scratch (`root_view`).
                        Some(s) if what == "cbv" && s.gpu(address) % 256 != 0 && !s.owned() => Err(
                            "constants not on 256 bytes of their copy: filled from title memory into list scratch at \
                             submission"
                                .to_owned(),
                        ),
                        Some(s) => Ok(copy_at(&s, address)),
                    },
                };
                base.push((name, address, (size != 0).then_some(size), host));
            }
        }
        for u in t
            .used
            .iter()
            .filter(|u| u.root == RootType::Table && u.kind != ResourceType::Sampler)
        {
            let kind = format!("{:?}", u.kind).to_ascii_lowercase();
            let name = format!("s{}+{} {kind}", u.slot, u.table_offset_dwords);
            let Some(Root::Table(table)) = self.roots_ref(false).get(usize::from(u.slot)) else {
                notes.push(format!("{name}: table not set"));
                continue;
            };
            match crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4) {
                None => notes.push(format!("{name}: no view in the title's slot")),
                Some(View::Constant(address, size)) => {
                    let len = u64::from(size);
                    let on_card = crate::shadow::find(address, len).filter(|s| {
                        let (a, end) = (address as usize, (address + len) as usize);
                        (crate::host::late()
                            && crate::host::flights_write(a, end)
                            && !s.writes_stay()
                            && crate::host::flights_write_only(s, a, end))
                            || ((crate::regions::owned(a, size as usize)
                                || crate::pieces::holds(address, len))
                                && s.owned())
                    });
                    let host = match on_card {
                        // Copied on the card from its host copy, on the list.
                        Some(s) => Ok(copy_at(&s, address)),
                        None => Err(
                            "constants: filled from title memory into list scratch at submission"
                                .to_owned(),
                        ),
                    };
                    base.push((name, address, Some(len), host));
                }
                Some(view) => {
                    if let Some((address, len, host)) = buffer_view(&view) {
                        base.push((name, address, Some(len), host));
                    }
                }
            }
        }
        // User data that names a slot of the view heap holding a buffer
        // view (as the op record reads them).
        let heap = (self.heaps[0] != 0).then(|| crate::descriptor::heap(self.heaps[0] as This));
        for u in &t.host.user_data {
            if let RootType::Other(_) = u.root {
                continue;
            }
            let v = self.user_value(false, u.slot, u.root, u.dword);
            let index = if u.root == RootType::Table { v / 32 } else { v };
            let Some(view) = heap
                .and_then(|h| h.handle(index))
                .and_then(crate::descriptor::view)
            else {
                continue;
            };
            if let Some((address, len, host)) = buffer_view(&view) {
                base.push((
                    format!("u{} heap slot {index}", u.index),
                    address,
                    Some(len),
                    host,
                ));
            }
        }
        // The host side of the bytes `by` past a view's first.
        let shift = |host: &Host, by: u64| -> Host {
            match host.clone()? {
                (_, _, what, left) if by >= left => Err(format!(
                    "{what}: {by:#x} is past the bytes it holds ({left:#x})"
                )),
                (buffer, offset, what, left) => Ok((buffer, offset + by, what, left - by)),
            }
        };
        let mut views: Vec<ByteView> = base
            .iter()
            .map(|(name, address, len, host)| ByteView {
                label: name.clone(),
                address: *address,
                // A view of unknown length: its first 128 bytes.
                len: len.unwrap_or(128).min(crate::capture::BYTES_SLOT),
                note: len.map(|l| format!("view {l:#x}")).unwrap_or_default(),
                host: host.clone(),
            })
            .collect();
        let named = |n: &str| base.iter().find(|b| b.0.split(' ').next() == Some(n));
        // `len` bytes of a view from byte `by`, in pieces of what one read
        // holds.
        let pieces = |views: &mut Vec<ByteView>,
                      label: &str,
                      note: String,
                      address: u64,
                      host: &Host,
                      by: u64,
                      len: u64| {
            const PIECE: u64 = 128;
            for at in (0..len).step_by(PIECE as usize) {
                views.push(ByteView {
                    label: if at == 0 {
                        label.to_owned()
                    } else {
                        format!("{label} +{at:#x}")
                    },
                    address: address.wrapping_add(by + at),
                    len: (len - at).min(PIECE),
                    note: if at == 0 { note.clone() } else { String::new() },
                    host: shift(host, by + at),
                });
            }
        };
        for f in follows {
            if let Some(pick) = &f.pick {
                let spec = format!("heap@{}", f.source);
                let Some(u) = t
                    .host
                    .user_data
                    .iter()
                    .find(|u| u.index == pick.user && !matches!(u.root, RootType::Other(_)))
                else {
                    notes.push(format!("{spec}: the program has no such user data"));
                    continue;
                };
                let v = u64::from(self.user_value(false, u.slot, u.root, u.dword));
                let slot = v & pick.slot_mask;
                let picked = heap
                    .and_then(|h| h.handle(slot as u32))
                    .and_then(crate::descriptor::view)
                    .and_then(|view| buffer_view(&view));
                let Some((address, len, host)) = picked else {
                    notes.push(format!(
                        "{spec}: value {v:#x}, heap slot {slot} holds no buffer view"
                    ));
                    continue;
                };
                let by = ((v >> pick.shift) & pick.element_mask).wrapping_mul(f.scale);
                let note = format!(
                    "value {v:#x}: heap slot {slot}, view {address:#x} of {len:#x} bytes, from byte {by:#x}{}",
                    if by >= len { ", past its end" } else { "" }
                );
                pieces(&mut views, &spec, note, address, &host, by, f.len);
                continue;
            }
            let mut spec = format!("{}@{}.{}", f.target, f.source, f.word);
            if f.shift != 0 {
                spec.push_str(&format!(">>{}", f.shift));
            }
            if f.mask != u64::from(u32::MAX) {
                spec.push_str(&format!("&{}", f.mask));
            }
            spec.push_str(&format!("*{}", f.scale));
            if f.count != 1 {
                spec.push_str(&format!("^{}/{}", f.count, f.stride));
            }
            let Some(source) = named(&f.source) else {
                notes.push(format!("{spec}: the program reads no such view"));
                continue;
            };
            // `None`: the heap slot the value names (`slot@`).
            let target = if f.target == "slot" {
                None
            } else {
                let Some(target) = named(&f.target) else {
                    notes.push(format!("{spec}: the program reads no such view"));
                    continue;
                };
                Some(target)
            };
            // Per heap slot named, the elements that name it.
            let mut slots: std::collections::BTreeMap<u64, Vec<u64>> =
                std::collections::BTreeMap::new();
            let (mut spent, mut unreadable) = (0u64, 0u64);
            for e in 0..f.count {
                let at = e * f.stride + f.word * 4;
                let past = source.2.is_some_and(|l| at + 4 > l);
                if past && f.count > 1 {
                    notes.push(format!(
                        "{spec}: element {e} on is past the source view's end"
                    ));
                    break;
                }
                if f.count == 1 && target.is_some() {
                    views.push(ByteView {
                        label: format!("{} word {}", f.source, f.word),
                        address: source.1 + at,
                        len: 4,
                        note: if past {
                            "past the view's end".to_owned()
                        } else {
                            String::new()
                        },
                        host: shift(&source.3, at),
                    });
                }
                let mut word = [0u8; 4];
                if !crate::host::read_title((source.1 + at) as *const u8, &mut word) {
                    unreadable += 1;
                    continue;
                }
                let word = u64::from(u32::from_le_bytes(word));
                let by = ((word >> f.shift) & f.mask).wrapping_mul(f.scale);
                let Some(target) = target else {
                    slots.entry(by).or_default().push(e);
                    continue;
                };
                if spent + f.len > crate::capture::FOLLOW_MOST {
                    notes.push(format!("{spec}: elements from {e} on not read (more than the bytes one follow reads)"));
                    break;
                }
                spent += f.len;
                let note = format!(
                    "word {word:#x} -> {by:#x} into the view{}",
                    if target.2.is_some_and(|l| by >= l) {
                        ", past its end"
                    } else {
                        ""
                    }
                );
                let label = if f.count == 1 {
                    format!("{}@{}.{}", f.target, f.source, f.word)
                } else {
                    format!("{}@{}.{}[{e}]", f.target, f.source, f.word)
                };
                pieces(&mut views, &label, note, target.1, &target.3, by, f.len);
            }
            if unreadable > 0 {
                notes.push(format!(
                    "{spec}: the source's word is unreadable in {unreadable} element(s)"
                ));
            }
            let view_heap = self
                .heaps
                .iter()
                .filter(|&&h| h != 0)
                .map(|&h| crate::descriptor::heap(h as This))
                .find(|h| !h.samplers());
            for (index, elements) in &slots {
                let mut named_by: Vec<String> =
                    elements.iter().take(8).map(u64::to_string).collect();
                if elements.len() > 8 {
                    named_by.push(format!("and {} more", elements.len() - 8));
                }
                let what = match (u32::try_from(*index), view_heap) {
                    (Err(_), _) => "past any heap".to_owned(),
                    (_, None) => "no view heap set".to_owned(),
                    (Ok(index), Some(h)) => match h.host() {
                        Some(host) => host.describe_pick(index, h.handle(index)),
                        None => "the view heap has no host heap".to_owned(),
                    },
                };
                notes.push(format!(
                    "{spec}: heap slot {index} (named by {} element(s): {}): {what}",
                    elements.len(),
                    named_by.join(" ")
                ));
            }
        }
        (notes, views)
    }

    /// What a draw or dispatch runs, for the device-removed report of a
    /// build without diagnostics (`HostList::note_program`): its kind and
    /// the pipeline, whose name is its programs'.
    #[cfg(not(feature = "diagnostics"))]
    fn program_text(&self, kind: &str) -> String {
        match crate::pipeline::host_pipeline(self.pipeline as This) {
            Some(p) => format!("{kind} {}", p.name),
            None => kind.to_owned(),
        }
    }

    /// What a draw or dispatch runs, for the device-removed report
    /// (diagnostics): the pipeline, then per stage the user data it gets
    /// (with the view at that heap index, if one is), the host addresses
    /// of its root views and the views its tables name.
    #[cfg(feature = "diagnostics")]
    fn op_text(&self, kind: String, compute: bool) -> String {
        use std::fmt::Write;
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return kind;
        };
        let mut text = format!("{kind} {}", p.name);
        // What it draws into (a dispatch writes through its views below).
        if !compute {
            let described = |t: usize| {
                crate::resource::host_made(t as This).map(|r| {
                    // SAFETY: a live resource.
                    let d = unsafe { r.GetDesc() };
                    format!("{t:#x} {}x{} f{}", d.Width, d.Height, d.Format.0)
                })
            };
            let targets: Vec<String> = self.targets.iter().filter_map(|&t| described(t)).collect();
            let _ = write!(
                text,
                " targets {targets:?} depth {:?} state [{}]",
                described(self.depth),
                p.state
            );
            // The title's scissor and viewport at this draw (the first of
            // each): the title draws what it sees through a
            // portal (a window, from inside a room) under the portal's
            // rectangle, and the listing did not say which draws those are.
            if let Some(r) = self.scissors.first() {
                let _ = write!(
                    text,
                    " scissor [{} {} {} {}]",
                    r.left, r.top, r.right, r.bottom
                );
            }
            if let Some(v) = self.viewports.first() {
                let _ = write!(
                    text,
                    " viewport [{} {} {} {} depth {}..{}]",
                    v.TopLeftX, v.TopLeftY, v.Width, v.Height, v.MinDepth, v.MaxDepth
                );
            }
        }
        let views = (self.heaps[0] != 0)
            .then(|| crate::descriptor::heap(self.heaps[0] as This).host())
            .flatten();
        for stage in &p.stages {
            let t = stage.translated();
            let _ = write!(text, " | {}:", stage.shader.hash);
            for u in &t.host.user_data {
                let v = match u.root {
                    RootType::Other(kind) => self.host_word(compute, kind, u.slot, u.dword, None),
                    _ => self.user_value(compute, u.slot, u.root, u.dword),
                };
                let _ = write!(text, " u{}={v:#x}", u.index);
                let index = if u.root == RootType::Table { v / 32 } else { v };
                if let Some(slot) = views.and_then(|h| h.describe_slot(index)) {
                    let _ = write!(text, " [heap {index}: {slot}]");
                }
            }
            for &(slot, _) in stage
                .root_cbvs
                .iter()
                .chain(&stage.root_srvs)
                .chain(&stage.root_uavs)
            {
                if let Some(Root::View(address, _)) = self.roots_ref(compute).get(usize::from(slot))
                {
                    let host = crate::shadow::find(*address, 1)
                        .map(|s| (s.gpu(*address), s.left(*address)));
                    let _ = write!(text, " root{slot}={address:#x} host {host:#x?}");
                }
            }
        }
        let _ = write!(text, " tables {:?}", self.reads(compute));
        let _ = write!(
            text,
            " {{mem {}}}",
            self.placements(&kind, compute).join(",")
        );
        // The timing run's slowest programs: everything they bind, said in
        // the report (`crate::copystat::where_wanted`).
        if crate::host::timing_run()
            && let Some(key) = crate::copystat::where_wanted(&text)
        {
            crate::copystat::where_note(key, self.where_text(&kind, compute));
        }
        text
    }

    /// `JAXE_WATCH_PICKS` (`crate::pickwatch`): for a stage of `p` that
    /// is the watched program, the slots it picks by the indices in its
    /// table, each with what the host heap holds there now, and the four
    /// floats of its constants.
    #[cfg(feature = "diagnostics")]
    fn watch_picks(&self, p: &HostPipeline, compute: bool) {
        use crate::pickwatch;
        let Some(w) = pickwatch::wanted() else { return };
        if self.heaps[0] == 0 {
            return;
        }
        let heap = crate::descriptor::heap(self.heaps[0] as This);
        let Some(host) = heap.host() else { return };
        // The view the listing names `s<slot>+<dword>`.
        let named = |(slot, dword): pickwatch::Named| match self
            .roots_ref(compute)
            .get(usize::from(slot))
        {
            Some(&Root::Table(table)) => crate::descriptor::view(table + u64::from(dword) * 4),
            _ => None,
        };
        for stage in &p.stages {
            let program = stage.shader.hash.to_string();
            if !program.starts_with(&w.hash) {
                continue;
            }
            let t = stage.translated();
            let Some(u) = t.host.user_data.iter().find(|u| u.index == w.user) else {
                continue;
            };
            let offset = match u.root {
                RootType::Other(kind) => self.host_word(compute, kind, u.slot, u.dword, None),
                _ => self.user_value(compute, u.slot, u.root, u.dword),
            };
            let Some(View::Placed(_, _, desc)) = named(w.heap_view) else {
                continue;
            };
            let table = (u64::from(desc[10]) | u64::from(desc[11]) << 32) + u64::from(offset);
            for &at in &w.offsets {
                let Some(slot) = pickwatch::peek::<u32>(table + u64::from(at)) else {
                    continue;
                };
                let handle = heap.handle(slot);
                if pickwatch::pick_changed(table, at, slot, host.pick_key(slot, handle)) {
                    pickwatch::say_pick(
                        &program,
                        table,
                        at,
                        slot,
                        &host.describe_pick(slot, handle),
                    );
                }
            }
            // The floats' view: constants, or a buffer view (the glass reads
            // them from the first record of a buffer view of its draw).
            let floats_at = w.constants.and_then(|(view, byte)| {
                let address = match named(view)? {
                    View::Constant(address, _) => address,
                    view => crate::descriptor::host::buffer_range(&view)?.0,
                };
                Some(address + u64::from(byte))
            });
            if let Some(at) = floats_at
                && let Some(values) = pickwatch::peek::<[f32; 4]>(at)
            {
                pickwatch::floats(&program, table, values);
            }
        }
    }

    /// The heap of the element stride table of the bound view heap
    /// ([`jaxe_shader::emit::SLOT_STRIDES`]; diagnostics).
    #[cfg(feature = "diagnostics")]
    fn strides_heap(&self) -> Option<String> {
        let heap = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())?;
        Some(crate::host::heap_kind(heap.host()?.strides_buffer()?))
    }

    /// Everything a command binds, for the timing run's report on the
    /// slowest programs (diagnostics): the command (group counts of a
    /// dispatch; an indirect one's arguments are the card's, written
    /// before it runs, and are not read here), then per stage its root
    /// views and the views its tables name, each with the title range, the
    /// host copy's range and placement ([`crate::shadow::Shadow::placement`])
    /// and the heap its buffer was made in, whether the program may write
    /// it, textures with their size and heap; our directory of title memory
    /// by address with what it numbers, our fault notes and stride table;
    /// a draw's vertex and index buffers.
    #[cfg(feature = "diagnostics")]
    fn where_text(&self, kind: &str, compute: bool) -> String {
        use std::fmt::Write;
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return format!("{kind}: no host pipeline");
        };
        let copy = |s: &crate::shadow::Shadow| {
            let (start, len) = s.span();
            format!(
                "copy {start:#x}+{len:#x} {} {}{}",
                s.placement(),
                crate::host::heap_kind(&s.buffer),
                if s.writes_pending() {
                    " (shader writes pending)"
                } else {
                    ""
                }
            )
        };
        let texture = |r: This| {
            crate::resource::host_made(r).map(|t| {
                // SAFETY: a live resource.
                let d = unsafe { t.GetDesc() };
                format!(
                    "texture dim {} {}x{}x{} mips {} f{} {}",
                    d.Dimension.0,
                    d.Width,
                    d.Height,
                    d.DepthOrArraySize,
                    d.MipLevels,
                    d.Format.0,
                    crate::host::heap_kind(t)
                )
            })
        };
        let mut text = format!("{kind} {}", p.name);
        for stage in &p.stages {
            let t = stage.translated();
            let _ = write!(
                text,
                " | {}: stores {} stores-by-address {}",
                stage.shader.hash, t.stores, t.stores_by_address
            );
            if t.host.root_srvs.contains(&jaxe_shader::emit::SLOT_MEMORY) {
                let _ = write!(
                    text,
                    "; reads title memory by address: {}",
                    crate::memory::where_text()
                );
            }
            if t.host.root_srvs.contains(&jaxe_shader::emit::SLOT_STRIDES) {
                let _ = write!(
                    text,
                    "; picks buffers from the view heap by index (any buffer view of the heap; not listed), stride table {}",
                    self.strides_heap().unwrap_or_else(|| "none".into())
                );
            }
            for (views, what) in [
                (&stage.root_cbvs, "cbv"),
                (&stage.root_srvs, "srv"),
                (&stage.root_uavs, "uav (written)"),
            ] {
                for &(slot, _) in views {
                    if slot >= jaxe_shader::emit::sites::SLOT_RTAS {
                        continue;
                    }
                    match self.roots_ref(compute).get(usize::from(slot)) {
                        Some(&Root::View(address, size)) => {
                            let host = crate::shadow::find(address, 1)
                                .map(|s| copy(&s))
                                .unwrap_or_else(|| "no copy".into());
                            let _ = write!(
                                text,
                                "; root {slot} {what} {address:#x} size {size:#x}: {host}"
                            );
                        }
                        _ => {
                            let _ = write!(text, "; root {slot} {what} not set");
                        }
                    }
                }
            }
            for u in t
                .used
                .iter()
                .filter(|u| u.root == RootType::Table && u.kind != ResourceType::Sampler)
            {
                let Some(Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot))
                else {
                    let _ = write!(
                        text,
                        "; table {}+{} {:?} not set",
                        u.slot, u.table_offset_dwords, u.kind
                    );
                    continue;
                };
                let view = crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4);
                let what = match &view {
                    None => "no view".to_owned(),
                    Some(View::Constant(address, size)) => {
                        format!("constants {address:#x} size {size:#x} (scratch: up)")
                    }
                    Some(v) => match crate::descriptor::host::buffer_copy(v) {
                        Some((s, address, len)) => {
                            format!("buffer {address:#x} size {len:#x}: {}", copy(&s))
                        }
                        None => match v {
                            View::Shader(r, _) | View::Unordered(r, ..) => {
                                texture(*r as This).unwrap_or_else(|| describe(Some(v)))
                            }
                            _ => describe(Some(v)),
                        },
                    },
                };
                let written = matches!(
                    view,
                    Some(View::Unordered(..)) | Some(View::Placed(true, ..))
                );
                let _ = write!(
                    text,
                    "; table {}+{} {:?}{}: {what}",
                    u.slot,
                    u.table_offset_dwords,
                    u.kind,
                    if written { " (written)" } else { "" }
                );
            }
        }
        if !compute {
            for (slot, v) in self.vertex.iter().enumerate() {
                if p.slots & 1 << slot != 0 && v.address != 0 {
                    let host = crate::shadow::find(v.address, u64::from(v.size.max(1)))
                        .map(|s| copy(&s))
                        .unwrap_or_else(|| "no copy".into());
                    let _ = write!(
                        text,
                        "; vertex {slot} {:#x} size {:#x}: {host}",
                        v.address, v.size
                    );
                }
            }
            if kind.starts_with("indexed") {
                let host =
                    crate::shadow::find(self.index.address, u64::from(self.index.size.max(1)))
                        .map(|s| copy(&s))
                        .unwrap_or_else(|| "no copy".into());
                let _ = write!(
                    text,
                    "; index {:#x} size {:#x}: {host}",
                    self.index.address, self.index.size
                );
            }
            for &t in &self.targets {
                if let Some(d) = texture(t as This) {
                    let _ = write!(text, "; target {d}");
                }
            }
            if let Some(d) = texture(self.depth as This) {
                let _ = write!(text, "; depth {d}");
            }
        }
        text
    }

    /// Where the buffer memory a command reads lives (diagnostics, for the
    /// timing run's sums by placement, `crate::copystat`): for its root
    /// views, vertex and index buffers and the buffer views of its tables,
    /// each host copy's [`crate::shadow::Shadow::placement`], and "up" for
    /// constant buffer views of tables (filled in scratch memory, or on the
    /// card behind flights). Views picked by index from the heap are not
    /// looked at.
    #[cfg(feature = "diagnostics")]
    fn placements(&self, kind: &str, compute: bool) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        let mut add = |what: &'static str| {
            if !out.contains(&what) {
                out.push(what);
            }
        };
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return Vec::new();
        };
        for stage in &p.stages {
            // Our own buffers of a program that reads title memory by
            // address or picks buffers from the heap by index.
            let host = &stage.translated().host;
            if host.root_srvs.contains(&jaxe_shader::emit::SLOT_MEMORY) {
                match crate::memory::directory_in_pc() {
                    Some(true) => add("dir-pc"),
                    Some(false) => add("dir-card"),
                    None => {}
                }
            }
            if host.root_uavs.contains(&jaxe_shader::emit::SLOT_FAULTS) {
                add("faults-pc");
            }
            if host.root_srvs.contains(&jaxe_shader::emit::SLOT_STRIDES)
                && self.strides_heap().is_some_and(|h| h.contains("PC memory"))
            {
                add("strides-pc");
            }
            for &(slot, _) in stage
                .root_cbvs
                .iter()
                .chain(&stage.root_srvs)
                .chain(&stage.root_uavs)
            {
                if let Some(Root::View(address, _)) = self.roots_ref(compute).get(usize::from(slot))
                    && let Some(s) = crate::shadow::find(*address, 1)
                {
                    add(s.placement());
                }
            }
            for u in stage
                .translated()
                .used
                .iter()
                .filter(|u| u.root == RootType::Table && u.kind != ResourceType::Sampler)
            {
                let Some(Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot))
                else {
                    continue;
                };
                match crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4) {
                    Some(View::Constant(..)) => add("up"),
                    Some(view) => {
                        if let Some((s, _, _)) = crate::descriptor::host::buffer_copy(&view) {
                            add(s.placement());
                        }
                    }
                    None => {}
                }
            }
        }
        if !compute {
            for (slot, v) in self.vertex.iter().enumerate() {
                if p.slots & 1 << slot != 0
                    && v.address != 0
                    && let Some(s) = crate::shadow::find(v.address, u64::from(v.size.max(1)))
                {
                    add(s.placement());
                }
            }
            if kind.starts_with("indexed")
                && let Some(s) =
                    crate::shadow::find(self.index.address, u64::from(self.index.size.max(1)))
            {
                add(s.placement());
            }
        }
        out
    }

    /// Execute mesh work on the graphics queue, where a compute dispatch
    /// produces the vertex stream consumed immediately by the unpack VS.
    fn emulated_mesh(
        &mut self,
        list: &HostList,
        p: &HostPipeline,
        total: u32,
        indirect: Option<(u64, u64, [u32; 8])>,
        edits: &mut crate::mesh_emu::pairs::Edits<'_>,
    ) -> Result<(), MeshFailure> {
        use crate::mesh_emu::{RECORDS, Scratch, batches};
        let emu = p.mesh_emu.as_ref().ok_or(MeshFailure::Unstarted)?;
        let s = Scratch::get().ok_or(MeshFailure::Unstarted)?;
        let multi = indirect.is_some_and(|(_, _, params)| params[0] > 1);
        let mut cap = s.draw_capacity(emu.info.group_bytes(), multi);
        let indexed = s.indexed.as_ref().filter(|_| emu.indexed);
        if let Some(idx) = indexed {
            cap = cap.min(idx.capacity(emu.info.max_primitives));
        }
        let chunks = if indirect.is_some() { s.indirect_passes(cap) } else { 1 };
        if chunks > 1 {
            // Keep each continuation at the existing four-group boundary.
            cap &= !3;
        }
        if cap == 0 || chunks > s.command_slots {
            return Err(MeshFailure::Unstarted);
        }
        let layout = (s, cap, chunks);
        if let Some((args, counter, params)) = indirect && params[6] >= RECORDS {
            // Complete each batch and return scratch to COMMON before
            // replacing its commands. The count buffer is read on the GPU.
            for (i, batch) in batches(params, s.command_slots / chunks).enumerate() {
                let input = Some((args, counter, batch));
                self.emulated_mesh_batch(list, p, total, input, edits, layout, i == 0)?;
            }
            return Ok(());
        }
        self.emulated_mesh_batch(list, p, total, indirect, edits, layout, true)
    }

    fn emulated_mesh_batch(
        &mut self,
        list: &HostList,
        p: &HostPipeline,
        total: u32,
        indirect: Option<(u64, u64, [u32; 8])>,
        edits: &mut crate::mesh_emu::pairs::Edits<'_>,
        (s, cap, chunks): (&crate::mesh_emu::Scratch, u32, u32),
        first_batch: bool,
    ) -> Result<(), MeshFailure> {
        use crate::host::transition;
        use crate::mesh_emu::{ARG_BYTES, PAIR_ARGS};
        let emu = p.mesh_emu.as_ref().ok_or(MeshFailure::Unstarted)?;
        let indexed = s.indexed.as_ref().filter(|_| emu.indexed);
        let paired = indirect.is_some_and(|(_, _, params)| params[6] == PAIR_ARGS);
        let records = indirect.map_or(1, |(_, _, params)| params[0]);
        let l = &list.list;
        let common = D3D12_RESOURCE_STATE_COMMON;
        let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let srv = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        // The shared mesh signature also binds the argument buffer as an SRV.
        let input = if indirect.is_some() {
            srv | D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT
        } else {
            srv
        };
        list.note_gpu_work();
        let mark = |pass: &'static str| {
            if s.time_passes {
                crate::cardzones::mark(list, pass.as_ptr() as u64, || pass.into());
            }
            let label = || format!("{pass} {}", p.name);
            #[cfg(feature = "diagnostics")]
            list.note_op(label);
            #[cfg(not(feature = "diagnostics"))]
            list.note_program(label);
        };
        // SAFETY: all buffers and indirect signatures are held by process
        // scratch, and the draw count is bounded by the allocated stream.
        unsafe {
            let out = s.output.GetGPUVirtualAddress();
            let args_base = s.indirect.GetGPUVirtualAddress();
            // Direct work without a map never binds or reads the argument
            // resource. For indirect work PREP and output are independent.
            let use_args = !s.compact_commands || indirect.is_some() || emu.cs_map_param.is_some();
            if let Some((args, counter, mut params)) = indirect {
                params[2] = cap;
                params[3] = emu.info.max_primitives | (u32::from(emu.indexed) << 31);
                params[7] = chunks - 1;
                if s.compact_commands {
                    l.ResourceBarrier(&[
                        transition(&s.output, common, uav),
                        transition(&s.indirect, common, uav),
                    ]);
                } else {
                    l.ResourceBarrier(&[transition(&s.indirect, common, uav)]);
                }
                l.SetComputeRootSignature(&s.prep.0);
                l.SetPipelineState(&s.prep.1);
                l.SetComputeRoot32BitConstants(0, 8, params.as_ptr().cast(), 0);
                l.SetComputeRootShaderResourceView(1, args);
                l.SetComputeRootShaderResourceView(2, counter);
                l.SetComputeRootUnorderedAccessView(3, args_base);
                mark(crate::cardzones::MESH_PREP);
                l.Dispatch(1, 1, 1);
                self.host_roots[1] = 0;
                self.host_pipeline = 0;
            }
            let before = if indirect.is_some() { uav } else { common };
            if !use_args {
                l.ResourceBarrier(&[transition(&s.output, common, uav)]);
            } else if s.compact_commands && indirect.is_some() {
                l.ResourceBarrier(&[transition(&s.indirect, before, input)]);
            } else {
                l.ResourceBarrier(&[
                    transition(&s.indirect, before, input),
                    transition(&s.output, common, uav),
                ]);
            }
            // A failed bind can end the loop before any output was produced.
            let mut output_state = uav;
            let mut index_state = common;
            let mut index_bound = false;
            // The true group count lives on the GPU. Record a bounded
            // number of command pairs, consuming each output before reuse.
            let work = if indirect.is_some() { records * chunks * cap } else { total };
            let mut reused = 0;
            let draws = first_batch.then_some(&DRAWN);
            let complete = record_mesh_calls(draws, work, cap, paired, |slot, base, n, second_start| {
                // All first-draw slices have finished. The second call
                // starts at base zero and binds all of its own roots.
                if second_start {
                    edits.apply(self);
                }
                let at = u64::from(slot) * ARG_BYTES;
                // No title commands intervene between slices. A new call
                // (including the second half of a pair) always binds in full.
                let reuse = base != 0 && emu.reuse_bindings
                    && self.host_pipeline == p.pso.as_raw() as usize
                    && self.host_heaps == self.heaps
                    && self.host_roots[0] == p.root.as_raw() as usize;
                let reset = reuse && list.pass_state_left();
                if reset {
                    self.set_again(list);
                }
                // The index converter replaces the compute root. In that case
                // bind all compute arguments again, including the output UAV.
                let keep_cs = reuse && self.host_roots[1] == emu.cs_root.as_raw() as usize;
                if keep_cs {
                    l.SetPipelineState(&emu.cs_pso);
                    self.host_pipeline = emu.cs_pso.as_raw() as usize;
                } else if !self.bind_pass::<true>(list, p, false, None) {
                    return false;
                }
                if slot != 0 {
                    l.ResourceBarrier(&[transition(&s.output, srv, uav)]);
                }
                if !keep_cs {
                    l.SetComputeRootUnorderedAccessView(emu.cs_uav_param, out);
                }
                if let Some(i) = emu.cs_base_param {
                    // A new record restarts its group IDs. The slot itself
                    // remains absolute within the current command buffer.
                    let local = if records == 1 { base } else { record_base(slot, chunks, cap) };
                    l.SetComputeRoot32BitConstant(i, local, 0);
                }
                if let Some(i) = emu.cs_map_param && !keep_cs {
                    // No map lookup with an explicit group base. Still
                    // bind a valid aligned SRV for the shared signature.
                    l.SetComputeRootShaderResourceView(i, args_base);
                }
                mark(crate::cardzones::MESH_COMPUTE);
                if indirect.is_some() {
                    s.execute(l, &s.dispatch, at);
                } else {
                    l.Dispatch(n, 1, 1);
                }
                let ready = transition(&s.output, uav, srv);
                output_state = srv;
                if let Some(idx) = indexed {
                    l.ResourceBarrier(&[ready, transition(&idx.buffer, index_state, uav)]);
                    mark(crate::cardzones::MESH_INDEX);
                    // Rebind after any interruption or new draw. Only
                    // uninterrupted, read-only continuations can reuse IA.
                    let bind_index = !index_bound || !reuse || reset;
                    idx.record(l, s, &emu.info, n, indirect.map(|_| at), bind_index);
                    index_bound = true;
                    index_state = D3D12_RESOURCE_STATE_INDEX_BUFFER;
                    self.host_roots[1] = 0;
                    self.host_pipeline = 0;
                    self.input_index = None;
                } else {
                    l.ResourceBarrier(&[ready]);
                }
                if reuse && !keep_cs && list.pass_state_left() {
                    self.set_again(list);
                }
                let keep_gfx = reuse && self.host_roots[0] == p.root.as_raw() as usize
                    && self.host_heaps == self.heaps;
                if keep_gfx {
                    l.SetPipelineState(&p.pso);
                    self.host_pipeline = p.pso.as_raw() as usize;
                    reused += 1;
                }
                let bound = keep_gfx || self.bind(list, p, false);
                if bound {
                    self.targets_used(list);
                    if base == 0
                        && self.depth != 0
                        && self.depth_state != DEPTH_READ
                        && self.targets.is_empty()
                    {
                        list.local_shadow.drawn(list, self.depth, p);
                    }
                    if !keep_gfx {
                        self.sent.set(list, false, emu.gfx_srv_param, Arg::Srv, out);
                        l.IASetPrimitiveTopology(
                            windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                        );
                    }
                    mark(crate::cardzones::MESH_UNPACK);
                    if let Some(idx) = indexed {
                        if indirect.is_some() {
                            s.execute(l, &idx.draw, at + 12);
                        } else {
                            l.DrawIndexedInstanced(n * emu.info.max_primitives * 3, 1, 0, 0, 0);
                        }
                    } else if indirect.is_some() {
                        s.execute(l, &s.draw, at + 16);
                    } else {
                        l.DrawInstanced(n * emu.info.max_primitives * 3, 1, 0, 0);
                    }
                    // Bound the unpack interval even when the next call
                    // reuses this same graphics pipeline.
                    if s.time_passes {
                        crate::cardzones::mark(list, p.pso.as_raw() as u64, || {
                            crate::cardzones::pipeline(p)
                        });
                    }
                }
                if index_bound && !s.compact_commands {
                    l.IASetIndexBuffer(None);
                    index_bound = false;
                }
                bound
            });
            // Also restore IA when a later bind failed before its draw.
            if index_bound {
                l.IASetIndexBuffer(None);
            }
            if reused != 0 {
                crate::mesh_emu::pairs::REUSED.fetch_add(reused, std::sync::atomic::Ordering::Relaxed);
            }
            let output = transition(&s.output, output_state, common);
            let index = indexed.filter(|_| index_state != common)
                .map(|idx| transition(&idx.buffer, index_state, common));
            let args = use_args.then(|| transition(&s.indirect, input, common));
            match (args, index) {
                (Some(a), Some(i)) => l.ResourceBarrier(&[output, a, i]),
                (Some(a), None) => l.ResourceBarrier(&[output, a]),
                (None, Some(i)) => l.ResourceBarrier(&[output, i]),
                (None, None) => l.ResourceBarrier(&[output]),
            }
            if self.topology_set && self.topology != 4 {
                self.topology_set = false;
                self.set_topology(list, self.topology);
            }
            if complete.is_ok() && !jaxe_shader::emit::emulate_mesh() {
                static FIRST: std::sync::Once = std::sync::Once::new();
                FIRST.call_once(|| tracing::info!(
                    pipeline = %p.name, indirect = indirect.is_some(),
                    "RDNA3 mesh compute draw recorded"
                ));
            }
            complete
        }
    }

    /// The bound pipeline's mesh program was translated as compute on a host with mesh
    /// shaders (`JAXE_MESH_COMPUTE`): its host pipeline has no mesh stage to dispatch.
    fn mesh_runs_as_compute(&self) -> bool {
        jaxe_shader::emit::mesh_compute_enabled()
            && crate::pipeline::published_host(self.pipeline as This)
                .is_some_and(|p| p.mesh_emu.is_some())
    }

    pub(crate) fn dispatch_mesh(&mut self, list: &HostList, x: u32, ret_b_direct: bool) {
        #[cfg(feature = "bench")]
        let _producer = crate::producer_trace::time(crate::producer_trace::Kind::Mesh);
        if x == 0 && self.empty_draw(list) {
            return;
        }
        if self.masked_out() {
            return;
        }
        // More than 65,535 groups in a dimension is undefined on the host
        // (D3D12's limit); cut to that, said once.
        let x = if x > 65_535 {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    groups = x,
                    "a mesh dispatch over 65,535 groups is cut to 65,535"
                )
            });
            65_535
        } else {
            x
        };
        #[cfg(feature = "diagnostics")]
        self.trace("mesh", x, 0);
        // The targeted trial mixes native and compute pipelines on one device.
        // Resolve once before choosing a path so a pending PSO cannot race the choice.
        let targeted = crate::pipeline::host::waxman::compute_candidate(self.pipeline as This)
            && !crate::pipeline::is_skipped(self.pipeline as This);
        let as_compute = if targeted {
            let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
                self.reflection = None;
                if crate::perf_flags::stage_barriers() {
                    list.stages.shader(false);
                }
                self.queried(list, false);
                lost_draw(self.pipeline, crate::pipeline::missing_cause(self.pipeline as This));
                #[cfg(feature = "diagnostics")]
                dropped(self.pipeline);
                return;
            };
            p.mesh_emu.is_some()
        } else {
            jaxe_shader::emit::emulate_mesh() || self.mesh_runs_as_compute()
        };
        if as_compute {
            // This branch bypasses prepare_for, including its draw boundary.
            self.reflection = None;
            if crate::perf_flags::stage_barriers() {
                list.stages.shader(false);
            }
            let pipeline = self.pipeline as This;
            let result = legacy_mesh_dispatch(
                crate::pipeline::is_skipped(pipeline),
                || crate::pipeline::host_pipeline(pipeline),
                || crate::pipeline::missing_cause(pipeline),
                |p| {
                    let p = self.quad_pipeline(p);
                    self.emulated_mesh(list, p, x, None, &mut Default::default()).is_ok()
                },
            );
            // Only a published, paired RET-B bundle can satisfy an omitted
            // direct reticle draw. Never submit the native mesh shader.
            let restored = matches!(result, Err(Miss::Refused))
                && ret_b_direct
                && jaxe_shader::emit::rdna1()
                && self.ret_b_missing(list, x);
            self.queried(list, result.is_ok() || restored);
            if let Err(why) = result && !restored {
                lost_draw(self.pipeline, why);
            }
            return;
        }
        let mut pending = None;
        let ready = self.prepare_for(list, false, Some((crate::barriers::MeshCall::Direct, &mut pending)));
        let ordered = matches!(ready, Ok(true));
        let ran = ready.is_ok()
            && if crate::host::draw_fast() {
                list.note_gpu_work();
                self.record_mesh(list, x, ordered, pending, || {
                    // SAFETY: an open `ID3D12GraphicsCommandList7` (inherits List6) with everything set.
                    unsafe { list.list7.DispatchMesh(x, 1, 1) };
                });
                true
            } else if let Ok(l6) = list.list.cast::<ID3D12GraphicsCommandList6>() {
                list.note_gpu_work();
                self.record_mesh(list, x, ordered, pending, || {
                    // SAFETY: an open list with everything set.
                    unsafe { l6.DispatchMesh(x, 1, 1) };
                });
                true
            } else {
                false
            };
        // Normal successful draws never enter RET-B; only refused direct reticle draws do.
        let ran = ran || (ret_b_direct && self.ret_b_missing(list, x));
        self.queried(list, ran);
        if !ran {
            lost_draw(self.pipeline, ready.err().unwrap_or(Miss::Mesh));
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }

    /// Records diagnostics hooks and counters around a mesh dispatch call.
    #[cfg_attr(not(feature = "diagnostics"), allow(unused_variables))]
    fn record_mesh(
        &mut self,
        list: &HostList,
        x: u32,
        ordered: bool,
        pending: Option<crate::host::intel::PendingMesh>,
        emit: impl FnOnce(),
    ) {
        let marker = || {
            #[cfg(feature = "diagnostics")]
            let mut text = self.op_text(format!("mesh {x}"), false);
            #[cfg(not(feature = "diagnostics"))]
            let mut text = self.program_text("mesh");
            if ordered {
                text.push_str(" mesh_barrier=1");
            }
            text
        };
        #[cfg(feature = "diagnostics")]
        list.note_op(marker);
        #[cfg(not(feature = "diagnostics"))]
        list.note_program(marker);
        #[cfg(feature = "diagnostics")]
        self.draw_bytes(list, None);
        #[cfg(feature = "diagnostics")]
        let cells = self.cells_before(list);
        #[cfg(feature = "diagnostics")]
        let recorded = self.record_before(list, false, || format!("mesh {x}"));
        {
            let _scope = pending.map(|mesh| mesh.begin(list));
            emit();
        }
        #[cfg(feature = "diagnostics")]
        crate::passrec::after(list, recorded);
        #[cfg(feature = "diagnostics")]
        self.cells_after(list, cells);
        #[cfg(feature = "diagnostics")]
        self.note_views(list, false, None);
        DRAWN.add(1);
    }

    /// Whether this indirect dispatch of `p` is the reflections' miss program
    /// for opaque surfaces and should be left out (see [`parse_raymiss_keep`]
    /// and [`should_skip_sky_miss`]). Ported from OP-lite commit `ffe6b5c`
    /// (`draw.rs::sky_miss_left_out`, GPL-3.0-or-later).
    fn sky_miss_left_out(&self, p: &HostPipeline) -> bool {
        static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
        let Some(stage) = p.stages.first() else {
            return false;
        };
        if !stage.shader.ray_miss {
            return false;
        }
        let layer = stage
            .translated()
            .used
            .iter()
            .find(|u| u.root == RootType::Constants)
            .and_then(|u| match self.roots_ref(true).get(usize::from(u.slot)) {
                Some(Root::Constants(c)) => c.first().copied(),
                _ => None,
            });
        let asked = *ASKED.get_or_init(|| {
            let v = parse_raymiss_keep(std::env::var("JAXE_RAYMISS_KEEP").ok().as_deref());
            if let Some(keep) = v {
                tracing::info!(
                    keep,
                    "reflections' miss program for opaque surfaces override (JAXE_RAYMISS_KEEP)"
                );
            }
            v
        });
        should_skip_sky_miss(layer, asked, crate::rt::rays_found())
    }

    fn roots_ref(&self, compute: bool) -> &Vec<Root> {
        if compute {
            &self.compute
        } else {
            &self.graphics
        }
    }

    /// Mirrors and makes readable one entry in a known sampler/non-list table.
    #[inline]
    fn table_entry_in(
        list: &HostList,
        u: &UsedResource,
        table: u64,
        heap: &crate::descriptor::Heap,
        host: &crate::descriptor::host::HostHeap,
        host_count: u32,
    ) {
        let handle = table + u64::from(u.table_offset_dwords) * 4;
        let Some(index) = heap.index(handle) else {
            return;
        };
        if index >= host_count {
            return;
        }
        #[cfg(feature = "diagnostics")]
        crate::nullviews::clear();
        if u.kind == ResourceType::Sampler && !cfg!(feature = "diagnostics") {
            host.mirror_sampler(index, handle);
            return;
        }
        if let Some(view) = host.mirror(index, handle, true) {
            #[cfg(feature = "diagnostics")]
            {
                let now = crate::nullviews::last();
                let why = if now != 0 { now } else { host.null_why(index) };
                crate::nullviews::note(why, u.slot, u.table_offset_dwords, &view);
            }
            if u.kind != ResourceType::Sampler {
                readable(list, u.kind, &view, None);
            }
            #[cfg(feature = "diagnostics")]
            if crate::descriptor::host::is_texture_view(&view) {
                crate::texlevels::bind(std::ptr::from_ref(list) as usize, handle);
            }
        }
    }

    /// For a stage that reads no table through lists: the host slots of
    /// the entries `used` names in sampler tables, made from the title's
    /// records. (The translator reads every view descriptor of a table
    /// through the stage's lists; such a stage reads samplers alone through
    /// its tables.)
    fn sampler_tables(&self, list: &HostList, used: &[UsedResource], compute: bool) {
        #[cfg(feature = "diagnostics")]
        let _whole = {
            use crate::descriptor::host::drawstat;
            drawstat::span(drawstat::TABLES, drawstat::TABLES_T)
        };
        if used.is_empty() {
            return;
        }
        let roots = self.roots_ref(compute);
        let mut cached_slot: u8 = u8::MAX;
        let mut cached_info: Option<(
            u64,
            &'static crate::descriptor::Heap,
            &crate::descriptor::host::HostHeap,
            u32,
        )> = None;
        for u in used {
            if u.slot != cached_slot {
                cached_slot = u.slot;
                cached_info = roots.get(usize::from(u.slot)).and_then(|r| match *r {
                    Root::Table(table) => {
                        let heap = self.heap_of(table)?;
                        if !heap.samplers() {
                            return None;
                        }
                        let host = heap.host()?;
                        Some((table, heap, host, host.count()))
                    }
                    _ => None,
                });
            }
            if let Some((table, heap, host, host_count)) = cached_info {
                Self::table_entry_in(list, u, table, heap, host, host_count);
            }
        }
    }

    /// The view tables the stage of `t` reads, as lists of host view slots
    /// in the host list's scratch memory ([`Built`]). Returns the handle of
    /// the raw view of the scratch chunk that holds them (`t<SLOT_TABLES>`)
    /// and puts into `made`, by root parameter, each table's user-data
    /// dword: its list's byte offset in the chunk times 8. None if the stage
    /// cannot run (no view heap, a table nothing described, no scratch
    /// memory, no single slot); `made` is then as it was. `plan`: the
    /// stage's tables, as its host pipeline laid them out.
    fn table_lists(
        &mut self,
        list: &HostList,
        t: &crate::pipeline::Translated,
        plan: &crate::pipeline::host::Plan,
        compute: bool,
        made: &mut Vec<(u8, u32)>,
    ) -> Option<D3D12_GPU_DESCRIPTOR_HANDLE> {
        let tt = rec_tsc();
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        #[cfg(feature = "diagnostics")]
        let _whole = (
            drawstat::span(drawstat::TABLES, drawstat::TABLES_T),
            drawstat::span(drawstat::LIST_BINDS, drawstat::LIST_T),
        );
        let mut words = std::mem::take(&mut self.scratch.words);
        let mut starts = std::mem::take(&mut self.scratch.starts);
        let mut selected = std::mem::take(&mut self.scratch.selected);
        words.clear();
        starts.clear();
        let lists = (&mut words, &mut starts, &mut selected);
        let mut meta_out: Result<(), u8> = Err(6);
        let handle = self.stage_lists(list, t, plan, compute, made, lists, &mut meta_out);
        self.scratch.words = words;
        self.scratch.starts = starts;
        self.scratch.selected = selected;
        #[cfg(feature = "diagnostics")]
        if handle.is_none() {
            drawstat::add(drawstat::LIST_DROPPED, 1);
        }
        REC_PARTS[1].fetch_add(rec_tsc().wrapping_sub(tt), Ordering::Relaxed);
        handle
    }

    /// [`State::table_lists`], with the bind's vectors: the words of the
    /// stage's own lists, where it reads each table's list, the entries a
    /// table selects.
    ///
    /// A table's list is built at the first bind that reads it and found at
    /// later ones ([`State::stand`]). The stage reads it as it is, unless it
    /// is shown the unsigned twin of a view at an entry (`crate::halves`),
    /// reads an entry named by its bytes' place that its program does not
    /// take so ([`bytes_word`]), or names or selects an entry at or past the
    /// table's size: then it reads a list of its own, made at this bind, the
    /// table's with the twins and those entries' views in place and the null
    /// slot past the table's end.
    ///
    /// The stage reads its lists through one raw view of a scratch chunk: a
    /// list that lies in another chunk than the bind's is copied into it,
    /// its words only, and lies there from then on.
    fn stage_lists(
        &mut self,
        list: &HostList,
        t: &crate::pipeline::Translated,
        plan: &crate::pipeline::host::Plan,
        compute: bool,
        made: &mut Vec<(u8, u32)>,
        (words, starts, selected): (&mut Vec<u32>, &mut Vec<Placed>, &mut Vec<u32>),
        cached_out: &mut Result<(), u8>,
    ) -> Option<D3D12_GPU_DESCRIPTOR_HANDLE> {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        struct StageMisc {
            start: u64,
            sub: u64,
        }
        impl Drop for StageMisc {
            #[inline]
            fn drop(&mut self) {
                SC_STATS[6].fetch_add(
                    rec_tsc().wrapping_sub(self.start).saturating_sub(self.sub),
                    Ordering::Relaxed,
                );
            }
        }
        let mut _misc = StageMisc {
            start: rec_tsc(),
            sub: 0,
        };
        let Some(heap) = (match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        }) else {
            once!(
                "draw: dropped, a stage reads its tables through lists without a bound view heap"
            );
            return None;
        };
        let host = heap.host()?;
        let heap_key = std::ptr::from_ref(heap) as usize;
        let staged_here = crate::descriptor::stage::region_in(&host.heap);
        // Live from here, before any look at a staged view
        // (`crate::descriptor::stage::Live`): what the lists name and made
        // readable stands while the state stays live.
        let live = self.live.begin();
        self.seen.begin(list, live);
        // The counts the lists stand under, before any record's slot is
        // loaded: a count that moves after this is found moved at the next
        // bind.
        let now = {
            let moved = crate::descriptor::stage::moved();
            self.seen.refreshes_now(list);
            self.seen.textures_now(list);
            self.seen.objects_now();
            Counts {
                moved,
                buffers: self.seen.buffers_emptied,
                textures: self.seen.textures_emptied,
                objects: self.seen.objects_emptied,
            }
        };
        if !t.host.half_views.is_empty() {
            crate::halves::add(crate::halves::N::Binds, 1);
        }
        let mut noncache_reason: u8 = 6;
        for table_plan in &plan.tables {
            let slot = table_plan.slot;
            let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
                noncache_reason = 6;
                continue;
            };
            // A table of another heap (samplers): as without lists, its
            // entries' host slots made from the title's records. (The view
            // heap is the bound heap `heap_of` asks first, and the other
            // is a sampler heap: the table is of the view heap exactly
            // when it lies in it.)
            let Some(first) = heap.index(table) else {
                noncache_reason = 6;
                let t_samp = rec_tsc();
                if let Some(s_heap) = self.heap_of(table)
                    && let Some(s_host) = s_heap.host()
                {
                    let s_count = s_host.count();
                    for u in &table_plan.used {
                        Self::table_entry_in(list, u, table, s_heap, s_host, s_count);
                    }
                }
                let dt = rec_tsc().wrapping_sub(t_samp);
                SC_STATS[3].fetch_add(dt, Ordering::Relaxed);
                _misc.sub = _misc.sub.wrapping_add(dt);
                continue;
            };
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::LIST_TABLES, 1);
            let slot_entry = self.table_slots[usize::from(compute)]
                .get(usize::from(slot))
                .filter(|s| s.table == table);
            let (described, _slot_gen) =
                slot_entry.map_or((Described::None, 0), |s| (s.described, s.serial));
            let at = match described {
                Described::None => {
                    once!(
                        slot,
                        table = format_args!("{table:#x}"),
                        "descriptor table: a draw or dispatch reads one nothing described (not the table of its \
                         thread's last fill, not a persistent table), it is dropped"
                    );
                    crate::tablefill::add(crate::tablefill::N::Dropped, 1);
                    return None;
                }
                Described::Transient(_) => At::Slot(slot),
                Described::Persistent(i) => At::Persistent(i),
            };
            // The entries the stage reads beside those it names: those it
            // selects by a root constant, those it moves halves through (a
            // range of several views names only its first).
            let picks: &[u32] = if table_plan.indexed.is_empty()
                && table_plan.halves.last().is_none_or(|&k| k < LIST_MOST)
            {
                &table_plan.halves
            } else {
                selected.clear();
                for index in &table_plan.indexed {
                    let constant = self.user_value(
                        compute,
                        index.constant_slot,
                        RootType::Constants,
                        index.constant_dword,
                    );
                    // The shader adds i32 byte offsets and shifts by 5.
                    selected.push(index.byte_offset.wrapping_add(constant << index.shift) / 32);
                }
                selected.extend_from_slice(&table_plan.halves);
                selected.sort_unstable();
                selected.dedup();
                if selected.last().is_some_and(|&k| k >= LIST_MOST) {
                    once!(
                        slot,
                        "table entry: one selected past the most a list holds is not written"
                    );
                    selected.retain(|&k| k < LIST_MOST);
                }
                &selected[..]
            };
            let reads = Reads {
                named: &table_plan.named,
                bits: &table_plan.named_bits,
                picks,
            };
            let lent = self.lent.take().unwrap_or_default();
            let mut built = std::mem::replace(self.built_mut(compute, at), lent);
            let t_stand = rec_tsc();
            let stood = self.stand(
                list,
                host,
                heap,
                heap_key,
                staged_here,
                (table, first, described),
                now,
                reads,
                &mut built,
            );
            let dt = rec_tsc().wrapping_sub(t_stand);
            DRAW_PARTS[0].fetch_add(dt, Ordering::Relaxed);
            _misc.sub = _misc.sub.wrapping_add(dt);
            self.lent = Some(std::mem::replace(self.built_mut(compute, at), built));
            let stage_owed = stood?;
            if stage_owed {
                noncache_reason = 5;
            }
            let reach = (table_plan.named.len() as u32).max(picks.last().map_or(0, |&k| k + 1));
            // Unsigned views for halves and packed fog coordinates.
            let mut twins = std::mem::take(&mut self.scratch.twins);
            twins.clear();
            if !table_plan.half_dwords.is_empty() {
                half_twins_into(
                    heap,
                    &self.live,
                    table,
                    &table_plan.half_dwords,
                    table_plan.fog_dword,
                    &mut twins,
                );
            }
            // The entries named by their bytes' place that the stage reads
            // and whose word its program takes as a slot alone
            // (`slot_views`): each with the class the layout names it as.
            let (viewed_empty, len) = {
                let built = self.built_ref(compute, at);
                (built.bytes_bits.is_empty(), built.words.len())
            };
            if viewed_empty && twins.is_empty() && reach as usize <= len {
                let built = self.built_ref(compute, at);
                starts.push(Placed {
                    slot,
                    source: Source::Table(at),
                    len,
                    chunk: built.chunk,
                    offset: built.offset,
                });
                self.scratch.twins = twins;
                continue;
            }
            let mut viewed = std::mem::take(&mut self.scratch.viewed);
            viewed.clear();
            if !viewed_empty {
                let built = self.built_ref(compute, at);
                // Iterate over set bits in bytes_bits, pre-masked by slot_bits (and named_bits when no picks)
                let no_picks = picks.is_empty();
                for (word_idx, &word) in built.bytes_bits.iter().enumerate() {
                    if word == 0 {
                        continue;
                    }
                    let slot_word = if table_plan.every_slot {
                        u64::MAX
                    } else if let Some(&sw) = table_plan.slot_bits.get(word_idx) {
                        sw
                    } else {
                        break;
                    };
                    let mut w = word & slot_word;
                    if no_picks {
                        let Some(&nw) = table_plan.named_bits.get(word_idx) else {
                            break;
                        };
                        w &= nw;
                    }
                    while w != 0 {
                        let bit = w.trailing_zeros() as usize;
                        let k = word_idx * 64 + bit;
                        w &= w - 1;
                        if no_picks || reads.has(k as u32) {
                            if let Some(entry_idx) =
                                built.at.get(k).copied().and_then(|a| a.checked_sub(1))
                            {
                                if let Some(&e) = built.entries.get(entry_idx as usize) {
                                    viewed.push((k as u32, entry_kind(e)));
                                }
                            }
                        }
                    }
                }
            }
            // A byte-view fallback must not overwrite the private R32_UINT
            // descriptor. An already unsigned view still needs its slot.
            if let Some(dword) = table_plan.fog_dword
                && twins.iter().any(|t| t.0 == dword / 8)
            {
                viewed.retain(|&(k, _)| k != dword / 8);
            }
            if twins.is_empty() && viewed.is_empty() && reach as usize <= len {
                let built = self.built_ref(compute, at);
                starts.push(Placed {
                    slot,
                    source: Source::Table(at),
                    len,
                    chunk: built.chunk,
                    offset: built.offset,
                });
                self.scratch.viewed = viewed;
                self.scratch.twins = twins;
            } else {
                let built_count = self.built_ref(compute, at).count;
                if reach > built_count {
                    once!(
                        slot,
                        reach,
                        count = built_count,
                        "table entry: a stage names or selects one at or past the table's size, it reads the null \
                         slot"
                    );
                }
                let start = words.len();
                let mut twin_kinds = std::mem::take(&mut self.scratch.twin_kinds);
                twin_kinds.clear();
                {
                    let built = self.built_ref(compute, at);
                    words.extend_from_slice(&built.words);
                    words.resize(start + len.max(reach as usize), host.title_null());
                    twin_kinds.extend(twins.iter().map(|(k, ..)| {
                        built
                            .entries
                            .iter()
                            .find(|&&e| e & crate::tablefill::INDEX == *k)
                            .map(|&e| entry_kind(e))
                    }));
                }
                if !twins.is_empty() {
                    crate::halves::add(crate::halves::N::Fresh, 1);
                }
                for ((k, view, twin), kind) in twins.iter().zip(twin_kinds.iter().copied()) {
                    let Some(kind) = kind else {
                        continue;
                    };
                    let (word, owed) = match self.twin_entry(list, host, heap_key, view, twin, kind)
                    {
                        Some(w) => w,
                        None => {
                            self.scratch.viewed = viewed;
                            self.scratch.twin_kinds = twin_kinds;
                            self.scratch.twins = twins;
                            return None;
                        }
                    };
                    if owed {
                        noncache_reason = 5;
                    }
                    if let Some(w) = words.get_mut(start + *k as usize) {
                        *w = word;
                    }
                }
                self.scratch.twin_kinds = twin_kinds;
                self.scratch.twins = twins;
                if table_plan.every_slot {
                    crate::tablefill::add(crate::tablefill::N::ByteViewsEvery, viewed.len() as u64);
                }
                let t_view = rec_tsc();
                for i in 0..viewed.len() {
                    let (k, kind) = viewed[i];
                    let (word, owed) = match self.view_entry(
                        list,
                        host,
                        heap_key,
                        table + u64::from(k) * 32,
                        kind,
                        now,
                    ) {
                        Some(w) => w,
                        None => {
                            let dt = rec_tsc().wrapping_sub(t_view);
                            DRAW_PARTS[1].fetch_add(dt, Ordering::Relaxed);
                            _misc.sub = _misc.sub.wrapping_add(dt);
                            self.scratch.viewed = viewed;
                            return None;
                        }
                    };
                    if owed {
                        noncache_reason = 5;
                    }
                    if let Some(w) = words.get_mut(start + k as usize) {
                        *w = word;
                    }
                }
                let dt = rec_tsc().wrapping_sub(t_view);
                DRAW_PARTS[1].fetch_add(dt, Ordering::Relaxed);
                _misc.sub = _misc.sub.wrapping_add(dt);
                self.scratch.viewed = viewed;
                starts.push(Placed {
                    slot,
                    source: Source::Own(start),
                    len: words.len() - start,
                    chunk: 0,
                    offset: 0,
                });
            }
            // Diagnostics: the constant views in the heap view this stage
            // reads past their size (`crate::constcheck::read_past`).
            #[cfg(feature = "diagnostics")]
            if let Some(placed) = starts.last() {
                for &(dword, end, computed) in &table_plan.constant_reads {
                    let k = (dword / 8) as usize;
                    let word = match placed.source {
                        Source::Table(at) => self.built_ref(compute, at).words.get(k).copied(),
                        Source::Own(start) => words[start..start + placed.len].get(k).copied(),
                    };
                    if word.is_some_and(|w| w & jaxe_shader::emit::CONSTANTS_IN_HEAP != 0)
                        && let Some(View::Constant(address, size)) =
                            crate::descriptor::view(table + k as u64 * 32)
                    {
                        let place = (std::ptr::from_ref(t) as usize, slot, dword);
                        crate::constcheck::read_past(place, address, size, end, computed, || {
                            program_of(self.pipeline, t)
                        });
                    }
                }
            }
        }
        // A stage that reads no view table here still reads its view.
        let lone = starts.is_empty();
        if lone {
            words.push(host.title_null());
            starts.push(Placed {
                slot: 0,
                source: Source::Own(0),
                len: 1,
                chunk: 0,
                offset: 0,
            });
        }
        // The stage's own lists, together.
        if !words.is_empty() {
            let t_put = rec_tsc();
            // The words already encode the final slots after residency and view
            // checks. Only share immutable stage lists within this recording.
            let got = if let Some(place) = self.local_scratch.existing_group(list.id(), heap_key, words) {
                crate::work::GROUPED.add(1);
                Some(place)
            } else {
                let put = self.put(list, heap_key, host, words);
                if let Some(place) = put
                    && words.len() <= 256
                {
                    let group = self
                        .local_scratch
                        .group
                        .get_or_insert_with(Default::default);
                    group.0 = list.id();
                    group.1 = heap_key;
                    group.2.clone_from(words);
                    group.3 = place;
                }
                put
            };
            let dt = rec_tsc().wrapping_sub(t_put);
            DRAW_PARTS[2].fetch_add(dt, Ordering::Relaxed);
            _misc.sub = _misc.sub.wrapping_add(dt);
            let (chunk, offset) = got?;
            for p in starts.iter_mut() {
                if let Source::Own(start) = p.source {
                    (p.chunk, p.offset) = (chunk, offset + start as u64 * 4);
                }
            }
        }
        // One chunk: that of the stage's own lists, written just now, else
        // that of the first table's list. Lists elsewhere are copied into
        // room taken for them together; if that room is in another chunk
        // (the list's scratch memory has gone on to its next), that chunk
        // is the bind's and the rest follow: three rounds at most, the
        // lists in the first chunk, then those in the second.
        let mut target = starts
            .iter()
            .find(|p| matches!(p.source, Source::Own(_)))
            .unwrap_or(&starts[0])
            .chunk;
        for _ in 0..3 {
            let away: usize = starts
                .iter()
                .filter(|p| p.chunk != target)
                .map(|p| p.len)
                .sum();
            if away == 0 {
                break;
            }
            let (chunk, offset, to) = self.place(list, heap_key, host, away)?;
            let mut at = 0;
            for p in starts.iter_mut().filter(|p| p.chunk != target) {
                {
                    let from: &[u32] = match p.source {
                        Source::Table(table) => &self.built_ref(compute, table).words,
                        Source::Own(start) => &words[start..start + p.len],
                    };
                    // SAFETY: room for `away` words at `to`, of the list's
                    // scratch memory, which nothing else writes; `at` and
                    // the list's length are within it.
                    unsafe { std::ptr::copy_nonoverlapping(from.as_ptr(), to.add(at), p.len) };
                }
                (p.chunk, p.offset) = (chunk, offset + at as u64 * 4);
                if let Source::Table(table) = p.source {
                    let built = self.built_mut(compute, table);
                    (built.chunk, built.offset) = (p.chunk, p.offset);
                    crate::tablefill::add(crate::tablefill::N::Copied, 1);
                }
                at += p.len;
            }
            target = chunk;
        }
        // Diagnostics: the lists' slots that show a destroyed object
        // (`crate::shows`).
        #[cfg(feature = "diagnostics")]
        if crate::shows::stale_any() {
            for p in starts.iter() {
                let list_words: &[u32] = match p.source {
                    Source::Table(table) => &self.built_ref(compute, table).words,
                    Source::Own(start) => &words[start..start + p.len],
                };
                crate::shows::listed(
                    list_words,
                    |slot| host.cpu(slot).ptr,
                    || program_of(self.pipeline, t),
                );
            }
        }
        let view = if self.last_list_view.0 == heap_key
            && self.last_list_view.1 == target
            && starts.iter().all(|p| p.chunk == target)
        {
            self.last_list_view.2
        } else {
            match self.list_views.get(&(heap_key, target)) {
                Some(&view) if starts.iter().all(|p| p.chunk == target) => {
                    self.last_list_view = (heap_key, target, view);
                    view
                }
                _ => {
                    once!(
                        "draw: dropped, a stage's table lists could not be put in one scratch chunk"
                    );
                    return None;
                }
            }
        };
        if !lone {
            made.extend(starts.iter().map(|p| (p.slot, (p.offset * 8) as u32)));
        }
        *cached_out = Err(noncache_reason);
        Some(host.gpu_handle(view))
    }

    /// Makes `built` the list of the view table at `table`, descriptor
    /// `first` of `heap`, as `described` lays it out, for a bind by a stage
    /// that reads the entries `reads`, under the counts `now` ([`Built`]).
    /// Where the list does not stand it is built: every entry's slot taken,
    /// the memory of those the stage reads made readable, but for the
    /// entries carried from the list of the fill before ([`Built`]), whose
    /// owed work is then done as a standing list's (and theirs alone: the
    /// build did the work of the entries it found). Where it
    /// stands, a staged slot that may have moved has every entry taken
    /// again, and a count moved leaves owed the work of the entries whose
    /// work lasted until it ([`Lasts`]); then, if any entry is owed, the
    /// work owed by the entries the stage reads is done, and nothing else
    /// is read. None (and the list not made) if the description gives no
    /// layout, an entry needs a single slot and none is free, or there is no
    /// scratch memory.
    #[allow(clippy::too_many_arguments)]
    fn stand(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap: &crate::descriptor::Heap,
        heap_key: usize,
        staged_here: bool,
        (table, first, described): (u64, u32, Described),
        now: Counts,
        reads: Reads<'_>,
        built: &mut Built,
    ) -> Option<bool> {
        use crate::tablefill::{self, N};
        let writes = match described {
            Described::Persistent(i) => tablefill::writes(i),
            _ => 0,
        };
        let stands = built.made
            && built.part == self.part
            && built.list == list.id()
            && built.live == self.live.serial()
            && built.heap == heap_key
            && built.writes == writes;
        // The entries with a record: those in the heap ([`entries_in`]).
        let in_heap = entries_in(heap, table);
        let title = |k: u32| (k < in_heap).then_some(first + k);
        let handle = |k: u32| table + u64::from(k) * 32;
        if !stands {
            let _sb = TscAdd(&SC_STATS[4], rec_tsc());
            // Built from the list of the fill before at this root slot
            // ([`Built`]), where that list would stand now but for the new
            // fill: it stood when this fill was bound, in the same part of
            // the title's list, host list, live serial and view heap, with
            // no staged slot moved since its words were taken, and the
            // layout is the same one and, read now, names the same entries.
            let layout = match described {
                Described::Transient(layout) => layout,
                _ => 0,
            };
            let moved_same = built.counts.moved == now.moved;
            let from_before = std::mem::take(&mut built.prior)
                && layout != 0
                && built.layout == layout
                && built.part == self.part
                && built.list == list.id()
                && built.live == self.live.serial()
                && built.heap == heap_key;
            built.made = false;
            std::mem::swap(&mut built.entries, &mut built.before);
            std::mem::swap(&mut built.bytes_bits, &mut built.before_bytes_bits);
            built.entries.clear();
            built.clear_bytes();
            let count = tablefill::entries(described, &mut built.entries)?;
            if from_before
                && built.entries.len() == built.before.len()
                && (built.records.len() != built.entries.len()
                    || !sized_for(count, built.words.len(), built.at.len()))
            {
                // (A build from such a list wrote a record past the end: "index out of bounds" after ~30 minutes;
                // from a fork of this layer, GPL-3.0-or-later.)
                once!(
                    entries = built.entries.len(),
                    records = built.records.len(),
                    words = built.words.len(),
                    at = built.at.len(),
                    count,
                    "descriptor tables: the list before is short of a record, a word or a place for some entry; built whole (said once)"
                );
            }
            let from_before = from_before
                && count == built.count
                && names_the_same(&built.entries, &built.before, built.records.len())
                && sized_for(count, built.words.len(), built.at.len());
            if !from_before {
                built.words.clear();
                built.words.resize(count.max(1) as usize, host.title_null());
                built.at.clear();
                built.at.resize(built.words.len(), 0);
                built.records.clear();
                built.records.reserve(built.entries.len());
            }
            // What lasted until a count that moved is owed again by a
            // carried entry, as by a standing list's below.
            let emptied =
                (built.counts.buffers, built.counts.textures) != (now.buffers, now.textures);
            let opened = built.counts.objects != now.objects;
            // Whether a word is another than the list before had there (the
            // draws recorded before read that list where it lies).
            let mut changed = !from_before;
            let mut carried = 0u64;
            built.found.clear();
            if from_before {
                built.found.resize(built.words.len().div_ceil(64), 0);
            }
            let mut stage_owed = false;
            for i in 0..built.entries.len() {
                let e = built.entries[i];
                let k = e & tablefill::INDEX;
                // SAFETY: an entry of the table in the view heap, 32 bytes.
                let record =
                    title(k).map(|_| unsafe { (handle(k) as *const [u64; 4]).read_unaligned() });
                // The entry of the list before, if its word was found from
                // this very record; and whether its word names bytes by
                // their place (the slots of those are in the entries' order).
                let before = (from_before && record.is_some() && built.records[i] == record)
                    .then(|| built.before[i]);
                let was_bytes = from_before && built.before_has_bytes(k);
                // Carried: a staged view's slot or the null slot, bytes'
                // place, the place of constants the card reads in place.
                let carries = |old: u32| match Own::of(old) {
                    Own::None => moved_same,
                    Own::Place => {
                        was_bytes
                            || built.words[k as usize] & jaxe_shader::emit::CONSTANTS_IN_HEAP != 0
                    }
                    Own::View | Own::Refused => false,
                };
                let kept = match before {
                    Some(old) if carries(old) => {
                        #[cfg(feature = "diagnostics")]
                        self.carry_checked(
                            list,
                            title(k),
                            host,
                            heap_key,
                            staged_here,
                            handle(k),
                            old,
                            built.words[k as usize],
                            was_bytes,
                        );
                        built.entries[i] = match Lasts::of(old) {
                            Lasts::Counts if emptied => old | OWED,
                            Lasts::Opening if opened => old | OWED,
                            _ => old,
                        };
                        if was_bytes {
                            built.set_bytes(k);
                        }
                        carried += 1;
                        continue;
                    }
                    // A single slot of the list's own with a view of the
                    // record: taken again for the same record, as at a walk
                    // again. (A constant view's bytes are taken anew.)
                    Some(old) if Own::of(old) != Own::Place => {
                        Some((Own::of(old), built.words[k as usize]))
                    }
                    _ => None,
                };
                if from_before {
                    built.found[k as usize / 64] |= 1 << (k % 64);
                }
                let t = title(k);
                let staged_rec = record.and_then(crate::descriptor::staged_record_words);
                let entry = match staged_rec
                    .as_ref()
                    .and_then(|r| bytes_word_with(list, host, Some(&mut self.memo), r))
                {
                    Some(word) => {
                        built.set_bytes(k);
                        Entry {
                            word,
                            owed: false,
                            lasts: Lasts::List,
                            own: Own::Place,
                        }
                    }
                    None => {
                        let read = reads.has(k);
                        let const_hint = if staged_rec.is_none() {
                            record.and_then(crate::descriptor::constant_record_words)
                        } else {
                            None
                        };
                        let ent = self.list_entry_with_const(
                            list,
                            t,
                            staged_rec,
                            const_hint,
                            host,
                            heap_key,
                            staged_here,
                            handle(k),
                            entry_kind(e),
                            read,
                            kept,
                        )?;
                        stage_owed |= read && ent.owed;
                        ent
                    }
                };
                changed |= entry.word != built.words[k as usize];
                built.words[k as usize] = entry.word;
                built.at[k as usize] = i as u16 + 1;
                if from_before {
                    built.records[i] = record;
                } else {
                    built.records.push(record);
                }
                built.entries[i] = walked(e, &entry);
            }
            built.owe();
            if changed {
                (built.chunk, built.offset) = self.put(list, heap_key, host, &built.words)?;
            }
            (built.part, built.list, built.live, built.heap, built.writes) =
                (self.part, list.id(), self.live.serial(), heap_key, writes);
            (built.counts, built.count, built.layout, built.made) = (now, count, layout, true);
            built.idle = 0;
            tablefill::add(
                if matches!(described, Described::Persistent(_)) {
                    N::BuiltPersistent
                } else {
                    N::BuiltTransient
                },
                1,
            );
            tablefill::add(N::Entries, built.entries.len() as u64);
            tablefill::add(
                N::Bytes,
                built
                    .bytes_bits
                    .iter()
                    .map(|&w| w.count_ones() as u64)
                    .sum::<u64>(),
            );
            if !from_before {
                return Some(stage_owed);
            }
            tablefill::add(N::Carries, 1);
            tablefill::add(N::Carried, carried);
            tablefill::add(N::CarriesInPlace, u64::from(!changed));
            // (The work owed by the carried entries this stage reads: below,
            // as a standing list's; not that of the entries found anew,
            // whose work this build did.)
            if stage_owed && built.owed == 0 {
                return Some(true);
            }
        }
        let _sw = TscAdd(&SC_STATS[5], rec_tsc());
        if built.counts.moved != now.moved {
            // Taken again by the function that built it: a word that changed
            // (a staged view's slot moved) is written with the rest anew, as
            // the draws recorded before read the list where it lies.
            tablefill::add(N::Retaken, 1);
            let mut changed = false;
            let mut stage_owed = false;
            let bytes_bits_len = built.bytes_bits.len();
            for i in 0..built.entries.len() {
                let e = built.entries[i];
                let k = e & tablefill::INDEX;
                // (Bytes named by their place lie there for the run.)
                let k_idx = k as usize / 64;
                let k_bit = 1u64 << (k % 64);
                if k_idx < bytes_bits_len && built.bytes_bits[k_idx] & k_bit != 0 {
                    continue;
                }
                let word = &mut built.words[k as usize];
                let kept = match Own::of(e) {
                    Own::None => None,
                    own => Some((own, *word)),
                };
                let read = reads.has(k);
                let entry = self.list_entry(
                    list,
                    title(k),
                    host,
                    heap_key,
                    staged_here,
                    handle(k),
                    entry_kind(e),
                    read,
                    kept,
                );
                let Some(entry) = entry else {
                    built.made = false;
                    return None;
                };
                stage_owed |= read && entry.owed;
                changed |= entry.word != *word;
                *word = entry.word;
                built.entries[i] = walked(e, &entry);
            }
            built.owe();
            if changed {
                let Some(place) = self.put(list, heap_key, host, &built.words) else {
                    built.made = false;
                    return None;
                };
                (built.chunk, built.offset) = place;
            }
            built.counts = now;
            return Some(stage_owed);
        }
        if built.counts != now {
            // What lasted until a count that moved is owed again: bits
            // emptied, a write lock on a buffer object opened.
            let emptied =
                (built.counts.buffers, built.counts.textures) != (now.buffers, now.textures);
            let opened = built.counts.objects != now.objects;
            if emptied {
                tablefill::add(N::Emptied, 1);
            }
            if opened {
                tablefill::add(N::Opened, 1);
            }
            for e in &mut built.entries {
                match Lasts::of(*e) {
                    Lasts::Counts if emptied => *e |= OWED,
                    Lasts::Opening if opened => *e |= OWED,
                    _ => {}
                }
            }
            built.owe();
            built.counts = now;
        }
        // Nothing owed by any entry: nothing to read.
        if built.owed == 0 {
            built.found.clear();
            if stands {
                tablefill::add(N::Found, 1);
                tablefill::add(N::Skipped, 1);
            }
            return Some(false);
        }
        // The work owed by the entries this stage reads: those it names,
        // then those the bind selects beside them.
        let mut worked = 0;
        let mut stage_owed = false;
        let mut work = |state: &mut Self, built: &mut Built, k: u32| {
            let i = usize::from(built.at[k as usize]) - 1;
            let e = built.entries[i];
            worked += 1;
            if let Some(lasts) = state.read_entry(
                list,
                title(k),
                built.words[k as usize],
                handle(k),
                entry_kind(e),
            ) {
                built.entries[i] = e & !(OWED | 3 << LASTS_SHIFT) | (lasts as u32) << LASTS_SHIFT;
                built.owed -= 1;
                built.owing[k as usize / 64] &= !(1 << (k % 64));
            } else {
                stage_owed = true;
            }
        };
        let owing_len = built.owing.len();
        let reads_bits_len = reads.bits.len();
        let loop_end = owing_len.min(reads_bits_len);
        let found_len = built.found.len();
        for at in 0..loop_end {
            // Direct indexing: bounds ensured by loop_end <= owing_len and reads_bits_len
            let found_word = if at < found_len { built.found[at] } else { 0 };
            let mut both = built.owing[at] & reads.bits[at] & !found_word;
            while both != 0 {
                work(self, built, at as u32 * 64 + both.trailing_zeros());
                both &= both - 1;
            }
        }
        for &k in reads.picks {
            if !reads.names(k) {
                let idx = k as usize / 64;
                // Combined owes + found check
                let owes_bit = 1u64 << (k % 64);
                if idx < owing_len && built.owing[idx] & owes_bit != 0 {
                    // Direct indexing: bounds ensured by idx < owing_len check above
                    let found_word = if idx < found_len { built.found[idx] } else { 0 };
                    if found_word & owes_bit == 0 {
                        work(self, built, k);
                    }
                }
            }
        }
        built.found.clear();
        if !stands {
            // (A list just built: not a bind of a standing list.)
        } else if worked == 0 {
            tablefill::add(N::Found, 1);
        } else {
            tablefill::add(N::Worked, 1);
            tablefill::add(N::WorkedEntries, worked);
        }
        Some(stage_owed)
    }

    /// Diagnostics builds: the word a build finds
    /// for the record at `handle`, against `word`, which the list carries
    /// for it from the list before as entry `old`. Found as a build finds it
    /// for a stage that does not read the entry (a view not staged yet is
    /// made, nothing is made readable). The first differences are said.
    #[cfg(feature = "diagnostics")]
    #[allow(clippy::too_many_arguments)]
    fn carry_checked(
        &mut self,
        list: &HostList,
        title: Option<u32>,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        staged_here: bool,
        handle: u64,
        old: u32,
        word: u32,
        was_bytes: bool,
    ) {
        use crate::tablefill::{self, N};
        let found = if was_bytes {
            bytes_word(list, host, handle)
        } else {
            self.list_entry(
                list,
                title,
                host,
                heap_key,
                staged_here,
                handle,
                entry_kind(old),
                false,
                None,
            )
            .filter(|e| e.own == Own::of(old))
            .map(|e| e.word)
        };
        tablefill::add(N::CarryCompared, 1);
        if found == Some(word) {
            return;
        }
        // A slot of a set of views of per-frame memory that ended (a new
        // frame began, or the set was full): a build makes the view again
        // in the thread's new set, and the list's word shows the same view
        // until the list ends (`stage::moved`), as a standing list's does.
        let record = crate::descriptor::staged_record(handle);
        if !was_bytes && Own::of(old) == Own::None && crate::descriptor::stage::of_ended_set(word) {
            tablefill::add(N::CarrySetEnded, 1);
            return;
        }
        tablefill::add(N::CarryDifferent, 1);
        static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::warn!(
                handle = format_args!("{handle:#x}"),
                word = format_args!("{word:#x}"),
                found = ?found.map(|w| format!("{w:#x}")),
                was_bytes,
                own = Own::of(old) as u32,
                record = ?record.map(|r| format!("i {:#x} generation {:#x} carried {:x?}", r.i, r.generation, r.carried)),
                quick = ?record.as_ref().and_then(crate::descriptor::stage::quick).map(|q| format!("{:#x} carried {}", q.index, q.carried)),
                "table lists: a list carries for a record another word than a build finds (the first 8 are said)"
            );
        }
    }

    /// The memory of a list's entry made readable for a stage that reads
    /// it, at a bind after the one that took its slot: `word` is the list's
    /// word for the record at `handle`, an entry its layout names as `kind`,
    /// and stands ([`Built`]). Whether nothing is owed at its next read, and
    /// for how long: the list's bits say its staged slot is ready
    /// ([`Seen`]), or `readable` gave a steady answer. The view is the one
    /// the record names, found with nothing taken or made: a staged view at
    /// the slot the record gives with one load (`stage::quick`), else the
    /// record's own view. `title`: as for [`State::list_entry`].
    fn read_entry(
        &mut self,
        list: &HostList,
        title: Option<u32>,
        word: u32,
        handle: u64,
        kind: ResourceType,
    ) -> Option<Lasts> {
        use crate::descriptor::stage;
        if title.is_none() {
            return Some(Lasts::List);
        }
        if let Some(r) = crate::descriptor::staged_record(handle)
            && let Some(q) = stage::quick(&r)
            && q.index == word
            && let Some(n) = stage::numbered(word)
        {
            if self.seen.named.test(n)
                && let Some(lasts) = self.seen.ready(list, n, kind, q.texture)
            {
                #[cfg(feature = "diagnostics")]
                self.repeat_checked(list, &r, !q.texture);
                count_view(Sight::Repeat);
                return Some(lasts);
            }
            if let Some(taken) = stage::find(&r, &self.live)
                && taken.index() == word
            {
                return match readable(list, kind, taken.view(), Some(&taken)) {
                    Some(steady) if self.seen.named.test(n) => {
                        self.seen.made_ready(list, n, steady);
                        Some(steady.lasts())
                    }
                    _ => None,
                };
            }
        }
        match crate::descriptor::view(handle) {
            Some(View::Constant(..)) | None => Some(Lasts::List),
            Some(view) => readable(list, kind, &view, None).map(Steady::lasts),
        }
    }

    /// The list at `at` (a root slot's of graphics or of compute, or a
    /// persistent table's), made empty where there is none yet.
    fn built_mut(&mut self, compute: bool, at: At) -> &mut Box<Built> {
        match at {
            At::Slot(slot) => &mut self.table_slots[usize::from(compute)][usize::from(slot)].built,
            At::Persistent(i) => {
                let idx = i as usize;
                if self.persistent.len() <= idx {
                    self.persistent.resize_with(idx + 1, Box::default);
                }
                let b = &mut self.persistent[idx];
                if !b.tracked {
                    b.tracked = true;
                    self.persistent_active.push(i);
                }
                b
            }
        }
    }

    /// The list at `at`, which [`State::built_mut`] has made.
    fn built_ref(&self, compute: bool, at: At) -> &Built {
        match at {
            At::Slot(slot) => &self.table_slots[usize::from(compute)][usize::from(slot)].built,
            At::Persistent(i) => &self.persistent[i as usize],
        }
    }

    /// Room for `n` words of lists in `list`'s scratch memory: the chunk
    /// they lie in (its buffer, as a number), their byte offset there and
    /// their CPU address. The chunk's raw view, what a stage reads its
    /// lists through (`t<SLOT_TABLES>`), is made at a single slot of the
    /// list's own when a list first lies in the chunk. None without scratch
    /// memory or a free slot.
    fn place(
        &mut self,
        list: &HostList,
        heap_key: usize,
        host: &crate::descriptor::host::HostHeap,
        n: usize,
    ) -> Option<(usize, u64, *mut u32)> {
        let bytes = (n as u64 * 4).max(4).next_multiple_of(16);
        let list_id = list.id();
        let (chunk, offset, to) = if bytes <= 4096 {
            if self.local_scratch.list_id != list_id
                || self.local_scratch.used + bytes > self.local_scratch.cap
            {
                let Some((buffer, base_offset, _, data)) = list.scratch_view(16384) else {
                    once!("draw: dropped, no scratch memory for a stage's table lists");
                    return None;
                };
                self.local_scratch.list_id = list_id;
                self.local_scratch.raw = buffer.as_raw() as usize;
                self.local_scratch.buffer = Some(buffer.to_owned());
                self.local_scratch.base_offset = base_offset;
                self.local_scratch.data = data as usize;
                self.local_scratch.cap = 16384;
                self.local_scratch.used = bytes;
                if self.last_list_view.0 != heap_key
                    || self.last_list_view.1 != self.local_scratch.raw
                {
                    let chunk = self.local_scratch.raw;
                    if let Some(&v) = self.list_views.get(&(heap_key, chunk)) {
                        self.last_list_view = (heap_key, chunk, v);
                    } else {
                        let view = self.single(heap_key, host)?;
                        // SAFETY: a live buffer.
                        let width = unsafe { self.local_scratch.buffer.as_ref()?.GetDesc() }.Width;
                        host.raw_at(view, self.local_scratch.buffer.as_ref()?, 0, width);
                        self.list_views.insert((heap_key, chunk), view);
                        self.last_list_view = (heap_key, chunk, view);
                    }
                }
                return Some((self.local_scratch.raw, base_offset, data.cast()));
            }
            let at = self.local_scratch.used;
            self.local_scratch.used = at + bytes;
            (
                self.local_scratch.raw,
                self.local_scratch.base_offset + at,
                (self.local_scratch.data + at as usize) as *mut u32,
            )
        } else {
            let Some((buffer, offset, _, to)) = list.scratch_view(bytes) else {
                once!("draw: dropped, no scratch memory for a stage's table lists");
                return None;
            };
            let chunk = buffer.as_raw() as usize;
            if (self.last_list_view.0 != heap_key || self.last_list_view.1 != chunk)
                && !self.list_views.contains_key(&(heap_key, chunk))
            {
                let view = self.single(heap_key, host)?;
                // SAFETY: a live buffer.
                let width = unsafe { buffer.GetDesc() }.Width;
                host.raw_at(view, &buffer, 0, width);
                self.list_views.insert((heap_key, chunk), view);
                self.last_list_view = (heap_key, chunk, view);
            }
            return Some((chunk, offset, to.cast()));
        };
        if self.last_list_view.0 != heap_key || self.last_list_view.1 != chunk {
            if let Some(&v) = self.list_views.get(&(heap_key, chunk)) {
                self.last_list_view = (heap_key, chunk, v);
            } else if let Some(buf) = self.local_scratch.buffer.clone() {
                let view = self.single(heap_key, host)?;
                // SAFETY: a live buffer.
                let width = unsafe { buf.GetDesc() }.Width;
                host.raw_at(view, &buf, 0, width);
                self.list_views.insert((heap_key, chunk), view);
                self.last_list_view = (heap_key, chunk, view);
            }
        }
        Some((chunk, offset, to))
    }

    /// `words` written into `list`'s scratch memory ([`State::place`]):
    /// their chunk and byte offset.
    fn put(
        &mut self,
        list: &HostList,
        heap_key: usize,
        host: &crate::descriptor::host::HostHeap,
        words: &[u32],
    ) -> Option<(usize, u64)> {
        let (chunk, offset, to) = self.place(list, heap_key, host, words.len())?;
        // SAFETY: room for these words of the list's scratch memory, which
        // nothing else writes.
        unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), to, words.len()) };
        Some((chunk, offset))
    }

    /// The word a table's list holds for the record at `handle`, an entry
    /// its layout names as `kind`: the host view slot of its staged view; a
    /// single slot of the list's own for a view not staged here; the null
    /// slot for no view. For a constant view, where its constants lie: their
    /// offset in the heap view, or a single slot of the list's own made a
    /// raw view of them ([`table_constants`]). `read`: the binding stage
    /// reads the entry, and the view's memory is made readable for `kind`.
    /// The entry says whether that work is owed at its next read by a
    /// stage: unless the list's bits say its staged slot is ready
    /// ([`Seen`]), or `readable` gave a steady answer for a view at a slot
    /// of the list's own; and how long the work done stands ([`Lasts`]). A
    /// constant view's place owes nothing while the list stands: its bytes
    /// were asked for when it was made. None if a single slot is needed and
    /// none is free. `title`: the index of the record's descriptor in its
    /// heap, none past the heap's end (the caller's [`entries_in`]).
    ///
    /// `kept`: at a walk again of a list, the entry's word as built when it
    /// is the list's own ([`Own`]): taken again where the record still asks
    /// for that kind of word, with its view's memory made readable again and
    /// nothing made.
    ///
    /// A staged slot the list named already whose view the list made
    /// readable with nothing left to do ([`Seen`]) is named with no more
    /// work: its record's slot is found with one load
    /// (`crate::descriptor::stage::quick`). Otherwise the view is taken
    /// (found, or made now; nothing is held for it, [`State::live`]) and
    /// made readable.
    #[allow(clippy::too_many_arguments)]
    fn list_entry(
        &mut self,
        list: &HostList,
        title: Option<u32>,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        staged_here: bool,
        handle: u64,
        kind: ResourceType,
        read: bool,
        kept: Option<(Own, u32)>,
    ) -> Option<Entry> {
        let record = title.and_then(|_| crate::descriptor::staged_record(handle));
        self.list_entry_with(
            list,
            title,
            record,
            host,
            heap_key,
            staged_here,
            handle,
            kind,
            read,
            kept,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn list_entry_with(
        &mut self,
        list: &HostList,
        title: Option<u32>,
        record: Option<crate::descriptor::Record>,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        staged_here: bool,
        handle: u64,
        kind: ResourceType,
        read: bool,
        kept: Option<(Own, u32)>,
    ) -> Option<Entry> {
        self.list_entry_with_const(
            list,
            title,
            record,
            None,
            host,
            heap_key,
            staged_here,
            handle,
            kind,
            read,
            kept,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn list_entry_with_const(
        &mut self,
        list: &HostList,
        title: Option<u32>,
        record: Option<crate::descriptor::Record>,
        const_hint: Option<(u64, u32)>,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        staged_here: bool,
        handle: u64,
        kind: ResourceType,
        read: bool,
        kept: Option<(Own, u32)>,
    ) -> Option<Entry> {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        use crate::descriptor::stage::{self, Found, Got};
        let count = |_what: usize| {
            #[cfg(feature = "diagnostics")]
            drawstat::add(_what, 1);
        };
        #[cfg(feature = "diagnostics")]
        let (staged_kind, constant_kind, single_kind, null_kind, elsewhere_kind) = (
            drawstat::LIST_STAGED,
            drawstat::LIST_CONSTANT,
            drawstat::LIST_SINGLE,
            drawstat::LIST_NULL,
            drawstat::LIST_ELSEWHERE,
        );
        #[cfg(feature = "diagnostics")]
        let constant_made_kind = drawstat::CONSTANTS_MADE;
        #[cfg(not(feature = "diagnostics"))]
        let (
            staged_kind,
            constant_kind,
            single_kind,
            null_kind,
            elsewhere_kind,
            constant_made_kind,
        ) = (0, 0, 0, 0, 0, 0);
        // The word kept for the entry, if it was of this kind.
        let kept_as = |own: Own| kept.and_then(|(was, word)| (was == own).then_some(word));
        // Diagnostics: an entry the layout names as constants whose record
        // is another view's (the stage reads that view's slot as a raw view
        // of constants).
        let as_constants = || {
            #[cfg(feature = "diagnostics")]
            drawstat::add(
                drawstat::CONSTANTS_OTHER_RECORD,
                u64::from(kind == ResourceType::Cbv),
            );
        };
        if title.is_none() {
            count(null_kind);
            return Some(Entry {
                word: host.title_null(),
                owed: false,
                lasts: Lasts::List,
                own: Own::None,
            });
        }
        // Named by the list already, with nothing left to make readable (or
        // nothing to make readable now: the stage does not read it).
        if staged_here
            && let Some(r) = &record
            && let Some(q) = stage::quick(r)
            && let Some(n) = stage::numbered(q.index)
            && self.seen.named.test(n)
        {
            let ready = self.seen.ready(list, n, kind, q.texture);
            if ready.is_some() || !read {
                #[cfg(feature = "diagnostics")]
                self.repeat_checked(list, r, read && !q.texture);
                count_view(if q.carried {
                    Sight::Carried
                } else {
                    Sight::Table
                });
                count_view(Sight::Repeat);
                count(staged_kind);
                as_constants();
                let lasts = ready.unwrap_or(Lasts::Counts);
                return Some(Entry {
                    word: q.index,
                    owed: ready.is_none(),
                    lasts,
                    own: Own::None,
                });
            }
        }
        // What follows a view's slot: its memory made readable if the stage
        // reads the entry.
        let after = |view: &View, staged: Option<&stage::Taken>| {
            if read {
                readable(list, kind, view, staged)
            } else {
                None
            }
        };
        // A buffer view the stage reads left null: counted by why for the
        // stage's program (`crate::nullviews`).
        #[cfg(feature = "diagnostics")]
        crate::nullviews::clear();
        let null_read = |_view: &View| {
            #[cfg(feature = "diagnostics")]
            if read {
                crate::nullviews::note(
                    crate::nullviews::buffer_why(crate::nullviews::last()),
                    0,
                    0,
                    _view,
                );
            }
        };
        let view = match record {
            Some(r) if staged_here => match stage::take(&r, &self.live) {
                Got::Staged(taken) => {
                    // What its making noted (a structured view read raw).
                    #[cfg(feature = "diagnostics")]
                    let why = taken.why();
                    #[cfg(not(feature = "diagnostics"))]
                    let why = 0;
                    #[cfg(feature = "diagnostics")]
                    if read {
                        crate::nullviews::note(
                            crate::nullviews::buffer_why(why),
                            0,
                            0,
                            taken.view(),
                        );
                    }
                    let index = taken.index();
                    let n = stage::numbered(index);
                    count_view(match (taken.made, taken.found) {
                        (true, _) => Sight::Made,
                        (false, Found::Table) => Sight::Table,
                        (false, Found::Carried) => Sight::Carried,
                        (false, Found::Fallback) => Sight::Fallback,
                    });
                    match n {
                        Some(n) if self.seen.named.test(n) => count_view(Sight::Repeat),
                        _ => {
                            count_view(Sight::First);
                            if let Some(n) = n {
                                self.seen.named.set(n);
                            }
                        }
                    }
                    let texture = crate::descriptor::host::is_texture_view(taken.view());
                    // (A view whose making noted something is made
                    // readable at every use: the note is counted so.)
                    let mut ready = n.and_then(|n| self.seen.ready(list, n, kind, texture));
                    if ready.is_none()
                        && let Some(steady) = after(taken.view(), Some(&taken))
                        && let Some(n) = n
                        && why == 0
                    {
                        self.seen.made_ready(list, n, steady);
                        ready = self.seen.ready(list, n, kind, texture);
                    }
                    // Owed at its next read unless the list's bits say the
                    // slot is ready for the kind.
                    count(staged_kind);
                    as_constants();
                    let lasts = ready.unwrap_or(Lasts::Counts);
                    return Some(Entry {
                        word: index,
                        owed: ready.is_none(),
                        lasts,
                        own: Own::None,
                    });
                }
                Got::Direct(view) | Got::Other(view) => Some(view),
                Got::Refused(view) => {
                    null_read(&view);
                    let index = match kept_as(Own::Refused) {
                        Some(index) => index,
                        None => {
                            let index = self.single(heap_key, host)?;
                            host.make_null_for(index, &view);
                            index
                        }
                    };
                    let steady = after(&view, None);
                    count(single_kind);
                    as_constants();
                    return Some(Entry {
                        word: index,
                        owed: steady.is_none(),
                        lasts: lasts_of(steady),
                        own: Own::Refused,
                    });
                }
                Got::Gone => None,
            },
            _ => {
                if let Some((addr, size)) = const_hint {
                    Some(View::Constant(addr, size))
                } else {
                    let view = crate::descriptor::view(handle);
                    if record.is_some()
                        && view
                            .as_ref()
                            .is_some_and(|v| !matches!(v, View::Constant(..)))
                    {
                        count(elsewhere_kind);
                    }
                    view
                }
            }
        };
        let constants = |word: u32| {
            Some(Entry {
                word,
                owed: false,
                lasts: Lasts::List,
                own: Own::Place,
            })
        };
        // A constant view's place, kept: its bytes were asked for when it was
        // made.
        if matches!(view, Some(View::Constant(..)))
            && let Some(word) = kept_as(Own::Place)
        {
            count(constant_kind);
            return constants(word);
        }
        match view {
            // The null constant view (no address, or no bytes): the
            // console's view of no bytes reads zeros, so does the raw view
            // the shader reads it through. (A raw view of its scratch would
            // hold no fewer than four bytes, which no fill writes.)
            Some(View::Constant(address, size)) if address == 0 || size == 0 => {
                let index = self.null_constants(heap_key, host)?;
                count(constant_kind);
                #[cfg(feature = "diagnostics")]
                drawstat::add(drawstat::CONSTANTS_NULL, 1);
                constants(index)
            }
            // A constant view: where its constants lie, for the shader's
            // raw loads (`jaxe_shader::emit::SLOT_TABLES`).
            Some(View::Constant(address, size)) => match table_constants(
                list,
                host,
                &mut self.memo,
                &mut self.local_scratch,
                address,
                size,
            ) {
                Some(Constants::InHeap(units)) => {
                    count(constant_kind);
                    // Diagnostics: the bytes kept for the compare once the
                    // list has run (`crate::constcheck`); and an entry the
                    // layout names as another kind of view, which reads the
                    // null slot for this dword.
                    #[cfg(feature = "diagnostics")]
                    {
                        list.heap_constants(address, size, self.pipeline);
                        drawstat::add(
                            drawstat::CONSTANTS_OTHER_KIND,
                            u64::from(kind != ResourceType::Cbv),
                        );
                    }
                    constants(jaxe_shader::emit::CONSTANTS_IN_HEAP | units)
                }
                Some(Constants::At(buffer, offset)) => {
                    let index = self.single(heap_key, host)?;
                    // (With the room a constant buffer view of them had:
                    // each source holds them on 256 bytes.)
                    host.raw_at(
                        index,
                        &buffer,
                        offset,
                        u64::from(size).next_multiple_of(256),
                    );
                    count(constant_kind);
                    count(constant_made_kind);
                    constants(index)
                }
                None => {
                    count(null_kind);
                    Some(Entry {
                        word: host.title_null(),
                        owed: false,
                        lasts: Lasts::List,
                        own: Own::None,
                    })
                }
            },
            Some(view) => {
                let index = match kept_as(Own::View) {
                    Some(index) => index,
                    None => {
                        let index = self.single(heap_key, host)?;
                        if let Some(resource) = host.make_held(index, &view) {
                            self.held.push(HeldResource(resource));
                        }
                        index
                    }
                };
                null_read(&view);
                let steady = after(&view, None);
                count(single_kind);
                as_constants();
                Some(Entry {
                    word: index,
                    owed: steady.is_none(),
                    lasts: lasts_of(steady),
                    own: Own::View,
                })
            }
            None => {
                once!("table entry: one its layout names holds no view, it is given the null slot");
                count(null_kind);
                Some(Entry {
                    word: host.title_null(),
                    owed: false,
                    lasts: Lasts::List,
                    own: Own::None,
                })
            }
        }
    }

    /// A list's entry for the view whose record is at `handle`, made in a
    /// single slot of the stage's own list, for a stage whose program takes
    /// as a slot alone an entry named by its bytes' place ([`bytes_word`],
    /// `slot_views`); the view's
    /// memory made readable as `kind`, the layout's class of the entry. The
    /// null slot where the record names no view; None if no single slot is
    /// free.
    fn view_entry(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        handle: u64,
        kind: ResourceType,
        now: Counts,
    ) -> Option<(u32, bool)> {
        // SAFETY: `handle` points to a valid 32-byte slot in the view heap (bytes tracked via bytes_bits bitset).
        let raw = unsafe { (handle as *const [u64; 4]).read_unaligned() };
        let key = (heap_key, kind, raw);
        let list_id = list.id();
        let part = self.part;
        if let Some(&mut (
            index,
            ref view,
            ref mut cached_owed,
            ref mut clist,
            ref mut cpart,
            ref mut cnow,
        )) = self.list_bytes_views.get_mut(&key)
        {
            if *cached_owed || *clist != list_id || *cpart != part || *cnow != now {
                *cached_owed = readable(list, kind, view, None).is_none();
                *clist = list_id;
                *cpart = part;
                *cnow = now;
            }
            return Some((index, *cached_owed));
        }
        let Some(view) = crate::descriptor::view(handle) else {
            return Some((host.title_null(), false));
        };
        let index = self.single(heap_key, host)?;
        if let Some(resource) = host.make_held(index, &view) {
            self.held.push(HeldResource(resource));
        }
        let owed = readable(list, kind, &view, None).is_none();
        crate::tablefill::add(crate::tablefill::N::ByteViews, 1);
        self.list_bytes_views
            .insert(key, (index, view, owed, list_id, part, now));
        Some((index, owed))
    }

    /// A list's entry for `view`, at a place the shader moves halves
    /// through, shown as `twin`, its unsigned twin (`crate::halves`): a
    /// single slot of the stage's own list; the view's memory made readable
    /// as `kind`, the layout's class of the entry. None if no single slot is
    /// free.
    fn twin_entry(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        view: &View,
        twin: &View,
        kind: ResourceType,
    ) -> Option<(u32, bool)> {
        let index = self.single(heap_key, host)?;
        if let Some(resource) = host.make_held(index, twin) {
            self.held.push(HeldResource(resource));
        }
        let owed = readable(list, kind, view, None).is_none();
        crate::halves::add(crate::halves::N::Twins, 1);
        Some((index, owed))
    }

    /// Diagnostics builds, at an entry of
    /// record `r` named with no more work as a staged slot: (`refreshed`: a
    /// buffer view made readable) the list has its refresh, or holds its
    /// copy whose card buffer is the layer's; of a buffer object's copy, if
    /// no write lock on an object opened since the bind's count ([`Seen`])
    /// and one on this object is open, the list noted its use under the open
    /// lock (the lock was open at the ask the slot's bit stands on).
    #[cfg(feature = "diagnostics")]
    fn repeat_checked(&self, list: &HostList, r: &crate::descriptor::Record, refreshed: bool) {
        use crate::descriptor::host::drawstat;
        drawstat::add(drawstat::REPEAT_COMPARED, 1);
        let Some(taken) = crate::descriptor::stage::find(r, &self.live) else {
            return;
        };
        let Some(((shadow, address, len), _, _)) = taken.answer().filter(|_| refreshed) else {
            return;
        };
        if !shadow.refresh_asked(list, address, len) {
            repeat_differs(
                "a staged buffer view's refresh or its copy's hold",
                address,
                list.refresh_key().1,
            );
        }
        if let Some(object) = shadow.object()
            && object.in_class()
            && self.seen.opened == crate::bufobj::opened()
            && object.lock_open()
            && !list.noted_open_use(object)
        {
            repeat_differs(
                "a buffer object's use under an open write lock",
                address,
                self.seen.opened,
            );
        }
    }

    /// The slot of the list's own, in the view heap `heap_key`, that reads
    /// zeros as a raw view: what a table's null constant view is read
    /// through. Made at the list's first such entry, held with its other
    /// dynamic slots; kept in `list_views` under no chunk.
    fn null_constants(
        &mut self,
        heap_key: usize,
        host: &crate::descriptor::host::HostHeap,
    ) -> Option<u32> {
        if let Some(&index) = self.list_views.get(&(heap_key, 0)) {
            return Some(index);
        }
        let index = self.single(heap_key, host)?;
        host.null_raw_at(index);
        self.list_views.insert((heap_key, 0), index);
        Some(index)
    }

    /// A single dynamic slot of the view heap `heap_key`
    /// for this list, taken [`SINGLES_AT_ONCE`] at a time and held with the
    /// list's other dynamic slots until its submission has run.
    fn single(&mut self, heap_key: usize, host: &crate::descriptor::host::HostHeap) -> Option<u32> {
        if self.singles.0 != heap_key {
            self.singles = (heap_key, Vec::new());
        }
        if let Some(index) = self.singles.1.pop() {
            return Some(index);
        }
        let (first, n) = match host.dynamic(SINGLES_AT_ONCE) {
            Some(first) => (first, SINGLES_AT_ONCE),
            None => (host.dynamic(1)?, 1),
        };
        self.dynamic.push((heap_key, first, n));
        #[cfg(feature = "diagnostics")]
        crate::descriptor::host::drawstat::add(
            crate::descriptor::host::drawstat::LIST_SINGLES,
            u64::from(n),
        );
        self.singles.1.extend((first + 1..first + n).rev());
        Some(first)
    }

    /// The first draws, at debug level: what they bind and read
    /// (diagnostics builds).
    #[cfg(feature = "diagnostics")]
    fn trace(&self, kind: &str, count: u32, first: u32) {
        static TRACED: AtomicU64 = AtomicU64::new(0);
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        let listed = crate::capture::listed(crate::queue::presented() + 1);
        let logged = listed || TRACED.fetch_add(1, Ordering::Relaxed) < 64;
        let targets: Vec<String> = self
            .targets
            .iter()
            .filter_map(|&t| crate::resource::host_made(t as This))
            .map(|t| {
                // SAFETY: a live resource.
                let d = unsafe { t.GetDesc() };
                format!("{}x{} f{}", d.Width, d.Height, d.Format.0)
            })
            .collect();
        let v = self.vertex[0];
        let line = format!(
            "{kind} {count} from {first} topology {} pipeline {:#x} targets {targets:?} vb {:#x}+{} stride {} reads {:?}",
            self.topology,
            self.pipeline,
            v.address,
            v.size,
            v.stride,
            self.reads(false)
        );
        if logged {
            tracing::debug!("draw {line}");
        }
        let mut frame = FRAME.lock().unwrap_or_else(|e| e.into_inner());
        if frame.len() < 256 {
            frame.push(line);
        }
    }

    /// What a draw's shaders read, one line per used resource (diagnostics
    /// builds).
    #[cfg(feature = "diagnostics")]
    fn reads(&self, compute: bool) -> Vec<String> {
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return vec!["no host pipeline".into()];
        };
        let mut out = Vec::new();
        for stage in &p.stages {
            let t = stage.translated();
            for u in &t.used {
                let what = match (u.root, self.roots_ref(compute).get(usize::from(u.slot))) {
                    (RootType::Table, Some(Root::Table(table))) => {
                        let handle = table + u64::from(u.table_offset_dwords) * 4;
                        describe(crate::descriptor::view(handle).as_ref())
                    }
                    (root, _) => format!("{root:?}"),
                };
                out.push(format!(
                    "{} {:?} s{}+{}: {what}",
                    stage.shader.hash, u.kind, u.slot, u.table_offset_dwords
                ));
            }
        }
        out
    }

    /// With frame generation (`crate::hudless`), before a draw into one
    /// colour target without depth: if the target is one the title
    /// presents, the draw is told there, where the colour without the
    /// interface is copied in front of the title's interface composite.
    /// `triangle`: one triangle, one instance (the composite's shape).
    /// Only copies and barriers are recorded; the target is moved back to
    /// a render target by the draw's own preparation.
    fn before_shown_target(&self, list: &HostList, triangle: bool) {
        if self.depth != 0 {
            return;
        }
        let &[target] = self.targets.as_slice() else {
            return;
        };
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return;
        };
        if p.compute || p.mesh {
            return;
        }
        crate::hudless::before_target_draw(list, target as This, p, triangle);
    }

    pub(crate) fn draw(
        &mut self,
        list: &HostList,
        vertices: u32,
        instances: u32,
        first: u32,
        first_instance: u32,
    ) {
        #[cfg(feature = "bench")]
        let _producer = crate::producer_trace::time(crate::producer_trace::Kind::Draw);
        if (vertices == 0 || instances == 0) && self.empty_draw(list) {
            return;
        }
        if self.masked_out() {
            return;
        }
        #[cfg(feature = "diagnostics")]
        self.trace("draw", vertices, first);
        if crate::hudless::wanted() {
            self.before_shown_target(list, vertices == 3 && instances == 1);
        }
        let ready = self.prepare(list, false);
        // A pipeline with the rectangle geometry stage draws the title's
        // vertices as they are; any other gets its rectangles expanded.
        let rects = self.topology == RECTANGLES && !self.completes_rects();
        let ran = ready.is_ok() && (!rects || self.rectangles(list, vertices, first));
        if rects {
            // (the expansion set vertex buffers of its own on the host list)
            self.input_vertex = None;
        }
        if ran {
            // Rectangles were expanded into their own vertex buffers.
            let (count, from) = if rects {
                (vertices / 3 * 6, 0)
            } else {
                (vertices, first)
            };
            #[cfg(feature = "diagnostics")]
            list.note_op(|| self.op_text(format!("draw {count}x{instances}"), false));
            #[cfg(not(feature = "diagnostics"))]
            list.note_program(|| self.program_text("draw"));
            #[cfg(feature = "diagnostics")]
            self.draw_bytes(list, None);
            #[cfg(feature = "diagnostics")]
            let cells = self.cells_before(list);
            #[cfg(feature = "diagnostics")]
            let recorded = self.record_before(list, false, || {
                format!("draw {count}x{instances} from {from} instance {first_instance}")
            });
            // SAFETY: an open list with everything set.
            list.note_gpu_work();
            unsafe {
                list.list
                    .DrawInstanced(count, instances, from, first_instance)
            };
            #[cfg(feature = "diagnostics")]
            crate::passrec::after(list, recorded);
            #[cfg(feature = "diagnostics")]
            self.cells_after(list, cells);
            #[cfg(feature = "diagnostics")]
            self.note_views(list, false, None);
            DRAWN.add(1);
        }
        self.queried(list, ran);
        if !ran {
            lost_draw(self.pipeline, ready.err().unwrap_or(Miss::Rectangle));
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }

    /// A title draw on `list`, recorded on the host if `ran`: the title's
    /// occlusion queries open there note it (`crate::query::drawn`), with
    /// the host pipeline's depth, stencil and blend state and the targets
    /// it drew into (diagnostics).
    pub(crate) fn queried(&self, list: &HostList, ran: bool) {
        let queried = list.queries().open();
        if let Some(frame) = crate::lighting::trace_frame()
            && let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This)
            && !p.compute
        {
            for stage in &p.stages {
                crate::lighting::trace_pass(frame, &stage.shader.hash, ran, queried);
            }
        }
        if !queried {
            return;
        }
        crate::query::drawn(list, ran, || {
            match crate::pipeline::host_pipeline(self.pipeline as This) {
                Some(p) if ran => format!(
                    "{}; {} colour targets, depth target {}",
                    if p.state.is_empty() {
                        "no state"
                    } else {
                        &p.state
                    },
                    self.targets.len(),
                    self.depth != 0
                ),
                _ => "not drawn".to_owned(),
            }
        });
    }

    /// Whether the bound pipeline completes rectangles itself, in the
    /// geometry stage rectangle pipelines get (`HostPipeline::rects`).
    fn completes_rects(&self) -> bool {
        crate::pipeline::host_pipeline(self.pipeline as This).is_some_and(|p| p.rects)
    }

    /// Binds vertex buffers holding the rectangles of vertices `first..first
    /// + count` as triangles, made when the list is submitted.
    fn rectangles(&self, list: &HostList, count: u32, first: u32) -> bool {
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return false;
        };
        let rects = u64::from(count / 3);
        for slot in 0..32 {
            let elements: Vec<(u32, u32)> = p
                .inputs
                .iter()
                .filter(|e| e.slot == slot && !e.per_instance)
                .map(|e| (e.offset, e.format))
                .collect();
            if elements.is_empty() {
                continue;
            }
            let v = self.vertex[slot as usize];
            let stride = u64::from(v.stride);
            let from = v.address + u64::from(first) * stride;
            if v.address == 0
                || stride == 0
                || !vertices_fit(first, count, stride, u64::from(v.size))
                || crate::shadow::find(from, rects * 3 * stride).is_none()
            {
                once!(slot, "rectangles: vertices outside their buffer, not drawn");
                return false;
            }
            // Vertices in memory the GPU owns: title memory there holds
            // nothing (said once, counted).
            if crate::regions::touches_owned(from as usize, (rects * 3 * stride) as usize) {
                crate::regions::refused(
                    crate::regions::Refused::Rects,
                    from as usize,
                    (rects * 3 * stride) as usize,
                );
                return false;
            }
            let Some((gpu, to)) = list.scratch(rects * 6 * stride) else {
                return false;
            };
            // A piece's address is not memory: its system copy is read
            // (`crate::pieces`).
            let address = from;
            let from =
                crate::pieces::readable(from, rects * 3 * stride, crate::pieces::Reader::Rects);
            // No live piece behind a piece's address: nothing to read.
            if crate::pieces::holds(from, 1) {
                once!(
                    slot,
                    "rectangles: vertices at a piece's address with no piece, not drawn"
                );
                return false;
            }
            // A piece's system copy lies in the streaming allocator's arena,
            // whose blocks' pages are decommitted at their release
            // (`crate::pager`), which nothing orders with the submission
            // that reads them.
            let system_copy = from != address;
            let (from, to, stride) = (from as usize, to as usize, stride as usize);
            let n = rects as usize;
            list.defer_host_read(from as *const u8, n * 3 * stride, move || {
                // The vertices are read in place, at submission: no change
                // of mapping under the read (see
                // `crate::watch::title_memory_reading`).
                let _mapped = crate::watch::title_memory_reading(from, n * 3 * stride);
                // SAFETY: the scratch memory is the list's.
                let dst = unsafe { std::slice::from_raw_parts_mut(to as *mut u8, n * 6 * stride) };
                if system_copy {
                    // A piece's system copy may be gone by now: copied with
                    // a read that fails instead of faulting. Gone, the
                    // vertices are zeros: every vertex the same, triangles
                    // of no area, nothing drawn (but by a vertex shader
                    // that places vertices by `SV_VertexID`).
                    let mut src = vec![0u8; n * 3 * stride];
                    if crate::safecopy::copy_known(from as *const u8, src.as_mut_ptr(), src.len()) {
                        crate::primitive::expand_rects(&src, dst, stride, &elements);
                    } else {
                        dst.fill(0);
                        crate::pieces::rects_gone();
                    }
                    return;
                }
                // SAFETY: the vertices lie in a title buffer (checked when
                // recorded).
                let src = unsafe { std::slice::from_raw_parts(from as *const u8, n * 3 * stride) };
                crate::primitive::expand_rects(src, dst, stride, &elements);
            });
            let view = D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: gpu,
                SizeInBytes: (rects * 6 * stride as u64) as u32,
                StrideInBytes: v.stride,
            };
            // SAFETY: an open list; the view names live scratch memory.
            unsafe { list.list.IASetVertexBuffers(slot, Some(&[view])) };
        }
        true
    }

    pub(crate) fn draw_indexed(
        &mut self,
        list: &HostList,
        indices: u32,
        instances: u32,
        first: u32,
        base: i32,
        first_instance: u32,
    ) {
        #[cfg(feature = "bench")]
        let _producer = crate::producer_trace::time(crate::producer_trace::Kind::Draw);
        if (indices == 0 || instances == 0) && self.empty_draw(list) {
            return;
        }
        if self.masked_out() {
            return;
        }
        #[cfg(feature = "diagnostics")]
        self.trace("indexed", indices, first);
        // Indexed rectangles are drawn by the rectangle geometry stage
        // alone (nothing expands them on the CPU).
        let lost = self.topology == RECTANGLES && !self.completes_rects();
        if lost {
            once!("rectangles: indexed ones not drawn");
        }
        if crate::hudless::wanted() {
            self.before_shown_target(list, false);
        }
        let ready = if lost {
            Err(Miss::Rectangle)
        } else {
            self.prepare(list, true)
        };
        let ran = ready.is_ok();
        if ran {
            #[cfg(feature = "diagnostics")]
            list.note_op(|| self.op_text(format!("indexed {indices}x{instances}"), false));
            #[cfg(not(feature = "diagnostics"))]
            list.note_program(|| self.program_text("indexed"));
            #[cfg(feature = "diagnostics")]
            self.draw_bytes(list, None);
            #[cfg(feature = "diagnostics")]
            let cells = self.cells_before(list);
            #[cfg(feature = "diagnostics")]
            let recorded = self.record_before(list, false, || {
                format!("indexed {indices}x{instances} from {first} base {base} instance {first_instance}")
            });
            // SAFETY: an open list with everything set.
            list.note_gpu_work();
            let coarse = vrs::begin(self, list, indices);
            // SAFETY: the indexed draw and both shading-rate commands share this open list.
            unsafe {
                list.list.DrawIndexedInstanced(indices, instances, first, base, first_instance);
                if coarse {
                    list.list7.RSSetShadingRate(D3D12_SHADING_RATE_1X1, None);
                }
            }
            #[cfg(feature = "diagnostics")]
            crate::passrec::after(list, recorded);
            #[cfg(feature = "diagnostics")]
            self.cells_after(list, cells);
            #[cfg(feature = "diagnostics")]
            self.note_views(list, false, None);
            DRAWN.add(1);
        }
        self.queried(list, ran);
        if !ran {
            lost_draw(self.pipeline, ready.unwrap_err());
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }
}

impl State {
    /// Indirect execution of a one-argument signature of `kind` (PC
    /// numbering: 0 draw, 1 indexed draw, 2 dispatch, 10 mesh dispatch) with
    /// records `stride` bytes apart at title address `arguments`, and the
    /// record count at `count` if the title gives one: the GPU reads them
    /// from the buffer's host copy, where earlier dispatches may have
    /// written them. Return the reason if the host drops it.
    pub(crate) fn execute_indirect(
        &mut self,
        list: &HostList,
        (kind, stride, max): (u32, u32, u32),
        arguments: u64,
        count: Option<u64>,
    ) -> Result<(), &'static str> {
        let fog = self.pending_fog();
        if crate::perf_flags::stage_barriers() {
            list.stages.shader(kind == 2);
        }
        let prior = self.reflection.take();
        // Skip before the argument clamp can mutate the indirect buffer.
        if crate::pipeline::is_skipped(self.pipeline as This) {
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_drop(self.pipeline as This);
            return Err("skipped shader");
        }
        if crate::pipeline::is_builder(self.pipeline as This) {
            return Err("builder pipeline");
        }
        const DRAW: u32 = 0;
        const INDEXED: u32 = 1;
        const DISPATCH: u32 = 2;
        use crate::indirect::MESH;
        // (done: nothing of it exists)
        if kind != DISPATCH && self.masked_out() {
            return Ok(());
        }
        let source_pipeline = self.pipeline as This;
        let dropped = |reason: &'static str| {
            crate::pipeline::attribute(source_pipeline, Miss::Indirect);
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_why(format!("indirect kind {kind}: {reason}"));
            Err(reason)
        };
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            if kind == DISPATCH { crate::pipeline::chain_drop(self.pipeline as This, "no_indirect_pipeline"); }
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_drop(self.pipeline as This);
            crate::pipeline::attribute(
                self.pipeline as This,
                crate::pipeline::missing_cause(self.pipeline as This),
            );
            return Err("no host pipeline");
        };
        if kind == DISPATCH && p.compute
            && let Some(stage) = p.stages.first()
            && let Some(why) = crate::lighting::prune(&stage.shader.hash, max == 0, || {
                !crate::rt::armed() && (stage.heap_structures || stage.root_srvs.iter()
                    .any(|&(slot, _)| jaxe_shader::emit::sites::is_rtas_slot(slot)))
            })
        {
            if why == crate::lighting::Prune::Unbound {
                // Preserve the same bind failure and diagnostics as the late path.
                crate::lighting::dispatch(list, &stage.shader, false);
                crate::pipeline::attribute(source_pipeline, Miss::Bind);
                return Err("compute bind failed");
            }
            return Ok(());
        }
        // Indirect rectangles (the title's tiled lighting, 256
        // indirect draws a frame, makes their corners from the vertex
        // number) are completed by the pipeline's geometry stage: the
        // arguments stay the title's, three vertices a rectangle. They
        // cannot be expanded on the CPU, which does not know their count.
        // shortcut: in a pipeline without that stage, a rectangle with no
        // per-vertex inputs is drawn as its first triangle (three vertices,
        // half of it), and one with vertex buffers is not drawn.
        let made_rects = !p.rects
            && kind == DRAW
            && self.topology == RECTANGLES
            && !p.inputs.iter().any(|e| !e.per_instance);
        if made_rects {
            once!("rectangles: indirect ones without vertex inputs drawn as their first triangle");
        }
        if kind == DISPATCH && self.sky_miss_left_out(p) {
            once!(
                "reflections' miss program left out for opaque surfaces: ray tracing off or JAXE_RAYMISS_KEEP=0 (=1 runs it)"
            );
            crate::pipeline::attribute(self.pipeline as This, Miss::Reflection);
            return Err("reflection miss disabled");
        }
        let matches_kind = match kind {
            DRAW | INDEXED => {
                (self.topology != RECTANGLES || made_rects || p.rects) && !p.compute && !p.mesh
            }
            MESH => !p.compute && p.mesh,
            DISPATCH => p.compute,
            _ => false,
        };
        if !matches_kind {
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_why(format!(
                "indirect kind {kind}: pipeline mismatch (compute {}, mesh {}, topology {})",
                p.compute, p.mesh, self.topology
            ));
            crate::pipeline::attribute(self.pipeline as This, Miss::Kind);
            return Err("pipeline mismatch");
        }
        let len = u64::from(stride) * u64::from(max.max(1));
        let Some(args) = self.memo.lend(arguments, len, Asker::Indirect) else {
            return dropped("arguments outside title buffers");
        };
        let counter = match count {
            Some(at) => match self.memo.find(at, 4, Asker::Indirect) {
                Some(s) => Some((s, at)),
                None => {
                    return dropped("count outside title buffers");
                }
            },
            None => None,
        };
        if kind == MESH && p.mesh_emu.is_some() {
            if max == 0 {
                return Ok(());
            }
            let gpu = args.gpu(arguments);
            let safe = crate::mesh_emu::safe_indirect_count(
                args.left(arguments),
                stride,
                max,
                (gpu & 15) as u32,
            );
            if safe == 0 {
                return dropped("invalid emulated mesh indirect arguments");
            }
            let len = u64::from(stride) * u64::from(safe - 1) + 4;
            args.refresh(list, arguments, len, Ask::sized(Who::Indirect, len));
            list.keep(&args.buffer);
            let (count_gpu, has_count) = if let Some((buf, at)) = counter {
                if at % 4 != 0 || buf.left(at) < 4 {
                    return dropped("invalid emulated mesh count");
                }
                buf.refresh(list, at, 4, Ask::sized(Who::Indirect, 4));
                list.keep(&buf.buffer);
                (buf.gpu(at), 1)
            } else {
                (gpu, 0)
            };
            let params = [
                safe,
                stride,
                0,
                0,
                (gpu & 15) as u32,
                (count_gpu & 15) as u32,
                if safe == 1 && has_count == 0 { 0 } else { crate::mesh_emu::RECORDS + has_count },
                0,
            ];
            let p = self.quad_pipeline(p);
            let ran = self
                .emulated_mesh(list, p, 1, Some((gpu & !15, count_gpu & !15, params)), &mut Default::default())
                .is_ok();
            self.memo.lent = Some(args);
            self.queried(list, ran);
            return if ran {
                Ok(())
            } else {
                dropped("Polaris mesh emulation failed")
            };
        }
        // Recorded and direct calls converge here. Validate the host
        // offsets too, since the containing shadow may start before the
        // resource, and never submit graphics work on a compute list.
        if max == 0 {
            return Ok(());
        }
        let Some(offset) = args.offset_in(arguments) else {
            return dropped("indirect arguments outside shadow");
        };
        if !valid_indirect_layout(kind, stride, list.kind)
            || !indirect_span(offset, len, args.left(arguments), args.host_shape().0)
            || counter.as_ref().is_some_and(|(s, at)| {
                !s.offset_in(*at).is_some_and(|off| indirect_span(off, 4, s.left(*at), s.host_shape().0))
            })
        {
            return dropped("invalid host indirect layout, range or command list type");
        }
        let Some(signature) = matches!(kind, DRAW | INDEXED | DISPATCH | MESH)
            .then(|| host_signature(kind, stride))
            .flatten()
        else {
            return dropped("no host signature");
        };
        // A dispatch by a program that takes the number of its first group,
        // which may have more groups than the host runs in one dimension:
        // in parts if its program's record can pass that
        // (`crate::indirect::bounded` says no), else as the title made it.
        let based = if kind == DISPATCH && max == 1 && count.is_none() {
            group_base(p)
        } else {
            None
        };
        let exempt = based
            .and(p.stages.first())
            .and_then(|stage| crate::indirect::bounded(stage.shader.hash.as_str()));
        let parts = based
            .filter(|_| exempt.is_none())
            .zip(host_signature(DISPATCH, crate::indirect::PART_BYTES as u32));
        use std::borrow::Cow;
        let (reads_from, at, mesh_check) = {
            args.refresh(list, arguments, len, Ask::sized(Who::Indirect, len));
            if let Some((s, at)) = &counter {
                s.refresh(list, *at, 4, Ask::sized(Who::Indirect, 4));
            }
            // The title's own record is executed where it is, in its host
            // copy: an indirect execution as the title made it. By the
            // title's ordering a record holds what its writer put there when
            // it is executed (its barrier to execute-indirect after the
            // write, passed through, or its wait for the writer's value: a
            // barrier at the start of the host list after it, `crate::list`
            // `cut`). Split work, guarded RT and guarded mesh draws use scratch.
            use jaxe_shader::emit::rdna4;
            let mut mesh_check = None;
            let mut dispatch_checked = false;
            let bounded = if parts.is_some() {
                crate::indirect::bound_split(list, (&args.buffer, offset))
                    .map(|(scratch, at)| (Cow::Owned(scratch), at))
            } else if kind == DISPATCH && max != 0 && rdna4::enabled(rdna4::DISPATCH)
                && let Some(stage) = p.stages.first()
                && crate::indirect::guard_rt(&stage.shader.hash, stage.heap_structures || stage.plan.structures)
            {
                let count = counter.as_ref().map(|(s, at)| (&s.buffer, s.offset(*at)));
                let checked = crate::indirect::bound_rt(
                    list, &stage.shader.hash, (&args.buffer, offset), stride, max, count,
                );
                dispatch_checked = checked.is_some();
                if dispatch_checked {
                    static FIRST: std::sync::Once = std::sync::Once::new();
                    FIRST.call_once(|| tracing::info!(hash = %stage.shader.hash, stride, max,
                        "RDNA4: recorded indirect RT argument guard"));
                }
                checked.map(|(scratch, at)| (Cow::Owned(scratch), at))
            } else if kind == DISPATCH && rdna4::enabled(rdna4::DISPATCH)
                && crate::indirect::guard_dispatch(stride, max, counter.is_some())
            {
                // Leave split work and the existing RT clamp above untouched.
                let checked = crate::indirect::checked_dispatch(list, (&args.buffer, offset));
                if let Some((scratch, at)) = checked {
                    dispatch_checked = true;
                    static FIRST: std::sync::Once = std::sync::Once::new();
                    FIRST.call_once(|| tracing::info!("RDNA4: checking single indirect dispatch dimensions"));
                    Some((Cow::Owned(scratch), at))
                } else {
                    static FAILED: std::sync::Once = std::sync::Once::new();
                    FAILED.call_once(|| tracing::warn!("dispatch dimensions check unavailable, using original arguments"));
                    Some((Cow::Borrowed(&args.buffer), offset))
                }
            } else if kind == MESH
                && max != 0
                && crate::indirect::mesh_guard_enabled()
                && let Some(watch) = crate::indirect::mesh_guard().select(match p.stages.as_slice() {
                    [mesh, pixel, ..] => Some((mesh.shader.hash.as_str(), pixel.shader.hash.as_str())),
                    _ => None,
                })
            {
                let count_arg = counter.as_ref().map(|(s, at)| (&s.buffer, s.offset(*at)));
                let src = (&args.buffer, offset);
                use crate::indirect::{MeshCheck, MeshGuard, MeshWatch};
                match crate::indirect::bound_mesh(list, src, stride, max, count_arg, watch) {
                    Some((scratch, at, check)) => {
                        mesh_check = Some(check);
                        if let Some(probe) = crate::mesh_report::probe(watch) {
                            probe.recorded();
                        }
                        if watch == MeshWatch::Original {
                            static PAIR: std::sync::Once = std::sync::Once::new();
                            PAIR.call_once(|| {
                                tracing::info!(frame = crate::frame::current(), pair = %p.name, ?check, "indirect mesh guard watching pair")
                            });
                        }
                        static BUDGETED: std::sync::Once = std::sync::Once::new();
                        static LITE: std::sync::Once = std::sync::Once::new();
                        let first = match check {
                            MeshCheck::Dimensions => &LITE,
                            MeshCheck::Budgeted => &BUDGETED,
                        };
                        first.call_once(|| {
                            let mode = crate::indirect::mesh_guard();
                            let setting = if mode == MeshGuard::All { "1" } else { "reported" };
                            tracing::info!(
                                ?mode, ?check, pair = %p.name,
                                "indirect mesh guard recorded (JAXE_GUARD_MESH_INDIRECT={setting})"
                            )
                        });
                        Some((Cow::Owned(scratch), at))
                    }
                    None if crate::indirect::mesh_guard() == MeshGuard::ReportedLite => {
                        static FAILED: std::sync::Once = std::sync::Once::new();
                        FAILED.call_once(|| tracing::warn!(
                            stride, max, offset, pair = %p.name,
                            "mesh validation unavailable, skipping selected draw (reported once)"
                        ));
                        return dropped("reported mesh validation unavailable");
                    }
                    None => {
                        if let Some(probe) = crate::mesh_report::probe(watch) {
                            probe.skipped();
                        }
                        static FAILED: std::sync::Once = std::sync::Once::new();
                        FAILED.call_once(|| tracing::warn!(
                            stride, max, offset,
                            "indirect mesh guard unavailable for this draw, using original arguments (reported once)"
                        ));
                        Some((Cow::Borrowed(&args.buffer), offset))
                    }
                }
            } else {
                Some((Cow::Borrowed(&args.buffer), offset))
            };
            let Some((bounded, at)) = bounded else {
                return dropped("not bounded (no clamp, or arguments not 4-byte aligned)");
            };
            #[cfg(feature = "diagnostics")]
            note_based(exempt, parts.is_some().then_some(p));
            // Diagnostics: whether a record executed as made by its count's
            // bound asks more than the host runs.
            #[cfg(feature = "diagnostics")]
            let checked = !dispatch_checked && exempt.is_some() && {
                let tag = p
                    .stages
                    .first()
                    .and_then(|s| u32::from_str_radix(s.shader.hash.get(..8)?, 16).ok());
                crate::indirect::record_check(list, (&bounded, at), tag.unwrap_or(u32::MAX))
            };
            #[cfg(not(feature = "diagnostics"))]
            let checked = false;
            // (A clamp or a check bound its own compute pipeline and root.)
            if parts.is_some() || mesh_check.is_some() || dispatch_checked || checked {
                self.host_pipeline = 0;
                self.host_depth_bias = None;
                self.host_roots[1] = 0;
            }
            // Where the record is in what the execution reads: in the
            // scratch buffer, or in the host copy itself.
            (bounded, at, mesh_check)
        };
        let bounded: &ID3D12Resource = &reads_from;
        let mut pending = None;
        let ready = match kind {
            DRAW | INDEXED => self.prepare_for(list, kind == INDEXED, None),
            MESH => self.prepare_for(
                list,
                false,
                Some((crate::barriers::MeshCall::indirect(stride, max, counter.is_some()), &mut pending)),
            ),
            DISPATCH if self.bind(list, p, true) => Ok(false),
            DISPATCH => Err(Miss::Bind),
            _ => Err(Miss::Kind),
        };
        let ran = ready.is_ok();
        if kind == DISPATCH && let Some(stage) = p.stages.first() {
            crate::lighting::dispatch(list, &stage.shader, ran);
        }
        if !ran {
            crate::pipeline::attribute(self.pipeline as This, ready.unwrap_err());
            return Err(match kind {
                DISPATCH => "compute bind failed",
                MESH => "mesh prepare failed",
                INDEXED => "indexed draw prepare failed",
                _ => "draw prepare failed",
            });
        }
        if kind == DISPATCH
            && let Some(work) = crate::reflection::Work::indirect(&bounded, at, max, count, stride)
            && !self.reflection_dispatch(list, p, work, prior)
        {
            return dropped("rebind after reflection filter failed");
        }
        let split = if let Some(((param, dword), signature)) = &parts {
            let width = p.stages.first().and_then(|stage| stage.user_data)
                .map_or(0, |(_, width)| width);
            let Some(words) = self.sent.split_words(*param, *dword, width) else {
                return dropped("split dispatch missing its bound group base");
            };
            Some((param, dword, signature, width, words))
        } else {
            None
        };
        let batch_cull = cull_trace::enabled()
            && kind == DISPATCH
            && p.stages
                .first()
                .is_some_and(|s| s.shader.hash == "3b471c122be79b3e");
        let mut trace_id = None;
        if batch_cull && parts.is_none() && max == 1 && stride == 12 && len >= 12 {
            // BatchCullMeshlets b0 register 1, component 2 in the recovered DXIL.
            let packed = p
                .stages
                .first()
                .and_then(|stage| stage.user_data)
                .and_then(|(param, _)| self.sent.had[1].get(param as usize))
                .filter(|h| h.kind == Arg::Constants as u8)
                .map(|h| &h.words[..]);
            let slot = packed
                .and_then(|words| words.get(6))
                .map(|v| (v & 0x7ffffff).min(jaxe_shader::emit::view_title_limit()));
            let heap = self
                .heaps
                .iter()
                .filter(|&&h| h != 0)
                .map(|&h| crate::descriptor::heap(h as This))
                .find(|h| !h.samplers());
            let host = heap.and_then(|h| h.host());
            let capture = cull_trace::record(
                list,
                &bounded,
                at,
                counter.as_ref().map(|(s, a)| (&s.buffer, s.offset(*a))),
                host,
                slot,
                p,
                &self.sent,
                |id| {
                    let encoded = *packed?.get(4)?;
                    // Capture every scratch offset zero and sparse controls.
                    if encoded != 0 && id % 256 != 0 {
                        return None;
                    }
                    let mut input = cull_trace::Inputs::default();
                    if slot == Some(20)
                        && args.offset_in(0x4b00000) == Some(0)
                        && args.left(0x4b00000) >= 0xae00000
                    {
                        input.first_group = packed?.get(8).copied();
                    }
                    let (_, param) = p.stages[0]
                        .root_srvs
                        .iter()
                        .find(|(slot, _)| *slot == jaxe_shader::emit::SLOT_TABLES)?;
                    let sent = self.sent.had[1].get(*param as usize)?;
                    let scratch = &self.local_scratch;
                    if scratch.list_id == list.id()
                        && scratch.raw == self.last_list_view.1
                        && sent.kind == Arg::Table as u8
                        && sent.value == host?.gpu_handle(self.last_list_view.2).ptr
                        && encoded % 32 == 0
                    {
                        input.table = scratch.buffer.as_ref().map(|b| (b, u64::from(encoded) / 8));
                    }
                    if let Some(Root::Table(base)) = self.roots_ref(true).first() {
                        for (i, size) in [288u64, 456].into_iter().enumerate() {
                            let handle = base.checked_add(i as u64 * 32)?;
                            let h = heap?;
                            if h.index(handle).and_then(|k| h.handle(k)) != Some(handle) {
                                continue;
                            }
                            let Some(view) = crate::descriptor::view(handle) else {
                                continue;
                            };
                            if let Some((addr, len)) = crate::descriptor::host::buffer_range(&view)
                                && len == size
                                && args.offset_in(addr).is_some()
                                && args.left(addr) >= len
                            {
                                input.offsets[i] = Some(args.offset(addr));
                            }
                        }
                    }
                    Some(input)
                },
            );
            if let Some((id, sample)) = capture {
                trace_id = Some(id);
                let mut views = Vec::new();
                let mut describe = |handle: u64| {
                    let Some(index) = heap
                        .and_then(|h| h.index(handle))
                        .filter(|&i| heap.and_then(|h| h.handle(i)) == Some(handle))
                    else {
                        views.push(format!("{handle:#x} outside bound view heap"));
                        return;
                    };
                    let v = crate::descriptor::view(handle);
                    let range = v.as_ref().and_then(crate::descriptor::host::buffer_range);
                    let step = v.as_ref().and_then(crate::descriptor::host::view_stride);
                    let kind = format!("{v:?}").chars().take(85).collect::<String>();
                    views.push(format!(
                        "{handle:#x} index={index:?} stride={step:?} range={range:x?} {kind}"
                    ));
                };
                // Resolve only the shader's declared table reads. Keep their
                // register classes beside the snapshot, including sparse offsets.
                let mut bindings = Vec::new();
                for u in &p.stages[0].translated().used {
                    if u.root != RootType::Table {
                        continue;
                    }
                    if let Some(Root::Table(base)) = self.roots_ref(true).get(usize::from(u.slot))
                        && let Some(handle) = base.checked_add(u64::from(u.table_offset_dwords) * 4)
                    {
                        bindings.push(format!(
                            "{:?} s{}+{}dw",
                            u.kind, u.slot, u.table_offset_dwords
                        ));
                        describe(handle);
                    }
                }
                if let Some(handle) = heap.and_then(|h| h.handle(slot?)) {
                    bindings.push("b0[1].z heap pick".to_owned());
                    describe(handle);
                }
                tracing::info!(
                    id, ?sample, frame = crate::frame::current(), list = list.id(),
                    ?slot, ?packed, ?bindings, ?views, has_count = counter.is_some(),
                    args = arguments, offset = at, left = args.left(arguments),
                    source_id = args.id(),
                    source_owned = args.owned(), copy_writes_pending = args.writes_pending(),
                    roots = ?self.roots_ref(true), "cull record"
                );
            }
        }
        #[cfg(feature = "diagnostics")]
        self.draw_bytes(
            list,
            Some(crate::capture::ByteView {
                label: "indirect arguments".to_owned(),
                address: arguments,
                len,
                note: format!(
                    "kind {kind}, {max} record(s) of {stride} bytes, as the execution reads them"
                ),
                host: if parts.is_some() {
                    Err("clamped into the scratch buffer in parts: not read".to_owned())
                } else {
                    Ok((
                        bounded.clone(),
                        at,
                        format!("copy {} {}", args.id(), args.placement()),
                        len,
                    ))
                },
            }),
        );
        #[cfg(feature = "diagnostics")]
        let cells = if kind == DISPATCH {
            None
        } else {
            self.cells_before(list)
        };
        #[cfg(feature = "diagnostics")]
        let recorded = self.record_before(list, kind == DISPATCH, || {
            format!(
                "indirect kind {kind} max {max} stride {stride} at {arguments:#x}{}",
                if parts.is_some() { " in parts" } else { "" }
            )
        });
        // A DRED marker for each physical command, including split scratch reads.
        let mesh_ordered = matches!(ready, Ok(true));
        let note_indirect = |part: Option<u32>, actual_offset: u64| {
            let label = || {
                use std::fmt::Write;
                // SAFETY: the live buffer used by ExecuteIndirect below.
                let base = unsafe { bounded.GetGPUVirtualAddress() };
                let mut text = format!(
                    "indirect {} frame={} list={} kind={kind} max={max} stride={stride} args={arguments:#x} src_gpu={:#x} source={} left={} owned={} pending={} offset={actual_offset:#x} part={part:?} exec_gpu={:#x}",
                    p.name,
                    crate::frame::current(),
                    list.id(),
                    args.gpu(arguments),
                    args.id(),
                    args.left(arguments),
                    args.owned(),
                    args.writes_pending(),
                    base + actual_offset
                );
                if mesh_ordered {
                    text.push_str(" mesh_barrier=1");
                }
                if let Some(check) = mesh_check {
                    let _ = write!(text, " mesh_guard=1 src_offset={offset:#x} mesh_check={check:?}");
                }
                if let Some((s, addr)) = &counter {
                    let _ = write!(
                        text,
                        " count={addr:#x} count_gpu={:#x} count_id={} count_owned={}",
                        s.gpu(*addr),
                        s.id(),
                        s.owned()
                    );
                }
                if let Some(id) = trace_id {
                    let _ = write!(text, " trace={id}");
                }
                if batch_cull {
                    let mut bytes = [0u8; 12];
                    let cpu = (!args.owned()
                        && parts.is_none()
                        && args.left(arguments) >= 12
                        && crate::host::read_into(arguments as *const u8, &mut bytes))
                    .then(|| decode_group_counts(bytes));
                    let _ = write!(
                        text,
                        " record_cpu={cpu:?} roots={:x?}",
                        self.roots_ref(true)
                    );
                    static FIRST: std::sync::Once = std::sync::Once::new();
                    FIRST.call_once(|| tracing::info!(label = %text, "BatchCullMeshlets: first indirect dispatch"));
                }
                text
            };
            #[cfg(feature = "diagnostics")]
            list.note_op(|| self.op_text(label(), kind == DISPATCH));
            #[cfg(not(feature = "diagnostics"))]
            list.note_program(label);
        };
        let probe = if kind == DISPATCH {
            // These temporal passes share a packed tile list and sun mask.
            // Order compute UAV accesses separately from the indirect
            // argument guard to prevent one-frame shadow flashes.
            static SUN_ORDER: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
                std::env::var("JAXE_SUN_UAV_ORDER").as_deref() != Ok("0")
            });
            if *SUN_ORDER && p.stages.first().is_some_and(|s| {
                temporal_sun_order(&s.shader.hash, max, counter.is_some())
            }) {
                crate::barriers::compute_uav_wait(list);
            }
            let irradiance = if (crate::lighting_probe::trace::enabled()
                || crate::lighting_probe::guard::enabled()) && len >= 12
                && p.stages.first().is_some_and(|s| s.shader.hash == "f607780aa8e502d0")
            {
                // Track the title record, even when execution uses a bounded copy.
                crate::lighting_probe::trace::watch(arguments, args.id(), args.gpu(arguments), 12);
                let selector = match self.roots_ref(true).get(2) {
                    Some(Root::Constants(c)) => c.first().copied(),
                    _ => None,
                };
                let single = max == 1 && counter.is_none() && parts.is_none();
                crate::lighting_probe::guard::observe(
                    list, selector.filter(|_| single), args.id(), offset, &bounded, at,
                );
                Some((args.id(), offset, selector))
            } else { None };
            crate::lighting_probe::before(list, p, crate::lighting_probe::trace::Work::Indirect {
                source: &bounded, at, max, counted: counter.is_some(), split: parts.is_some(), irradiance,
            }, || self.record_views(p, true))
        } else { None };
        if kind != DISPATCH
            && p.stages.iter().any(|s| window_mask(&s.shader.stage, &s.shader.hash))
            && jaxe_shader::emit::host_is_amd_vendor()
        {
            static ENABLED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
                std::env::var("JAXE_WINDOW_BARRIER").as_deref() != Ok("0")
            });
            if *ENABLED {
                crate::barriers::window_wait(list);
            }
        }
        list.note_gpu_work();
        // SAFETY: an open list with everything set; the scratch buffer and
        // host copies are kept alive by the list, and the signature is cached.
        unsafe {
            if let Some((param, dword, signature, width, mut words)) = split {
                let count = p.stages.first().map_or(crate::indirect::SPLIT, |stage| {
                    crate::indirect::parts(&stage.shader.hash)
                });
                // Bind already supplied zero for the first part. For subsequent
                // parts send the complete parameter instead of patching a single
                // word in driver state. ExecuteIndirect changes no root arguments.
                for part in 0..count {
                    if part != 0 {
                        words[*dword as usize] = part * crate::indirect::PART;
                        list.list.SetComputeRoot32BitConstants(*param, width, words.as_ptr().cast(), 0);
                    }
                    let at = at + u64::from(part) * crate::indirect::PART_BYTES;
                    note_indirect(Some(part), at);
                    list.list
                        .ExecuteIndirect(*signature, 1, bounded, at, None, 0);
                }
                if count > 1 {
                    words[*dword as usize] = 0;
                    list.list.SetComputeRoot32BitConstants(*param, width, words.as_ptr().cast(), 0);
                }
            } else {
                note_indirect(None, at);
                let _scope = pending.map(|mesh| mesh.begin(list));
                list.list.ExecuteIndirect(
                    signature,
                    max,
                    bounded,
                    at,
                    counter.as_ref().map(|(s, _)| &s.buffer),
                    counter.as_ref().map_or(0, |(s, at)| s.offset(*at)),
                )
            }
        };
        if kind == DISPATCH {
            if let Some(prior) = fog && max == 1 && count.is_none() && stride == 12 {
                self.smooth_fog(list, p, prior);
            }
            self.phone_light(list, p);
            note_rt_source(p, "indirect");
            crate::lighting::after_dispatch(list, p);
        }
        crate::lighting_probe::after(list, probe);
        if crate::lighting_probe::guard::enabled()
            && p.stages.first().is_some_and(|s| s.shader.hash == crate::lighting_probe::guard::TEMPORAL)
            && crate::lighting_probe::stats::ready()
        {
            crate::lighting_probe::guard::clear(list);
        }
        if let Some(id) = trace_id {
            cull_trace::after(list, id);
        }
        #[cfg(feature = "diagnostics")]
        crate::passrec::after(list, recorded);
        #[cfg(feature = "diagnostics")]
        self.cells_after(list, cells);
        #[cfg(feature = "diagnostics")]
        self.note_views(
            list,
            kind == DISPATCH,
            Some(if parts.is_some() {
                None
            } else {
                Some((arguments, len))
            }),
        );
        if kind == DISPATCH {
            DISPATCHED.add(1);
        } else {
            DRAWN.add(1);
        }
        drop(reads_from);
        self.memo.lent = Some(args);
        Ok(())
    }
}

/// Report the final shader choice on recording, so prewarming and skipped
/// dispatches cannot count as evidence that the program was used.
fn note_rt_source(p: &HostPipeline, dispatch: &'static str) {
    if !tracing::enabled!(tracing::Level::INFO) {
        return;
    }
    let Some(stage) = p.stages.first() else {
        return;
    };
    let hash = stage.shader.hash.as_str();
    let Some(index) = crate::shader_replace::rt_program(hash) else {
        return;
    };
    static FIRST: [std::sync::Once; 7] = [const { std::sync::Once::new() }; 7];
    FIRST[index].call_once(|| {
        let source = if stage.translated().replaced {
            "replacement"
        } else {
            "translator"
        };
        tracing::info!(
            hash,
            source,
            dispatch,
            frame = crate::frame::current(),
            "RT shader: first dispatch recorded"
        );
    });
}

/// The thread groups that hold `threads` threads in each dimension of a
/// compute pipeline's program: each count divided by the console program's
/// group size, rounded up. The host starts every lane of the last group.
fn groups_of(p: &HostPipeline, threads: [u32; 3]) -> [u32; 3] {
    let Some(stage) = p.stages.first() else {
        return threads;
    };
    let Some(group) = stage.translated().threads.filter(|g| !g.contains(&0)) else {
        once!(
            pipeline = %p.name,
            "dispatch: counted in threads, of a program without a thread-group size; the counts are dispatched as \
             groups"
        );
        return threads;
    };
    std::array::from_fn(|d| threads[d].div_ceil(group[d]))
}

/// Diagnostics: indirect dispatches of programs with a group base executed
/// as made, by [`crate::indirect::Bound`], and those split, by program.
#[cfg(feature = "diagnostics")]
static BASED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
#[cfg(feature = "diagnostics")]
static SPLIT_BY: std::sync::Mutex<Option<std::collections::HashMap<String, u64>>> =
    std::sync::Mutex::new(None);

/// Diagnostics: an indirect dispatch of a program with a group base,
/// executed as made by its count's bound (`exempt`), or split (`split`,
/// its pipeline).
#[cfg(feature = "diagnostics")]
fn note_based(
    exempt: Option<crate::indirect::Bound>,
    split: Option<&crate::pipeline::host::HostPipeline>,
) {
    if let Some(b) = exempt {
        BASED[b as usize].fetch_add(1, Ordering::Relaxed);
    }
    if let Some(p) = split {
        let hash = p.stages.first().map_or("?", |s| s.shader.hash.as_str());
        let mut by = SPLIT_BY.lock().unwrap_or_else(|e| e.into_inner());
        let by = by.get_or_insert_with(Default::default);
        match by.get_mut(hash) {
            Some(n) => *n += 1,
            None => {
                by.insert(hash.to_owned(), 1);
            }
        }
    }
}

/// The split lines (diagnostics): indirect dispatches of programs with a
/// group base, executed as made or in parts, and the check of those
/// executed as made, per frame.
#[cfg(feature = "diagnostics")]
fn split_report(frames: f64) {
    let [cpu, writer, screen, unread] =
        [0, 1, 2, 3].map(|i| BASED[i].swap(0, Ordering::Relaxed) as f64 / frames);
    let mut by: Vec<(String, u64)> = SPLIT_BY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default()
        .into_iter()
        .collect();
    by.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let split = by.iter().map(|(_, n)| *n).sum::<u64>() as f64 / frames;
    let most: Vec<String> = by
        .iter()
        .take(16)
        .map(|(h, n)| format!("{h} {:.1}", *n as f64 / frames))
        .collect();
    tracing::debug!(
        "  indirect dispatches of programs that take their first group's number, per frame: {:.1} executed as the \
         title made them ({cpu:.1} bounded by the CPU's caps, {writer:.1} by their writer's groups, {screen:.1} by \
         the screen's tiles, {unread:.1} with no bound read and nothing read that passes the limit); {split:.1} \
         executed in two parts through our clamp pass ({} programs), by program, most first: {}",
        cpu + writer + screen + unread,
        by.len(),
        most.join(", "),
    );
    let asked = &crate::indirect::EXEMPT_ASKED;
    let [over, largest, tag] = [0, 1, 2].map(|i| asked[i].swap(0, Ordering::Relaxed));
    tracing::debug!(
        "  indirect records executed as made that asked more than 65,535 groups in a dimension (must be 0; a \
         program that does belongs in indirect.rs OVER): {:.1} per frame; the most groups in x one asked: \
         {largest}; a program one of them was of: {}",
        over as f64 / frames,
        if over == 0 {
            "none".to_owned()
        } else {
            format!("{tag:08x}")
        },
    );
}

fn packed_strand_groups(packed: bool, x: u32) -> Option<u32> {
    (packed && (1..=65_535 * 32).contains(&x)).then(|| x.div_ceil(32))
}

#[test]
fn strand_dispatch_preserves_partial_groups_and_oversized_splits() {
    for (count, expected) in [
        (0, None),
        (1, Some(1)),
        (31, Some(1)),
        (32, Some(1)),
        (33, Some(2)),
        (65_535 * 32, Some(65_535)),
        (65_535 * 32 + 1, None),
        (u32::MAX, None),
    ] {
        assert_eq!(packed_strand_groups(true, count), expected);
        assert_eq!(packed_strand_groups(false, count), None);
    }
}

/// Where a compute pipeline's program takes the number of its first thread
/// group (`jaxe_shader::emit::USER_GROUP_BASE`): the root parameter of
/// its user data and the dword in it.
fn group_base(p: &crate::pipeline::host::HostPipeline) -> Option<(u32, u32)> {
    let stage = p.stages.first().filter(|_| p.compute)?;
    let (param, _) = stage.user_data?;
    let base = RootType::Other(jaxe_shader::emit::USER_GROUP_BASE);
    let word = stage
        .translated()
        .host
        .user_data
        .iter()
        .find(|u| u.root == base)?;
    Some((param, word.index))
}

// Upload padding may be valid for a shader view, but it does not hold a
// command record. Check both the logical span and the actual host width.
fn indirect_span(offset: u64, bytes: u64, logical_left: u64, width: u64) -> bool {
    offset % 4 == 0
        && bytes != 0
        && bytes <= logical_left
        && offset.checked_add(bytes).is_some_and(|end| end <= width)
}

#[test]
fn split_group_base_preserves_bound_neighbors_and_rejects_stale_words() {
    let mut sent = Sent::default();
    let mut had = Had::default();
    had.kind = Arg::Constants as u8;
    had.words.write_at(0, &[19, 0, 27, 44]);
    sent.had[1].push(had);
    let mut block = sent.split_words(0, 1, 4).unwrap();
    block[1] = crate::indirect::PART;
    assert_eq!(&block[..4], &[19, 65535, 27, 44]);
    assert_eq!(&sent.split_words(0, 1, 4).unwrap()[..4], &[19, 0, 27, 44]);
    assert!(sent.split_words(0, 4, 4).is_none());
    assert!(sent.split_words(0, 1, 3).is_none());
    assert!(sent.split_words(0, 0, 4).is_none());
    sent.forget(true, 0);
    assert!(sent.split_words(0, 1, 4).is_none());
}

#[test]
fn indirect_records_and_counts_cannot_use_padding_or_cross_host_end() {
    assert!(indirect_span(4, 12, 12, 16));
    assert!(indirect_span(12, 4, 4, 16));
    assert!(!indirect_span(4, 12, 8, 256));
    assert!(!indirect_span(4, 12, 32, 12));
    assert!(!indirect_span(12, 4, 3, 256));
    assert!(!indirect_span(2, 4, 8, 16));
    assert!(!indirect_span(u64::MAX - 3, 4, 4, u64::MAX));
}

fn valid_indirect_layout(kind: u32, stride: u32, queue: usize) -> bool {
    let minimum = match kind {
        0 => 16,
        1 => 20,
        2 | crate::indirect::MESH => 12,
        _ => return false,
    };
    stride >= minimum && stride % 4 == 0
        && (queue == crate::allocators::DIRECT || (kind == 2 && queue == crate::allocators::COMPUTE))
}

#[test]
fn indirect_layout_requires_a_complete_aligned_record_and_a_capable_list() {
    use crate::allocators::{COMPUTE, COPY, DIRECT};
    assert!(valid_indirect_layout(0, 16, DIRECT));
    assert!(valid_indirect_layout(1, 24, DIRECT));
    assert!(valid_indirect_layout(2, 12, COMPUTE));
    assert!(valid_indirect_layout(crate::indirect::MESH, 12, DIRECT));
    assert!(!valid_indirect_layout(1, 16, DIRECT));
    assert!(!valid_indirect_layout(2, 13, DIRECT));
    assert!(!valid_indirect_layout(2, 12, COPY));
    assert!(!valid_indirect_layout(0, 16, COMPUTE));
}

/// The host command signature for one argument of `kind` with records
/// `stride` bytes apart (no root arguments, so no root signature), made
/// once and never let go: every recording thread executes with the same one
/// at every indirect draw, and a count of holders they all write cost 2% of
/// their time.
fn host_signature(kind: u32, stride: u32) -> Option<&'static ID3D12CommandSignature> {
    type Made = Vec<((u32, u32), &'static ID3D12CommandSignature)>;
    // Each thread keeps the ones it asked for: the lock is taken at a
    // thread's first ask of a kind only.
    thread_local! {
        static MINE: std::cell::RefCell<Made> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mine = MINE.with_borrow(|m| {
        m.iter()
            .find(|(k, _)| *k == (kind, stride))
            .map(|&(_, s)| s)
    });
    if mine.is_some() {
        return mine;
    }
    let signature = host_signature_made(kind, stride)?;
    MINE.with_borrow_mut(|m| m.push(((kind, stride), signature)));
    Some(signature)
}

/// [`host_signature`], from the signatures every thread shares.
fn host_signature_made(kind: u32, stride: u32) -> Option<&'static ID3D12CommandSignature> {
    static MADE: std::sync::Mutex<Vec<((u32, u32), &'static ID3D12CommandSignature)>> =
        std::sync::Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(_, s)) = made.iter().find(|(k, _)| *k == (kind, stride)) {
        return Some(s);
    }
    let argument = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE(kind as i32),
        ..Default::default()
    };
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: stride,
        NumArgumentDescs: 1,
        pArgumentDescs: &argument,
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    // SAFETY: a description of one argument; no root arguments.
    let result = unsafe {
        crate::host::host()?.device.CreateCommandSignature(
            &desc,
            None::<&ID3D12RootSignature>,
            &mut signature,
        )
    };
    if let Err(e) = result {
        once!(error = %e, kind, stride, "host command signature: refused");
        return None;
    }
    let signature: &'static ID3D12CommandSignature = Box::leak(Box::new(signature?));
    #[cfg(feature = "diagnostics")]
    crate::passes::signature(signature, kind);
    made.push(((kind, stride), signature));
    Some(signature)
}

/// Resolve the stage's unsigned view requests, retaining the original
/// descriptor alongside the private twin for resource tracking.
fn half_twins_into(
    heap: &crate::descriptor::Heap,
    live: &crate::descriptor::stage::Live,
    table: u64,
    halves: &[u32],
    fog_dword: Option<u32>,
    twins: &mut Vec<(u32, View, View)>,
) {
    twins.clear();
    for &dword in halves {
        let k = dword / 8;
        let handle = table + u64::from(k) * 32;
        // (An entry past the heap's end has no record: the list names the null slot.)
        let view = if heap.index(handle).is_none() {
            None
        } else if let Some(r) = crate::descriptor::staged_record(handle)
            && let Some(taken) = crate::descriptor::stage::find(&r, live)
        {
            Some(taken.view().clone())
        } else {
            crate::descriptor::view(handle)
        };
        let twin = if fog_dword == Some(dword) {
            view.as_ref().and_then(crate::halves::fog_twin)
        } else {
            crate::halves::looked(view.as_ref())
        };
        if let Some(twin) = twin
            && let Some(view) = view
            && !twins.iter().any(|w: &(u32, View, View)| w.0 == k)
        {
            twins.push((k, view, twin));
        }
    }
}

#[test]
fn fog_list_twins_leave_the_original_slot_and_adjacent_halves_intact() {
    use crate::descriptor::{self, stage::Live};
    let mut heap = descriptor::test_view_heap();
    let mut slots = [[0u64; 4]; 32];
    heap.start = slots.as_mut_ptr() as u64;
    let null = std::ptr::null();
    let mut srv = [41, 1, 0, 0, 3, 0, 7200, 0, 0, 0];
    let uav = [43, 1, 3, 0, 7200, 0, 0, 0, 0, 0];
    let half = [54, 1, 0, 0, 0, 0, 64, 0, 0, 0];
    descriptor::create_srv(null, null, &srv, heap.start + 32);
    descriptor::create_srv(null, null, &half, heap.start + 64);
    descriptor::create_uav(null, null, null, &uav, heap.start + 96);
    let mut twins = Vec::new();
    let mut live = Live::default();
    live.begin();
    for (dword, expected) in [(Some(8), 1), (Some(24), 3), (None, 0)] {
        half_twins_into(&heap, &live, heap.start, &[8, 16, 24], dword, &mut twins);
        assert_eq!(twins.len(), 1 + usize::from(dword.is_some()));
        for (index, original, twin) in &twins {
            let handle = heap.start + 32 * u64::from(*index);
            assert_eq!(descriptor::view(handle).as_ref(), Some(original));
            let mut want = original.clone();
            match &mut want {
                View::Shader(_, Some(desc)) if *index == 2 => desc[0] = 57,
                View::Shader(_, Some(desc)) | View::Unordered(_, _, Some(desc)) => {
                    assert_eq!(*index, expected);
                    desc[0] = 42;
                }
                _ => panic!("unexpected view"),
            }
            assert_eq!(*twin, want);
        }
    }
    srv[0] = 42;
    descriptor::create_srv(null, null, &srv, heap.start + 32);
    half_twins_into(&heap, &live, heap.start, &[8], Some(8), &mut twins);
    assert!(twins.is_empty());
    live.end();
}

/// The kind a list's entry is made readable as: its class in the table's
/// layout ([`Built::entries`]).
fn entry_kind(entry: u32) -> ResourceType {
    match entry >> crate::tablefill::CLASS_SHIFT & 3 {
        crate::tablefill::SRV => ResourceType::Srv,
        crate::tablefill::UAV => ResourceType::Uav,
        _ => ResourceType::Cbv,
    }
}

/// The word of the table entry at `handle` if its record carries bytes of
/// the fed heap (`crate::descriptor::stage::carried_bytes`): their place in
/// the heap view (`jaxe_shader::emit::BYTES_IN_HEAP`), and the list's
/// read of them noted, as for a table's constants ([`table_constants`]):
/// they are complete before the list is closed, and its submission goes
/// behind their copies. No view is made and nothing is held; the word
/// stands while the list does. None for any other record, and for bytes the
/// heap view does not show on 16 bytes (or with no heap view): that entry
/// is a view like any other.
fn bytes_word_with(
    list: &HostList,
    host: &crate::descriptor::host::HostHeap,
    memo: Option<&mut Memo>,
    r: &crate::descriptor::Record,
) -> Option<u32> {
    let (at, len) = crate::descriptor::stage::carried_bytes(r)?;
    let units = host.heap_view(at, len)?;
    let copy = crate::heapfeed::copy_holding(at, u64::from(len))?;
    if let Some(memo) = memo {
        memo.refresh(
            list,
            copy,
            at,
            u64::from(len),
            Ask::sized(Who::TableSrv, u64::from(len)),
        );
    } else {
        copy.refresh(
            list,
            at,
            u64::from(len),
            Ask::sized(Who::TableSrv, u64::from(len)),
        );
    }
    Some(jaxe_shader::emit::BYTES_IN_HEAP | units)
}

#[cfg(feature = "diagnostics")]
fn bytes_word(
    list: &HostList,
    host: &crate::descriptor::host::HostHeap,
    handle: u64,
) -> Option<u32> {
    let r = crate::descriptor::staged_record(handle)?;
    bytes_word_with(list, host, None, &r)
}

/// A list's entry (its index and class) with what a walk found: what its
/// word is ([`Own`]), whether its work is owed again ([`OWED`]) and how long
/// the work done stands ([`Lasts`]).
fn walked(entry: u32, found: &Entry) -> u32 {
    entry & !(3 << OWN_SHIFT | OWED | 3 << LASTS_SHIFT)
        | (found.own as u32) << OWN_SHIFT
        | if found.owed { OWED } else { 0 }
        | (found.lasts as u32) << LASTS_SHIFT
}

#[allow(dead_code)]
impl Built {
    /// Sets `owed` and `owing` by the entries that are [`OWED`].
    fn owe(&mut self) {
        self.owing.clear();
        self.owing.resize(self.words.len().div_ceil(64), 0);
        self.owed = 0;
        for &e in &self.entries {
            if e & OWED != 0 {
                let k = (e & crate::tablefill::INDEX) as usize;
                self.owing[k / 64] |= 1 << (k % 64);
                self.owed += 1;
            }
        }
    }
}

/// How long the work of `readable`'s answer stands; with none, it is owed
/// at every read.
fn lasts_of(steady: Option<Steady>) -> Lasts {
    steady.map_or(Lasts::Counts, Steady::lasts)
}

/// What a depth view does with its texture: `DEPTH_READ` if the view
/// writes no plane the format has (the title's read-only flags, with
/// which the host view is made), else `DEPTH_WRITE`
/// (`State::targets_used` notes each).
fn depth_state(texture: &ID3D12Resource, desc: Option<&D3D12_DEPTH_STENCIL_VIEW_DESC>) -> u32 {
    // D16_UNORM and D32_FLOAT: depth formats without a stencil plane.
    const ONE_PLANE: [i32; 2] = [55, 40];
    let Some(desc) = desc else {
        return DEPTH_WRITE;
    };
    let format = if desc.Format.0 == 0 {
        // SAFETY: a live texture; a view without a format has its own.
        unsafe { texture.GetDesc() }.Format.0
    } else {
        desc.Format.0
    };
    let mut needed = D3D12_DSV_FLAG_READ_ONLY_DEPTH.0;
    if !ONE_PLANE.contains(&format) {
        needed |= D3D12_DSV_FLAG_READ_ONLY_STENCIL.0;
    }
    if desc.Flags.0 & needed == needed {
        DEPTH_READ
    } else {
        DEPTH_WRITE
    }
}

/// `staged`: the staged view the list took for `view`. What its making
/// resolved is used in place of resolving the view again: a buffer view's
/// copy (`crate::descriptor::stage`'s `Answer`), and what a use of a texture
/// view finds it to be (`crate::descriptor::host::TextureUse`: the view a
/// placed one stands for, the host copy, a cast, an alias). What is left
/// here is the list's and the command's: the note of the use, an alias's
/// copy, the cast's read or write, the twin's hold. Returns what a later use
/// of the view in the same list needs ([`Steady`]); none: all of this again.
///
/// A buffer view's copy whose card buffer is the layer's
/// (`Shadow::only_held`: the fed heap, pieces, memory the GPU owns, a
/// buffer object's copy) needs of the list only that it hold the copy
/// (`Shadow::owned_use`), so the answer stands while the list does; of a
/// buffer object's copy, until a write lock on an object opens (the use
/// under an open lock is noted, `crate::bufobj::opened`). Any other copy
/// gets its refresh step, which stands until the list's refreshes are
/// emptied. Shaders' writes through a copy whose writes do not stay are
/// declared at every use.
fn readable(
    list: &HostList,
    kind: ResourceType,
    view: &View,
    staged: Option<&crate::descriptor::stage::Taken>,
) -> Option<Steady> {
    #[cfg(feature = "diagnostics")]
    use crate::descriptor::host::drawstat;
    #[cfg(feature = "diagnostics")]
    let _timed = drawstat::span(drawstat::READABLE, drawstat::READABLE_T);
    #[cfg(feature = "diagnostics")]
    crate::texevents::picked(view);
    #[cfg(feature = "diagnostics")]
    if let View::Shader(resource, _) = view
        && crate::descriptor::host::is_texture_view(view)
    {
        crate::texevents::drawn_object(*resource as crate::object::This);
    }
    // Diagnostics: what the ask found.
    #[cfg(feature = "diagnostics")]
    let mut found = drawstat::OTHER;
    const UNORDERED_ACCESS: u32 = 0x8;
    // A view of nothing: nothing to make readable, now or later.
    if crate::descriptor::stage::of_nothing(view) {
        #[cfg(feature = "diagnostics")]
        drawstat::add(found, 1);
        return Some(Steady::Any);
    }
    let mut steady = None;
    // A texture view's resolution, kept by its staged view.
    let kept = staged.and_then(crate::descriptor::stage::Taken::texture);
    #[cfg(feature = "diagnostics")]
    if let Some(kept) = kept {
        use crate::descriptor::host::texture_check;
        drawstat::add(drawstat::TEXTURE_KEPT, 1);
        texture_check::compare(view, kept);
    }
    let fresh_placed;
    let placed = match kept {
        Some(kept) => kept.placed.as_ref(),
        None => {
            fresh_placed = crate::descriptor::host::placed_texture(view);
            fresh_placed.as_ref()
        }
    };
    let view = placed.unwrap_or(view);
    // Buffer views read title memory: their range is copied at submission;
    // what shaders write through unordered access goes back to it after.
    let fresh;
    let copy = match staged.and_then(crate::descriptor::stage::Taken::answer) {
        Some((resolved, _stamp, _range)) => {
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::RESOLVED_STAGED, 1);
                let (shadow, address, len) = resolved;
                let now = crate::descriptor::host::buffer_copy(view);
                resolved_check::compare(
                    Asker::TableView.words(),
                    "the staged view",
                    address,
                    len,
                    _stamp,
                    Some(_range),
                    Some((shadow, address, len)),
                    now.as_ref().map(|(s, a, l)| (&**s, *a, *l)),
                );
            }
            resolved.0.used_again();
            Some(resolved)
        }
        // A view of a texture has no buffer copy.
        None if kept.is_some() => None,
        None => {
            #[cfg(feature = "diagnostics")]
            if crate::descriptor::host::buffer_range(view).is_some_and(|r| r.1 > 0) {
                drawstat::add(drawstat::FINDS + Asker::TableView as usize, 1);
            }
            fresh = crate::descriptor::host::buffer_copy(view);
            fresh
                .as_ref()
                .map(|(copy, address, len)| (&**copy, *address, *len))
        }
    };
    if let Some((shadow, address, len)) = copy {
        let who = match kind {
            ResourceType::Srv => Who::TableSrv,
            ResourceType::Uav => Who::TableUav,
            ResourceType::Cbv => Who::TableCbv,
            _ => Who::TableOther,
        };
        // Shaders' writes through it stay in the buffer, with nothing to
        // declare: the fed heap. Through any other copy they are declared at
        // every use.
        let declared = kind == ResourceType::Uav && !shadow.writes_stay();
        if shadow.only_held() {
            let _first = shadow.owned_use(list, address, len, Ask::sized(who, len));
            steady = match (shadow.uploaded(), declared) {
                (_, true) => None,
                (true, false) => Some(Steady::Object),
                (false, false) => Some(Steady::Held {
                    writes: shadow.writes_stay(),
                }),
            };
            #[cfg(feature = "diagnostics")]
            {
                found = drawstat::BUFFER_OWNED;
                drawstat::add(
                    if _first {
                        drawstat::OWNED_FIRST
                    } else {
                        drawstat::OWNED_AGAIN
                    },
                    1,
                );
                drawstat::add(
                    drawstat::OWNED_OBJECT,
                    u64::from(matches!(steady, Some(Steady::Object))),
                );
            }
        } else {
            shadow.refresh(list, address, len, Ask::sized(who, len));
            if !declared {
                steady = Some(Steady::Read);
            }
            #[cfg(feature = "diagnostics")]
            {
                found = drawstat::BUFFER_REFRESH;
                drawstat::add(drawstat::REFRESHES, 1);
            }
        }
        #[cfg(feature = "diagnostics")]
        drawstat::add(drawstat::UNORDERED_DECLARED, u64::from(declared));
        if kind == ResourceType::Uav {
            // A shader that cannot store to buffers leaves the range as
            // the title has it: nothing to find afterwards.
            if STORES.get() {
                shadow.gpu_writes(list, address, len);
            } else {
                #[cfg(feature = "diagnostics")]
                {
                    crate::copystat::add(crate::copystat::C::GpuWritesLeftOut, 1);
                    crate::copystat::add(crate::copystat::C::GpuWritesLeftOutBytes, len);
                }
            }
        }
    }
    #[cfg(feature = "diagnostics")]
    if found == drawstat::OTHER && view.is_buffer() {
        found = drawstat::BUFFER_NONE;
    }
    // A texture view's host side, asked by the uses below that read it
    // (`crate::descriptor::host::TextureSide`) unless it was kept.
    let mut asked = None;
    match (view, kind) {
        (View::Shader(resource, _), ResourceType::Srv) => {
            #[cfg(feature = "diagnostics")]
            if found == drawstat::OTHER {
                found = drawstat::TEXTURE;
            }
            let this = *resource as This;
            // Its host side: whether it is a view the title placed in
            // another format that is a view of the texture the host writes
            // there (`crate::formatviews`), its host copy, and an alias.
            let side = match kept {
                Some(kept) => &kept.side,
                None => &*asked.insert(crate::descriptor::host::TextureSide::of(
                    view,
                    placed.is_some(),
                )),
            };
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::TEXTURE_RESOLVED, u64::from(side.copy.is_some()));
            // A view the title placed, in another format, in the memory of
            // a texture the host writes: that texture's texels, copied on
            // the host (title memory does not have them).
            let alias = side.alias.map(|source| source as This);
            let aliased = alias.is_some_and(|source| crate::texture::alias(list, this, source));
            // Diagnostics: a use of a texture the title fills.
            #[cfg(feature = "diagnostics")]
            if !aliased
                && let Some(copy) = &side.copy
                && copy.title_written()
            {
                crate::texture::used(this);
            }
            #[cfg(not(feature = "diagnostics"))]
            let _ = aliased;
            if let Some(copy) = &side.copy {
                // Read through a view in another format by a command that
                // also writes it (`CS_ScreenProbes_PrefilterRadianceMips`):
                // the command's use of it is the write, as the console
                // reads the memory as it is.
                let written_here = side.cast && CAST_USE.with_borrow_mut(|c| c.read(*resource));
                if !written_here {
                    const SHADER_READ: u32 = 0x40 | 0x80;
                    list.uses(this, copy, SHADER_READ);
                }
                // Read again in the list, the note stands until a texture
                // of the list is written: but a view placed by the title,
                // an alias's copy, and a depth texture (a draw between may
                // write it) are asked at every use.
                const DEPTH_STENCIL: u32 = 0x2;
                if placed.is_none() && alias.is_none() && copy.flags() & DEPTH_STENCIL == 0 {
                    steady = Some(Steady::Texture);
                }
            }
            #[cfg(feature = "diagnostics")]
            if let Some(copy) = &side.copy {
                // SAFETY: a live resource.
                let d = unsafe { copy.texture.GetDesc() };
                crate::skinstat::read(*resource as usize, &d);
                if d.Flags.0 & 7 == 0 {
                    tracing::trace!(
                        resource = format_args!("{resource:#x}"),
                        ?d,
                        "texture read: a shader reads a texture the title fills"
                    );
                }
            }
        }
        (View::Unordered(resource, _, _), ResourceType::Uav) => {
            #[cfg(feature = "diagnostics")]
            if found == drawstat::OTHER {
                found = drawstat::TEXTURE_UNORDERED;
            }
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(*resource as This);
            // Its host side: its host copy and a depth texture's twin.
            let side = match kept {
                Some(kept) => &kept.side,
                None => &*asked.insert(crate::descriptor::host::TextureSide::of(
                    view,
                    placed.is_some(),
                )),
            };
            #[cfg(feature = "diagnostics")]
            if let Some(copy) = &side.copy {
                drawstat::add(drawstat::TEXTURE_RESOLVED, 1);
                // SAFETY: a live resource.
                let d = unsafe { copy.texture.GetDesc() };
                crate::skinstat::written(*resource as usize, &d);
            }
            if let Some(copy) = &side.copy {
                list.uses(*resource as This, copy, UNORDERED_ACCESS);
                match &side.twin {
                    // Unordered access to a depth texture is its colour
                    // twin's, which holds what the texture does from the
                    // title's barrier into that layout on
                    // (`HostList::twin_in`).
                    Some(twin) => list.holds_twin(twin),
                    None => CAST_USE.with_borrow_mut(|c| c.wrote(*resource)),
                }
            }
        }
        _ => {}
    }
    #[cfg(feature = "diagnostics")]
    drawstat::add(found, 1);
    steady
}

/// A view in a few words (diagnostics builds).
#[cfg(feature = "diagnostics")]
fn describe(view: Option<&View>) -> String {
    let texture = |r: This| {
        crate::resource::host_made(r).map(|t| {
            // SAFETY: a live resource.
            let d = unsafe { t.GetDesc() };
            format!(
                "{}x{} f{} flags {:#x} of {r:?}",
                d.Width, d.Height, d.Format.0, d.Flags.0
            )
        })
    };
    match view {
        None => "no view".into(),
        // A ray-tracing structure (dimension 11): its location.
        Some(View::Shader(0, Some(d))) if d[1] == 11 => {
            format!(
                "structure at {:#x}",
                u64::from(d[4]) | u64::from(d[5]) << 32
            )
        }
        Some(v @ View::Shader(r, _)) => texture(*r as This)
            .unwrap_or_else(|| format!("buffer {:?}", crate::descriptor::host::buffer_range(v))),
        Some(v @ View::Unordered(r, ..)) => match texture(*r as This) {
            Some(t) => format!("uav texture {t}"),
            None => format!(
                "uav resource {r:#x} buffer {:?}",
                crate::descriptor::host::buffer_range(v)
            ),
        },
        Some(View::Placed(u, r, d)) => format!(
            "placed uav={u} dim {} {}x{} f{} layout {:#x} at {:#x}",
            r[0],
            u64::from(r[4]) | u64::from(r[5]) << 32,
            r[6],
            r[8],
            r[11],
            u64::from(d[10]) | u64::from(d[11]) << 32
        ),
        // The first four values, as a colour rectangle's constants are. Not
        // from a buffer the GPU owns: title memory has old bytes there.
        Some(View::Constant(address, size))
            if *size >= 16
                && crate::texture::committed(*address as *const u8, 16)
                && !crate::regions::touches_taken(*address as usize, 16) =>
        {
            // Read through the kernel, not in place.
            let mut bytes = [0u8; 16];
            crate::host::read_into(*address as *const u8, &mut bytes);
            let v: [f32; 4] = std::array::from_fn(|i| {
                f32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap_or_default())
            });
            format!("Constant({address:#x}, {size}) {v:?}")
        }
        Some(v) => format!("{v:?}").chars().take(60).collect(),
    }
}

#[cfg(all(test, feature = "diagnostics"))]
#[test]
fn a_constant_preview_leaves_out_memory_the_gpu_owns() {
    let values: Box<[f32; 8]> = Box::new(std::array::from_fn(|i| i as f32 + 0.5));
    let at = values.as_ptr() as u64;
    let shown = |first: u64| {
        let text = describe(Some(&View::Constant(at + 4 * first, 16)));
        assert!(text.starts_with("Constant("), "{text}");
        text.contains('[')
    };
    // The GPU owns the last four values.
    assert!(crate::regions::take(at as usize + 16, 16));
    let seen = [0, 1, 3, 4].map(shown);
    assert!(crate::regions::untake(at as usize + 16));
    assert_eq!(seen, [true, false, false, false]);
    assert_eq!([0, 1, 3, 4].map(shown), [true; 4]);
}

/// The console's own primitive topologies.
const TRIANGLE_FAN: u32 = 6;
const RECTANGLES: u32 = 17;
const LINE_LOOP: u32 = 18;
const QUADS: u32 = 19;
const QUAD_STRIP: u32 = 20;

/// What one draw or dispatch does with textures it may also read through
/// a view in another format ([`CAST_USE`]).
struct CastUse {
    written: Vec<usize>,
    /// Diagnostics: those read through such a view, and whether one is
    /// both (counted, `crate::formatviews::both_ways`).
    #[cfg(feature = "diagnostics")]
    read: Vec<usize>,
    #[cfg(feature = "diagnostics")]
    both: bool,
}

impl CastUse {
    fn clear(&mut self) {
        self.written.clear();
        #[cfg(feature = "diagnostics")]
        {
            self.read.clear();
            self.both = false;
        }
    }

    /// The command reads `texture` through a view in another format:
    /// whether it moved it to unordered access already.
    fn read(&mut self, texture: usize) -> bool {
        let written = self.written.contains(&texture);
        #[cfg(feature = "diagnostics")]
        {
            self.read.push(texture);
            self.both |= written;
        }
        written
    }

    /// The command moves `texture` to unordered access.
    fn wrote(&mut self, texture: usize) {
        self.written.push(texture);
        #[cfg(feature = "diagnostics")]
        if !self.read.is_empty() && self.read.contains(&texture) {
            self.both = true;
        }
    }
}

/// Fixed-function state, straight onto the host list.
pub(crate) fn viewports(list: &HostList, viewports: &[D3D12_VIEWPORT]) {
    // SAFETY: an open list.
    unsafe { list.list.RSSetViewports(viewports) };
}

pub(crate) fn scissors(list: &HostList, rects: &[RECT]) {
    // SAFETY: an open list.
    unsafe { list.list.RSSetScissorRects(rects) };
}

pub(crate) fn blend_factor(list: &HostList, factor: Option<&[f32; 4]>) {
    // SAFETY: an open list.
    // A null reset can reach the driver unchanged. Supply D3D12's default
    // explicitly while keeping the caller's optional state for replay.
    unsafe { list.list.OMSetBlendFactor(Some(factor.unwrap_or(&[1.; 4]))) };
}

pub(crate) fn stencil_ref(list: &HostList, reference: u32) {
    #[cfg(feature = "diagnostics")]
    crate::capture::op(std::ptr::from_ref(list) as usize, || {
        format!("STENCIL REF {reference:#x}")
    });
    // SAFETY: an open list.
    unsafe { list.list.OMSetStencilRef(reference) };
}

pub(crate) fn depth_bounds(list: &HostList, min: f32, max: f32) {
    #[cfg(feature = "diagnostics")]
    crate::capture::op(std::ptr::from_ref(list) as usize, || {
        format!("DEPTH BOUNDS {min}..{max}")
    });
    if crate::host::host().is_some_and(|h| h.depth_bounds()) {
        if crate::host::draw_fast() {
            // SAFETY: an open `ID3D12GraphicsCommandList7` (inherits List1) on a device with depth bounds.
            unsafe { list.list7.OMSetDepthBounds(min, max) };
        } else if let Ok(l1) = list.list.cast::<ID3D12GraphicsCommandList1>() {
            // SAFETY: an open list on a device that supports depth bounds.
            unsafe { l1.OMSetDepthBounds(min, max) };
        }
    }
}

fn decode_group_counts(bytes: [u8; 12]) -> [u32; 3] {
    std::array::from_fn(|i| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()))
}

#[test]
#[ignore = "requires a D3D12 list, no title"]
fn indirect_without_a_pipeline_reports_why_it_was_dropped() {
    let list = crate::host::host().unwrap().new_list().unwrap();
    let mut state = Box::<State>::default();
    for (kind, stride) in [(2, 12), (1, 20), (0, 16)] {
        let result = state.execute_indirect(&list, (kind, stride, 1), 0x1000, None);
        assert_eq!(result, Err("no host pipeline"));
    }
}

#[cfg(all(test, not(feature = "diagnostics")))]
#[test]
fn indirect_counts_preserve_all_three_dimensions() {
    assert_eq!(
        decode_group_counts([0, 4, 0, 0, 17, 0, 0, 0, 1, 0, 0, 0]),
        [1024, 17, 1]
    );
    assert_eq!(decode_group_counts([255; 12]), [u32::MAX; 3]);
}

fn temporal_sun_order(hash: &str, max: u32, counted: bool) -> bool {
    // RTShadowTrace32TemporalHQ, half and eighth rate respectively.
    max == 1 && !counted && matches!(hash, "ffd9788ba9fec033" | "7ec122fc9eedf367")
}

#[test]
fn temporal_sun_order_only_selects_single_half_and_eighth_rate_dispatches() {
    for hash in ["ffd9788ba9fec033", "7ec122fc9eedf367"] {
        assert!(temporal_sun_order(hash, 1, false));
        assert!(!temporal_sun_order(hash, 0, false));
        assert!(!temporal_sun_order(hash, 2, false));
        assert!(!temporal_sun_order(hash, 1, true));
    }
    assert!(!temporal_sun_order("693d1d787d4a22eb", 1, false)); // quarter rate
    assert!(!temporal_sun_order("191ecaed66eea3b1", 1, false)); // cascades
    assert!(!temporal_sun_order("7ec122fc9eedf366", 1, false));
}

fn window_mask(stage: &str, hash: &str) -> bool {
    stage == "pixel" && hash == "a09dcf112c9345a7"
}

#[test]
fn window_mask_is_limited_to_the_distant_window_pixel_program() {
    assert!(window_mask("pixel", "a09dcf112c9345a7"));
    assert!(!window_mask("compute", "a09dcf112c9345a7"));
    assert!(!window_mask("pixel", "a09dcf112c9345a6"));
}

#[cfg(test)]
pub(crate) fn read_placed_srv(list: &HostList, view: &View) {
    let _ = readable(list, ResourceType::Srv, view, None);
}
