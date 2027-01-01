//! A lease can pin its entire 4 MiB slab. Bound both the number of slabs
//! and the number of ranges, independently of recipe complexity.
use super::*;
use std::collections::VecDeque;

type Source = (u64, u64, u64);
const SLOTS: usize = u128::BITS as usize;
const MAX_SLABS: usize = 16;
// Keep the old 64 x 32 KiB ceiling even when small copies share a chunk.
const POSITION_BYTES: u64 = 2 << 20;
const POSITION_CHUNKS: usize = 64;
const LARGE_RANGE: u64 = 128 << 10;

// Let a larger static mesh compete for the same byte and chunk budget
// only with headroom. Unknown pressure keeps the original admission limit.
pub(super) fn eligible(len: u64, large: bool, room: Option<u64>) -> bool {
    let limit = if large && budget(room) >= 8 { LARGE_RANGE } else { 32 << 10 };
    (1..=limit).contains(&len)
}

#[derive(Clone, Copy)]
pub(super) struct Positions {
    pub at: u64,
    pub len: u64,
}

impl Positions {
    fn chunks(self) -> std::ops::RangeInclusive<u64> {
        self.at / POOL_CHUNK..=(self.at + self.len - 1) / POOL_CHUNK
    }
}

pub(super) fn budget(room: Option<u64>) -> usize {
    match room {
        None => 1,
        // Charge a whole slab even if another live structure shares it.
        // Leave at least 15/16 of available headroom to other allocators.
        Some(n) => (n / (16 * SLAB)).min(MAX_SLABS as u64) as usize,
    }
}

struct Row<T> {
    key: Source,
    slab: u64,
    positions: Positions,
    value: T,
}

struct Group {
    slab: u64,
    mask: u128,
    last: u64,
}

// No allocations for a single eviction. Lease and position destructors
// may acquire locks, so the caller owns this until after unlocking.
pub(super) struct Removed<T> {
    pub first: Option<T>,
    pub more: Vec<T>,
}

impl<T> Removed<T> {
    pub fn new() -> Self {
        Self { first: None, more: Vec::new() }
    }

    fn push(&mut self, value: T) {
        if self.first.is_none() {
            self.first = Some(value);
        } else {
            self.more.push(value);
        }
    }

    pub fn len(&self) -> usize {
        usize::from(self.first.is_some()) + self.more.len()
    }
}

// Stable slot numbers let one input index multiple different recipes. The
// mask is only a shortlist. A match always needs the full safety checks.
pub(super) struct Pool<T> {
    rows: Vec<Option<Row<T>>>,
    free: u128,
    order: VecDeque<usize>,
    keys: HashMap<Source, u128>,
    slabs: VecDeque<Group>,
    admissions: u64,
    position_bytes: u64,
    chunks: HashMap<u64, u8>,
}

impl<T> Pool<T> {
    pub fn slabs(&self) -> usize {
        self.slabs.len()
    }

    pub fn new() -> Self {
        Self {
            rows: std::iter::repeat_with(|| None).take(SLOTS).collect(),
            free: u128::MAX,
            order: VecDeque::with_capacity(SLOTS),
            keys: HashMap::with_capacity(SLOTS),
            slabs: VecDeque::with_capacity(MAX_SLABS),
            admissions: 0,
            position_bytes: 0,
            chunks: HashMap::with_capacity(POSITION_CHUNKS + 2),
        }
    }

    fn remove(&mut self, i: usize) -> T {
        let row = self.rows[i].take().unwrap();
        let bit = 1u128 << i;
        self.free |= bit;
        self.order.remove(self.order.iter().position(|&slot| slot == i).unwrap());
        let keys = self.keys.get_mut(&row.key).unwrap();
        *keys &= !bit;
        if *keys == 0 {
            self.keys.remove(&row.key);
        }
        let j = self.slabs.iter().position(|s| s.slab == row.slab).unwrap();
        self.slabs[j].mask &= !bit;
        if self.slabs[j].mask == 0 {
            self.slabs.remove(j);
        }
        self.position_bytes -= row.positions.len;
        for chunk in row.positions.chunks() {
            let n = self.chunks.get_mut(&chunk).unwrap();
            *n -= 1;
            if *n == 0 {
                self.chunks.remove(&chunk);
            }
        }
        row.value
    }

    pub fn trim(&mut self, limit: usize, out: &mut Removed<T>) {
        while self.slabs.len() > limit {
            let mut mask = self.slabs[0].mask;
            while mask != 0 {
                out.push(self.remove(mask.trailing_zeros() as usize));
                mask &= mask - 1;
            }
        }
    }

    // Refresh a returning slab before trimming so a pressure change
    // doesn't evict its own siblings in preference to older groups.
    pub fn insert(
        &mut self,
        key: Source,
        slab: u64,
        positions: Positions,
        value: T,
        limit: usize,
        out: &mut Removed<T>,
    ) -> usize {
        debug_assert!((1..=MAX_SLABS).contains(&limit));
        debug_assert!((1..=LARGE_RANGE).contains(&positions.len));
        self.admissions = self.admissions.wrapping_add(1);
        if let Some(i) = self.slabs.iter().position(|s| s.slab == slab) {
            let group = self.slabs.remove(i).unwrap();
            self.slabs.push_back(group);
            self.trim(limit, out);
        } else {
            // A cold singleton can release a whole slab. Prefer it to a
            // dense neighbor in the oldest quarter, without protecting
            // stale groups indefinitely or reordering pressure trims.
            if self.slabs.len() == limit
                && limit >= 8
                && self.admissions.wrapping_sub(self.slabs[0].last) < SLOTS as u64
            {
                let i = (0..limit / 4).min_by_key(|&j| self.slabs[j].mask.count_ones()).unwrap();
                let victim = self.slabs.remove(i).unwrap();
                self.slabs.push_front(victim);
            }
            self.trim(limit - 1, out);
        }
        let slab_evictions = out.len();
        // Charge first so a crossing range and its shared chunks are
        // accounted for even if the last previous sharer is evicted.
        self.position_bytes += positions.len;
        for chunk in positions.chunks() {
            *self.chunks.entry(chunk).or_default() += 1;
        }
        while self.free == 0 || self.position_bytes > POSITION_BYTES || self.chunks.len() > POSITION_CHUNKS {
            out.push(self.remove(self.order[0]));
        }
        let slot = self.free.trailing_zeros() as usize;
        let bit = 1u128 << slot;
        self.free &= !bit;
        self.rows[slot] = Some(Row { key, slab, positions, value });
        self.order.push_back(slot);
        *self.keys.entry(key).or_default() |= bit;
        if let Some(last) = self.slabs.back_mut().filter(|s| s.slab == slab) {
            last.mask |= bit;
            last.last = self.admissions;
        } else {
            self.slabs.push_back(Group { slab, mask: bit, last: self.admissions });
        }
        slab_evictions
    }

    pub fn take(&mut self, key: Source, mut accepts: impl FnMut(&mut T) -> bool) -> Option<T> {
        let mut mask = *self.keys.get(&key)?;
        while mask != 0 {
            let i = mask.trailing_zeros() as usize;
            if accepts(&mut self.rows[i].as_mut().unwrap().value) {
                return Some(self.remove(i));
            }
            mask &= mask - 1;
        }
        None
    }
}

#[test]
fn memory_limits_charge_whole_slabs_and_release_every_pin_under_pressure() {
    assert_eq!(budget(None), 1);
    assert_eq!(budget(Some(63 << 20)), 0);
    assert_eq!(budget(Some(64 << 20)), 1);
    assert_eq!(budget(Some(256 << 20)), 4);
    assert_eq!(budget(Some(u64::MAX)), MAX_SLABS);
    let mut pool = Pool::new();
    let mut gone = Removed::new();
    for (i, slab) in [5, 6, 5, 7].into_iter().enumerate() {
        pool.insert((1, 0, 4), slab, Positions { at: i as u64 * 16, len: 16 }, i, 2, &mut gone);
    }
    assert_eq!(gone.first, Some(1));
    assert_eq!(gone.len(), 1);
    assert_eq!(pool.take((1, 0, 4), |x| *x == 2), Some(2));
    assert_eq!(pool.take((1, 0, 4), |x| *x == 1), None);
    pool.trim(0, &mut gone);
    assert_eq!(gone.len(), 3);
    assert_eq!(pool.free, u128::MAX);
    assert!(pool.chunks.is_empty() && pool.position_bytes == 0);
    assert!(pool.order.is_empty() && pool.slabs.is_empty() && pool.keys.is_empty());
}

#[test]
fn slot_recycling_keeps_storage_and_never_matches_an_evicted_id() {
    let mut pool = Pool::new();
    let storage = pool.rows.as_ptr();
    for id in 0..256 {
        let mut removed = Removed::new();
        pool.insert((id, 0, 1), id % 4, Positions { at: id * 16, len: 16 }, id, 4, &mut removed);
        assert_eq!(removed.first, id.checked_sub(SLOTS as u64));
        assert_eq!(pool.rows.as_ptr(), storage);
        assert!(removed.more.is_empty());
    }
    assert_eq!(pool.take((1, 0, 1), |_| true), None);
    for id in 128..256 {
        assert_eq!(pool.take((id, 0, 1), |_| true), Some(id));
    }
    assert!(pool.keys.is_empty() && pool.order.is_empty() && pool.slabs.is_empty());
}

#[test]
fn large_ranges_and_scattered_positions_respect_both_limits() {
    let mut pool = Pool::new();
    for i in 0..64 {
        let p = Positions { at: i << 15, len: 32 << 10 };
        assert_eq!(pool.insert((i, 0, 1), 0, p, i, 1, &mut Removed::new()), 0);
    }
    assert_eq!((pool.position_bytes, pool.chunks.len()), (POSITION_BYTES, 2));
    let mut gone = Removed::new();
    let p = Positions { at: POSITION_BYTES, len: 16 };
    pool.insert((64, 0, 1), 0, p, 64, 1, &mut gone);
    assert_eq!(gone.first, Some(0));
    pool.trim(0, &mut gone);
    assert!(pool.chunks.is_empty() && pool.position_bytes == 0);
    for i in 0..64 {
        let p = Positions { at: i * POOL_CHUNK, len: 16 };
        pool.insert((i, 0, 1), 0, p, i, 1, &mut Removed::new());
    }
    let mut gone = Removed::new();
    let cross = Positions { at: 65 * POOL_CHUNK - 16, len: 32 };
    pool.insert((64, 0, 1), 0, cross, 64, 1, &mut gone);
    assert_eq!((gone.first, gone.more), (Some(0), vec![1]));
    assert_eq!(pool.chunks.len(), 64);
    assert_eq!(pool.take((64, 0, 1), |_| true), Some(64));
    assert_eq!(pool.chunks.len(), 62);
}

#[test]
fn spare_a_dense_slab_until_it_ages_out() {
    let mut pool = Pool::new();
    for i in 0u64..=140 {
        let slab = i.saturating_sub(3);
        let p = Positions { at: i * 16, len: 16 };
        let mut gone = Removed::new();
        pool.insert((i, 0, 1), slab, p, i, 16, &mut gone);
        if i == 19 {
            assert_eq!(gone.first, Some(4));
            assert!(pool.keys.contains_key(&(0, 0, 1)));
        }
    }
    assert_eq!(pool.slabs(), 16);
    assert!(!pool.keys.contains_key(&(0, 0, 1)));
}

#[test]
fn larger_completed_meshes_share_the_existing_position_budget() {
    let room = Some(512 << 20);
    assert!(!eligible(LARGE_RANGE, false, room));
    assert!(!eligible(LARGE_RANGE, true, None));
    assert!(!eligible(LARGE_RANGE, true, Some(127 << 20)));
    assert!(!eligible(LARGE_RANGE + 1, true, room));
    assert!(eligible(LARGE_RANGE, true, room));
    let mut pool = Pool::new();
    let mut gone = Removed::new();
    for i in 0..24 {
        let p = Positions { at: i * LARGE_RANGE, len: LARGE_RANGE };
        pool.insert((i, 1, 2), 1, p, i, budget(room), &mut gone);
        assert!(pool.position_bytes <= POSITION_BYTES && pool.chunks.len() <= POSITION_CHUNKS);
    }
    assert!(pool.take((0, 1, 2), |_| true).is_none());
    assert_eq!(pool.take((23, 1, 2), |_| true), Some(23));
    pool.trim(0, &mut gone);
    assert_eq!(gone.len(), 23);
}
