//! Only delay a packed billboard for a root in a selected main-view group.
//! A miss (including stale data or a full bucket) leaves the native fade alone.
//!
//! Selection and list recording belong to the title's frame. The queue can
//! present an older frame between them, so its completion count cannot
//! identify either the selected roots or the next frame's child mask.
use crate::frame;
use std::sync::{LazyLock, Mutex};

type PackedEntry = [u32; 2];
type ChildEntry = [u32; 5];
use jaxe_shader::spirv::{PACKED_PROBES, PACKED_SLOTS};

#[derive(Default)]
struct Roots {
    frame: Option<u64>,
    cells: Vec<PackedEntry>,
}

// The origin wait can occur anywhere in the selector job. In particular,
// two successive jobs can both publish with the same title frame number.
// Once the first culler has acquired a view, subsequent writes are for the
// next view. Keep the acquired data immutable for all remaining batches.
#[derive(Default)]
struct View {
    selected: Vec<([u32; 4], f32)>,
    packed: Roots,
    children: Children,
}

#[derive(Default)]
struct Visibility {
    recorded: Option<u64>,
    uploads: [Option<Upload>; 2],
    active: View,
    pending: View,
    following: Children,
}

impl Visibility {
    fn publication(&self, now: u64) -> u64 {
        now.wrapping_add(u64::from(self.recorded == Some(now)))
    }

    fn acquire(&mut self, now: u64) -> &View {
        if self.recorded != Some(now) {
            self.uploads = Default::default();
            self.recorded = Some(now);
            std::mem::swap(&mut self.active, &mut self.pending);
            // Only a previously unconsumed table may arrive one frame late.
            for stamp in [
                &mut self.active.packed.frame,
                &mut self.active.children.frame,
            ] {
                *stamp = stamp.filter(|f| now.wrapping_sub(*f) <= 1).map(|_| now);
            }
            self.active.resolve();
            // Child coverage produced alongside this selection is consumed
            // by the parent one view later. Recycle storage, never entries.
            std::mem::swap(&mut self.pending.children, &mut self.following);
            self.pending.packed.frame = None;
            self.following.frame = None;
            let next = now.wrapping_add(1);
            self.pending.children.frame = self
                .pending
                .children
                .frame
                .filter(|f| next.wrapping_sub(*f) <= 1)
                .map(|_| next);
        }
        &self.active
    }
}

static VISIBILITY: LazyLock<Mutex<Visibility>> = LazyLock::new(Mutex::default);

// These are exactly the slots read by the GPU. Entries are never deleted
// during construction, so the first empty slot also terminates a CPU lookup.
fn probes(hash: u32, slots: u32, count: u32) -> impl Iterator<Item = usize> {
    let first = hash >> (slots.leading_zeros() + 1);
    (0..count).map(move |i| {
        let at = first.wrapping_add(i.wrapping_mul(hash | 1));
        (at & (slots - 1)) as usize
    })
}

// A full probe chain need not mean a full table. Selection order varies
// between jobs, so dropping the last insert can flash a different billboard
// each frame. Move at most two occupants, only to their own legal slots,
// and only after finding an empty destination. Never evict another tree.
#[cold]
fn make_room<T: Copy>(
    cells: &mut [T],
    hash: u32,
    count: u32,
    occupied: impl Fn(T) -> Option<u32>,
) -> Option<usize> {
    let slots = cells.len() as u32;
    for src in probes(hash, slots, count) {
        let key = occupied(cells[src])?;
        for dst in probes(key, slots, count) {
            if occupied(cells[dst]).is_none() {
                cells[dst] = cells[src];
                return Some(src);
            }
        }
    }
    for src in probes(hash, slots, count) {
        let key = occupied(cells[src])?;
        for mid in probes(key, slots, count).filter(|&i| i != src) {
            let other = occupied(cells[mid])?;
            for dst in probes(other, slots, count) {
                if occupied(cells[dst]).is_none() {
                    cells[dst] = cells[mid];
                    cells[mid] = cells[src];
                    return Some(src);
                }
            }
        }
    }
    None
}

impl View {
    fn select(&mut self, frame: u64, xyz: [f32; 3], slot: u16, packed: bool, end: f32) {
        if !xyz.iter().all(|x| x.is_finite()) {
            return;
        }
        if self.children.frame != Some(frame) {
            self.selected.clear();
            self.children.begin(frame);
        }
        if packed {
            let [x, y, z] = xyz.map(f32::to_bits);
            self.selected.push(([x, y, z, u32::from(slot)], end));
        } else {
            self.children.insert(frame, xyz, slot, 0, end);
        }
    }

    // Resolve once before either culler sees the view. A distance does not
    // identify an owner. Merge groups with the same exact root and slot
    // before distinct owners compete for the same packed shader key.
    fn resolve(&mut self) {
        if let Some(frame) = self.children.frame {
            self.selected.sort_unstable_by_key(|&(key, _)| key);
            for group in self.selected.chunk_by(|a, b| a.0 == b.0) {
                let ([x, y, z, slot], _) = group[0];
                let xyz = [x, y, z].map(f32::from_bits);
                let end = group.iter().fold(0f32, |max, &(_, end)| max.max(end));
                self.children.insert(frame, xyz, slot as u16, 0, end);
                self.packed.insert(frame, xyz, end);
            }
        }
        self.selected.clear();
    }
}

impl Roots {
    fn insert(&mut self, frame: u64, [x, y, z]: [f32; 3], end: f32) {
        if !(x.abs() < 13000. && y.abs() < 13000. && z.abs() < 1600.) {
            return;
        }
        if self.frame != Some(frame) {
            self.cells.resize(PACKED_SLOTS as usize, [0; 2]);
            self.cells.fill([0; 2]);
            self.frame = Some(frame);
        }
        // Float rounding can put the two endpoints two cells apart.
        // Include the shader's center even when it is neither endpoint.
        let cells = |v: f32, radius: f32, scale: f32, bias: f32| {
            let cell = |p: f32| (p * scale + bias) as u32;
            cell(v - radius)..=cell(v + radius)
        };
        let xy = |v| cells(v, 0.05, 10., 131072.);
        for a in xy(x) {
            for b in xy(y) {
                for c in cells(z, 0.01, 20., 32768.) {
                    let key = a.wrapping_mul(0x9e37_79b9)
                        ^ b.wrapping_mul(0x85eb_ca6b)
                        ^ c.wrapping_mul(0xc2b2_ae35);
                    self.insert_key(key, end);
                }
            }
        }
    }

    fn insert_key(&mut self, key: u32, end: f32) {
        if key == 0 {
            return; // Reserved for a miss by the shader.
        }
        for at in probes(key, PACKED_SLOTS, PACKED_PROBES) {
            let entry = &mut self.cells[at];
            if entry[0] == 0 {
                *entry = [key, end.to_bits()];
                return;
            }
            if entry[0] == key {
                entry[1] = entry[1].min(end.to_bits());
                return;
            }
        }
        if let Some(at) = make_room(&mut self.cells, key, PACKED_PROBES, |[k, _]| {
            (k != 0).then_some(k)
        }) {
            self.cells[at] = [key, end.to_bits()];
        }
    }

    fn current(&self, frame: u64) -> Option<&[[u32; 2]]> {
        (self.frame == Some(frame)).then_some(&self.cells)
    }
}

pub(super) fn reset() {
    *VISIBILITY.lock().unwrap_or_else(|e| e.into_inner()) = Visibility::default();
}

pub fn selected_tree_roots(packed: bool, roots: impl Iterator<Item = (f32, f32, f32, f32)>) {
    let mut tables = VISIBILITY.lock().unwrap_or_else(|e| e.into_inner());
    let frame = tables.publication(frame::current());
    let pending = &mut tables.pending;
    for (slot, (x, y, z, end)) in roots.enumerate() {
        if !(20.0..=500.).contains(&end) || slot > u16::MAX as usize {
            continue;
        }
        pending.select(frame, [x, y, z], slot as u16, packed, end);
    }
}

// A list allocator can reset before another list using this view is
// submitted. Keep shared bytes outside both allocators. Limit the number
// of outstanding snapshots and fall back to the original private upload
// if retirement lags (never wait or overwrite a busy snapshot).
#[derive(Default)]
struct Pool {
    allocated: usize,
    free: Vec<usize>,
}

static POOLS: LazyLock<[Mutex<Pool>; 2]> = LazyLock::new(Default::default);

impl Pool {
    fn take(&mut self, allocate: impl FnOnce() -> Option<usize>) -> Option<usize> {
        if let Some(at) = self.free.pop() {
            return Some(at);
        }
        if self.allocated >= 8 {
            return None;
        }
        let at = allocate()?;
        self.allocated += 1;
        Some(at)
    }
}

struct Slab {
    pool: &'static Mutex<Pool>,
    at: usize,
}

impl Drop for Slab {
    fn drop(&mut self) {
        self.pool
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .free
            .push(self.at);
    }
}

struct Upload {
    born: u64,
    slab: Option<Slab>,
}

impl Drop for Upload {
    fn drop(&mut self) {
        // First use was recorded after born. Wait for every open list
        // since then and all submitted lanes, including deferred batches.
        if let Some(slab) = self.slab.take() {
            super::sync::retire_since(slab, self.born);
        }
    }
}

pub(super) fn upload(program: u32, private: impl FnOnce(usize) -> u64) -> u64 {
    let mut tables = VISIBILITY.lock().unwrap_or_else(|e| e.into_inner());
    let now = frame::current();
    tables.acquire(now);
    let Visibility {
        active, uploads, ..
    } = &mut *tables;
    let (kind, src, bytes) = match program {
        jaxe_shader::spirv::TREE_CULL => {
            let Some(cells) = active.packed.current(now) else {
                return 0;
            };
            (0, cells.as_ptr().cast::<u8>(), std::mem::size_of_val(cells))
        }
        jaxe_shader::spirv::CHILD_CULL if active.children.frame == Some(now) => {
            let cells = active.children.cells.as_slice();
            (1, cells.as_ptr().cast::<u8>(), std::mem::size_of_val(cells))
        }
        _ => return 0,
    };
    let entry = &mut uploads[kind];
    if let Some(slab) = entry.as_ref().and_then(|u| u.slab.as_ref()) {
        slab.at as u64
    } else {
        let shared = POOLS[kind]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take(|| super::list::tree_upload_slab(bytes));
        let at = if let Some(at) = shared {
            crate::um::used("a tree visibility table", at as u64, bytes as u64);
            *entry = Some(Upload {
                born: super::sync::now(),
                slab: Some(Slab {
                    pool: &POOLS[kind],
                    at,
                }),
            });
            at as u64
        } else {
            private(bytes)
        };
        if at != 0 {
            // SAFETY: the source is immutable under VISIBILITY. Both paths
            // return exclusive CPU upload memory of this table's exact size.
            unsafe { std::ptr::copy_nonoverlapping(src, at as *mut u8, bytes) };
        }
        at
    }
}

#[test]
fn tree_visibility_upload_waits_for_both_lists_after_frame_rollover() {
    use super::sync;
    static TEST_POOL: LazyLock<Mutex<Pool>> = LazyLock::new(Default::default);
    let mut view = Visibility::default();
    view.acquire(7);
    let first = 0xD126_F101;
    let second = 0xD126_F102;
    let first_turn = sync::opened(first);
    view.uploads[0] = Some(Upload {
        born: sync::now(),
        slab: Some(Slab {
            pool: &TEST_POOL,
            at: 42,
        }),
    });
    sync::closed(first);
    let second_turn = sync::opened(second);
    view.acquire(7);
    assert!(view.uploads[0].is_some());
    view.acquire(8);
    assert!(view.uploads[0].is_none());
    sync::retire_passed::<Slab>(&[first], |s| std::ptr::eq(s.pool, &*TEST_POOL));
    assert!(TEST_POOL.lock().unwrap().free.is_empty());
    sync::abandoned(first, first_turn);
    sync::closed(second);
    let pass = || sync::retire_passed::<Slab>(&[second], |s| std::ptr::eq(s.pool, &*TEST_POOL));
    pass();
    assert!(TEST_POOL.lock().unwrap().free.is_empty());
    sync::abandoned(second, second_turn);
    pass();
    assert_eq!(TEST_POOL.lock().unwrap().free, [42]);
}

#[test]
fn tree_visibility_pool_falls_back_until_retirement() {
    let mut pool = Pool::default();
    assert_eq!(pool.take(|| None), None);
    for addr in 1..=8 {
        assert_eq!(pool.take(|| Some(addr)), Some(addr));
    }
    assert_eq!(pool.take(|| panic!("must not grow")), None);
    pool.free.push(3);
    assert_eq!(pool.take(|| panic!("must reuse")), Some(3));
    assert_eq!(pool.take(|| Some(9)), None);
}

#[test]
fn tree_visibility_expires_and_covers_packed_position_rounding() {
    let mut table = Roots::default();
    table.insert(1, [f32::NAN, 1., 1.], 500.);
    assert!(table.current(1).is_none());
    table.insert(1, [0., 0., 0.], 500.);
    table.insert(1, [0., 0., 0.], 290.);
    let cells = table.current(1).unwrap();
    assert_eq!(
        std::mem::size_of_val(cells) as u64,
        u64::from(PACKED_SLOTS) * 8
    );
    // Same root as the shader fixture. Include both sides of all three edges.
    assert_eq!(
        cells[817790976 >> (PACKED_SLOTS.leading_zeros() + 1)],
        [817790976, 290f32.to_bits()]
    );
    assert_eq!(cells.iter().filter(|k| k[0] != 0).count(), 8);
    assert!(table.current(2).is_none());
    table.insert(2, [1.12, 1.12, 1.025], 500.);
    assert_eq!(
        table
            .current(2)
            .unwrap()
            .iter()
            .filter(|k| k[0] != 0)
            .count(),
        4
    );
}

// The parent copies its coverage mask one frame after the child marks it.
// Keep CPU records for that same interval, never guest pointers. Every
// command list for the same view can share one immutable upload.
use jaxe_shader::spirv::{CHILD_HASH, CHILD_PROBES, CHILD_SLOTS};
#[derive(Default)]
struct Children {
    frame: Option<u64>,
    cells: Vec<ChildEntry>,
}

fn child_hash(key: [u32; 4]) -> u32 {
    key.into_iter()
        .zip(CHILD_HASH)
        .fold(0, |h, (x, c)| h ^ x.wrapping_mul(c))
}

impl Children {
    fn begin(&mut self, frame: u64) {
        self.cells.resize(CHILD_SLOTS as usize, [0; 5]);
        self.cells.fill([0; 5]);
        self.frame = Some(frame);
    }

    fn insert(&mut self, frame: u64, xyz: [f32; 3], slot: u16, alpha: u8, end: f32) {
        if (alpha == 0 && end == 0.) || !xyz.iter().all(|x| x.is_finite()) {
            return;
        }
        if self.frame != Some(frame) {
            self.begin(frame);
        }
        let [x, y, z] = xyz.map(f32::to_bits);
        let slot = u32::from(slot);
        let hash = child_hash([x, y, z, slot]);
        for at in probes(hash, CHILD_SLOTS, CHILD_PROBES) {
            let [a, b, c, d, old] = self.cells[at];
            if (d == 0 && old == 0) || [a, b, c, d >> 8] == [x, y, z, slot] {
                let cutoff = match (old, end) {
                    (0, _) => end.to_bits(),
                    (_, 0.) => old,
                    _ => old.min(end.to_bits()),
                };
                let amount = if alpha == 0 {
                    d & 255
                } else {
                    u32::from(alpha)
                };
                self.cells[at] = [x, y, z, slot << 8 | amount, cutoff];
                return;
            }
        }
        if let Some(at) = make_room(&mut self.cells, hash, CHILD_PROBES, |[a, b, c, d, old]| {
            (d != 0 || old != 0).then(|| child_hash([a, b, c, d >> 8]))
        }) {
            self.cells[at] = [x, y, z, slot << 8 | u32::from(alpha), end.to_bits()];
        }
        // On overflow leave the title's own coverage decision in place.
    }
}

pub fn tree_child_alpha(xyz: [f32; 3], slot: u16, alpha: u8) {
    let mut tables = VISIBILITY.lock().unwrap_or_else(|e| e.into_inner());
    // Parent mask consumes this alpha on the following title frame.
    let f = tables.publication(frame::current()).wrapping_add(1);
    tables.following.insert(f, xyz, slot, alpha, 0.);
}

#[test]
fn linked_children_match_the_full_instance_and_expire() {
    let mut table = Children::default();
    let pos = [-2049.9927, -4215.815, 1.507324];
    table.insert(1, pos, 0, 1, 0.);
    assert_eq!(
        std::mem::size_of_val(table.cells.as_slice()) as u64,
        u64::from(CHILD_SLOTS) * 20
    );
    table.insert(1, pos, 1, 62, 0.);
    table.insert(1, pos, 0, 255, 0.);
    table.insert(1, pos, 0, 0, 500.);
    table.insert(1, pos, 0, 0, 310.);
    assert_eq!(
        table.cells.iter().find(|c| c[3] == 255).unwrap()[4],
        310f32.to_bits()
    );
    let mut cells = table
        .cells
        .iter()
        .filter(|c| c[3] != 0)
        .map(|c| c[3])
        .collect::<Vec<_>>();
    cells.sort();
    assert_eq!(cells, [255, 318]);
    table.insert(3, pos, 0, 2, 0.);
    assert_eq!(table.cells.iter().filter(|c| c[3] != 0).count(), 1);
    assert_eq!(table.cells.iter().find(|c| c[3] != 0).unwrap()[3], 2);
}

#[test]
fn tree_visibility_accepts_a_late_view_once_for_both_cullers() {
    let mut v = Visibility::default();
    for stamp in [1149, u64::MAX] {
        v.pending.select(stamp, [1., 1., 1.], 0, true, 300.);
        let now = stamp.wrapping_add(1);
        for _ in 0..4 {
            let view = v.acquire(now);
            assert!(view.packed.current(now).is_some());
            assert_eq!(view.children.frame, Some(now));
        }
        let empty = v.acquire(now.wrapping_add(1));
        assert!(empty.packed.frame.is_none());
        assert!(empty.children.frame.is_none());
    }
    v.pending.select(1152, [1., 1., 1.], 0, true, 300.);
    assert!(v.acquire(1154).packed.frame.is_none());
    // An unconsumed selection superseded before acquisition cannot extend
    // the same root in a later frame, even when the stale view is recycled.
    v.pending.select(1155, [1.; 3], 0, true, 500.);
    v.pending.select(1156, [1.; 3], 0, true, 230.);
    let view = v.acquire(1156);
    assert!(
        view.packed
            .current(1156)
            .unwrap()
            .iter()
            .all(|c| c[0] == 0 || c[1] == 230f32.to_bits())
    );
}

#[test]
fn tree_visibility_keeps_split_jobs_whole_and_views_separate() {
    let mut v = Visibility::default();
    // Two entries from one job straddle the origin wait. The previous
    // view's child and packed dispatches must keep their original snapshot.
    v.pending.packed.insert(2937, [0., 0., 0.], 310.);
    v.following.insert(2938, [1.; 3], 1, 62, 0.);
    v.acquire(2937);
    for now in [2937, 2938] {
        let f = v.publication(now);
        assert_eq!(f, 2938);
        let x = if now == 2937 { 1. } else { 2. };
        v.pending.select(f, [x; 3], 1, true, 260.);
        v.following.insert(f + 1, [x; 3], 1, 95, 0.);
        if now == 2937 {
            let old = v.acquire(now);
            assert!(old.children.frame.is_none());
            assert!(
                old.packed
                    .cells
                    .iter()
                    .all(|c| c[0] == 0 || c[1] == 310f32.to_bits())
            );
        }
    }
    let full = v.acquire(2938);
    assert_eq!(
        full.packed
            .cells
            .iter()
            .filter(|c| c[1] == 260f32.to_bits())
            .count(),
        16
    );
    assert!(full.packed.cells.iter().all(|c| c[1] != 310f32.to_bits()));
    assert_eq!(full.children.cells.iter().filter(|c| c[4] != 0).count(), 2);
    assert!(
        full.children
            .cells
            .iter()
            .any(|c| c[3] & 255 == 62 && c[4] == 260f32.to_bits())
    );
    let next = v.acquire(2939);
    assert!(next.packed.frame.is_none());
    assert_eq!(
        next.children
            .cells
            .iter()
            .filter(|c| c[3] & 255 == 95 && c[4] == 0)
            .count(),
        2
    );
    assert!(v.acquire(2940).children.frame.is_none());
}

#[test]
fn tree_visibility_dense_packed_keys_remain_reachable() {
    // Exercise more distinct entries than the old forest limit. Check each
    // key after all relocations, using only the shader's own probe sequence.
    let mut table = Roots {
        frame: Some(1),
        cells: vec![[0; 2]; PACKED_SLOTS as usize],
    };
    let keys = (1..=300_000u32).map(|i| i.wrapping_mul(0x9e37_79b9));
    for key in keys.clone() {
        table.insert_key(key, 500.);
    }
    for key in keys {
        assert!(
            probes(key, PACKED_SLOTS, PACKED_PROBES)
                .any(|i| table.cells[i] == [key, 500f32.to_bits()])
        );
    }
}

#[test]
fn tree_visibility_resolves_packed_collisions_without_losing_old_cutoffs() {
    let mut table = Roots {
        frame: Some(1),
        cells: vec![[0; 2]; PACKED_SLOTS as usize],
    };
    let key = 2910363114;
    let mut occupants = Vec::new();
    for at in probes(key, PACKED_SLOTS, PACKED_PROBES) {
        let other = ((at as u32) << (PACKED_SLOTS.leading_zeros() + 1)) | 1;
        table.insert_key(other, 260.);
        occupants.push(other);
    }
    table.insert_key(key, 500.);
    table.insert_key(key, 300.);
    for k in occupants.into_iter().chain([key]) {
        let hits: Vec<_> = probes(k, PACKED_SLOTS, PACKED_PROBES)
            .map(|at| table.cells[at])
            .filter(|e| e[0] == k)
            .collect();
        assert_eq!(
            hits,
            [[k, if k == key { 300f32 } else { 260f32 }.to_bits()]]
        );
    }
}

#[test]
fn tree_visibility_two_moves_are_bounded_and_failure_is_atomic() {
    // All hashes below step by one. With two probes, key 3 (step three)
    // can use 0 or 3. Both are busy, and both neighbours are busy too.
    let mut cells = [1u32, 0x20000001, 0, 0x60000001, 0x80000001, 0, 0, 0];
    let occupied = |key| (key != 0).then_some(key);
    let at = make_room(&mut cells, 3, 2, occupied).unwrap();
    cells[at] = 3;
    assert_eq!(cells, [3, 1, 0x20000001, 0x60000001, 0x80000001, 0, 0, 0]);
    let mut full = [1u32; 8];
    assert_eq!(make_room(&mut full, 3, 2, occupied), None);
    assert_eq!(full, [1; 8]);
}

#[test]
fn linked_children_relocate_by_full_key_and_preserve_alpha() {
    let mut c = Children::default();
    let mut keys = Vec::new();
    let xyz = [1f32, 2., 3.];
    let [x, y, z] = xyz.map(f32::to_bits);
    let hash = child_hash([x, y, z, 4]);
    for at in probes(hash, CHILD_SLOTS, CHILD_PROBES) {
        // Find a different root whose first choice is this slot.
        let other = (0x41000000..0x42000000)
            .find(|&a| {
                probes(child_hash([a, y, z, 7]), CHILD_SLOTS, CHILD_PROBES).next() == Some(at)
            })
            .unwrap();
        let other_xyz = [f32::from_bits(other), 2., 3.];
        c.insert(5, other_xyz, 7, 62, 310.);
        keys.push([other, y, z, 7]);
    }
    c.insert(5, xyz, 4, 95, 260.);
    c.insert(5, xyz, 4, 0, 240.);
    for key in keys.into_iter().chain([[x, y, z, 4]]) {
        let [a, b, d, slot] = key;
        let (alpha, end) = if slot == 4 {
            (95, 240f32)
        } else {
            (62, 310f32)
        };
        assert!(
            probes(child_hash(key), CHILD_SLOTS, CHILD_PROBES)
                .any(|at| c.cells[at] == [a, b, d, slot << 8 | alpha, end.to_bits()])
        );
    }
}

#[test]
fn tree_visibility_shared_root_keeps_the_longer_mesh_in_either_order() {
    let mut v = Visibility::default();
    let xyz = [1., 2., 3.];
    for (frame, ends) in [(1, [296., 230.]), (2, [230., 296.]), (3, [230., 230.])] {
        for end in ends {
            v.pending.select(frame, xyz, 0, true, end);
        }
        let view = v.acquire(frame);
        let expected = if frame == 3 { 230f32 } else { 296f32 };
        assert_eq!(
            view.children.cells.iter().find(|c| c[4] != 0).unwrap()[4],
            expected.to_bits()
        );
        let keys: Vec<_> = view
            .packed
            .current(frame)
            .unwrap()
            .iter()
            .filter(|c| c[0] != 0)
            .collect();
        assert_eq!(keys.len(), 8);
        assert!(keys.iter().all(|c| c[1] == expected.to_bits()));
    }
}

#[test]
fn tree_visibility_a_mesh_only_group_cannot_delay_a_packed_neighbour() {
    let mut v = Visibility::default();
    let xyz = [1., 2., 3.];
    for (frame, order) in [(1, [true, false]), (2, [false, true])] {
        for packed in order {
            v.pending
                .select(frame, xyz, 0, packed, if packed { 230. } else { 296. });
        }
        let view = v.acquire(frame);
        assert_eq!(
            view.children.cells.iter().find(|c| c[4] != 0).unwrap()[4],
            230f32.to_bits()
        );
        assert!(
            view.packed
                .current(frame)
                .unwrap()
                .iter()
                .all(|c| c[0] == 0 || c[1] == 230f32.to_bits())
        );
    }
}

#[test]
fn tree_visibility_resolves_exact_owners_before_packed_neighbours() {
    let a = [1., 2., 3.];
    for (b, slot) in [([1.001, 2., 3.], 0), (a, 1)] {
        let short = (a, 0, 230.);
        let first = (b, slot, 230.);
        let last = (b, slot, 296.);
        for order in [
            [short, first, last],
            [short, last, first],
            [first, short, last],
            [first, last, short],
            [last, first, short],
            [last, short, first],
        ] {
            let mut v = Visibility::default();
            for (xyz, slot, end) in order {
                v.pending.select(1, xyz, slot, true, end);
            }
            let view = v.acquire(1);
            let mut occupied = view.packed.current(1).unwrap().iter().filter(|c| c[0] != 0);
            assert_eq!(occupied.clone().count(), 8);
            assert!(occupied.all(|c| c[1] == 230f32.to_bits()));
            for (xyz, slot, end) in [short, last] {
                let [x, y, z] = xyz.map(f32::to_bits);
                let key = [x, y, z, u32::from(slot)];
                assert!(
                    probes(child_hash(key), CHILD_SLOTS, CHILD_PROBES)
                        .any(|i| view.children.cells[i] == [x, y, z, key[3] << 8, end.to_bits()])
                );
            }
        }
    }
}

#[test]
fn tree_visibility_includes_shader_center_between_rounded_endpoints() {
    // Exactly -2048.75048828125 in f32. The two endpoints are two cells apart.
    let x = -2048.7505_f32;
    let mut v = Visibility::default();
    v.pending.select(1, [x, 2., 3.], 0, true, 230.);
    let cells = v.acquire(1).packed.current(1).unwrap();
    assert_eq!(cells.iter().filter(|c| c[0] != 0).count(), 12);
    let center = (x * 10. + 131072.) as u32;
    assert_eq!(center, 110584);
    for a in [center, center - 1, center + 1] {
        for b in [131092u32, 131091] {
            for c in [32828u32, 32827] {
                let key = a.wrapping_mul(0x9e37_79b9)
                    ^ b.wrapping_mul(0x85eb_ca6b)
                    ^ c.wrapping_mul(0xc2b2_ae35);
                assert!(
                    probes(key, PACKED_SLOTS, PACKED_PROBES)
                        .any(|i| cells[i] == [key, 230f32.to_bits()]),
                    "missing {a}, {b}, {c}"
                );
            }
        }
    }
}
