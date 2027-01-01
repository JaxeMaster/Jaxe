//! Physical mip tiles come from bounded, shared DEFAULT heaps. The host
//! owns one D3D12 device. Each allocation covers a contiguous run of at
//! most 64 tiles so one word tracks every live range in a block.
use super::*;
use std::sync::atomic::Ordering::Relaxed;

pub(super) const MAX_RUN: u32 = 64;
const LIMIT: u32 = 1024; // 64 MiB total, including outstanding heap creation.
const MIN_BLOCK: u32 = 16; // Keep at most one idle block of 1 MiB.

#[derive(Clone, Copy, Default)]
struct Slots {
    live: u64,
    touched: u64,
}

impl Slots {
    fn take(&mut self, size: u32, n: u32) -> Option<(u64, bool)> {
        if n == 0 || n > size || size > MAX_RUN {
            return None;
        }
        let bits = u64::MAX >> (64 - n);
        let mut start = 0;
        while start <= size - n {
            let mask = bits << start;
            let conflict = mask & self.live;
            if conflict == 0 {
                let recycled = mask & self.touched != 0;
                self.live |= mask;
                self.touched |= mask;
                return Some((mask, recycled));
            }
            start = 64 - conflict.leading_zeros();
        }
        None
    }

    fn release(&mut self, mask: u64) {
        debug_assert_eq!(self.live & mask, mask);
        self.live &= !mask;
    }
}

// Prefer an exact free run, preserving contiguous space for larger mips.
// Decide under the same lock as take(). The live and recycled masks remain
// authoritative even for the final tile in a 64-tile block.
fn best_run(
    blocks: impl Iterator<Item = (u32, Slots)>,
    n: u32,
) -> Option<(usize, u64, bool)> {
    if !(1..=MAX_RUN).contains(&n) {
        return None;
    }
    let mut first = None;
    let mut best = None;
    let mut shortest = MAX_RUN + 1;
    for (i, (size, slots)) in blocks.enumerate() {
        if n > size || size > MAX_RUN {
            continue;
        }
        let mut free = !slots.live & (u64::MAX >> (MAX_RUN - size));
        while free != 0 {
            let at = free.trailing_zeros();
            let len = (free >> at).trailing_ones();
            let mask = (u64::MAX >> (MAX_RUN - len)) << at;
            free &= !mask;
            if len < n || len >= shortest {
                continue;
            }
            first.get_or_insert((i, at));
            shortest = len;
            best = Some((i, (u64::MAX >> (MAX_RUN - n)) << at, first != Some((i, at))));
            if len == n {
                return best;
            }
        }
    }
    best
}

struct Block {
    heap: ID3D12Heap,
    size: u32,
    slots: Slots,
}

impl Block {
    fn take(&mut self, n: u32) -> Option<Lease> {
        let (mask, recycled) = self.slots.take(self.size, n)?;
        Some(Lease {
            heap: self.heap.clone(),
            mask,
            recycled,
        })
    }
}

struct Arena {
    blocks: Vec<Block>,
    pending: u32,
}

impl Arena {
    fn take_best(&mut self, n: u32) -> Option<Lease> {
        let (i, mask, changed) = best_run(self.blocks.iter().map(|b| (b.size, b.slots)), n)?;
        let block = &mut self.blocks[i];
        let recycled = mask & block.slots.touched != 0;
        debug_assert_eq!(block.slots.live & mask, 0);
        block.slots.live |= mask;
        block.slots.touched |= mask;
        crate::native_trials::FIT.fetch_add(1, Relaxed);
        if changed {
            crate::native_trials::MOVED.fetch_add(1, Relaxed);
        }
        Some(Lease { heap: block.heap.clone(), mask, recycled })
    }

    fn committed(&self) -> u32 {
        self.blocks.iter().map(|b| b.size).sum()
    }
    fn plan(&mut self, n: u32) -> Option<u32> {
        if !(1..=MAX_RUN).contains(&n) {
            return None;
        }
        let size = n.next_power_of_two().max(MIN_BLOCK);
        if self.committed() + self.pending + size > LIMIT {
            return None;
        }
        self.pending += size;
        Some(size)
    }
}

static ARENA: Mutex<Arena> = Mutex::new(Arena {
    blocks: Vec::new(),
    pending: 0,
});
static CREATED: AtomicU64 = AtomicU64::new(0);
static REUSED: AtomicU64 = AtomicU64::new(0);

fn lock() -> std::sync::MutexGuard<'static, Arena> {
    ARENA.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) struct Lease {
    pub(super) heap: ID3D12Heap,
    mask: u64,
    pub(super) recycled: bool,
}

impl Lease {
    pub(super) fn offset(&self) -> u32 {
        self.mask.trailing_zeros()
    }
    pub(super) fn len(&self) -> u32 {
        self.mask.count_ones()
    }
}

fn create(host: &Host, size: u32) -> Option<ID3D12Heap> {
    let bytes = u64::from(size) * TILE;
    if !crate::cardmem::may_grow(bytes) {
        return None;
    }
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: bytes,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        },
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
        ..Default::default()
    };
    let mut heap = None;
    // SAFETY: a whole number of tiles on the host's live device.
    unsafe { host.device.CreateHeap(&desc, &mut heap).ok()? };
    heap
}

// This is an admission hint, never a reservation. Probe a copy of the
// bitmap to account for fragmentation without touching live leases.
pub(super) fn may_fit(n: u32) -> bool {
    if !(1..=MAX_RUN).contains(&n) {
        return false;
    }
    let a = lock();
    a.committed() + a.pending + n.next_power_of_two().max(MIN_BLOCK) <= LIMIT
        || a.blocks.iter().any(|b| {
            let mut probe = b.slots;
            probe.take(b.size, n).is_some()
        })
}

pub(super) fn acquire(host: &Host, n: u32) -> Option<Lease> {
    let size = {
        let mut a = lock();
        let span = if crate::native_trials::options().tiles {
            a.take_best(n)
        } else {
            a.blocks.iter_mut().find_map(|b| b.take(n))
        };
        if let Some(span) = span {
            if span.recycled {
                REUSED.fetch_add(1, Relaxed);
            }
            return Some(span);
        }
        a.plan(n)?
    };
    // Never call a driver allocator or sample the memory budget under the pool lock.
    let heap = create(host, size);
    let mut a = lock();
    a.pending -= size;
    let mut block = Block {
        heap: heap?,
        size,
        slots: Slots::default(),
    };
    let span = block.take(n)?;
    a.blocks.push(block);
    CREATED.fetch_add(1, Relaxed);
    Some(span)
}

impl Drop for Lease {
    fn drop(&mut self) {
        // Hosted retires the resource before this lease, after its final
        // submission. The lease's COM reference outlives the pool lock.
        let mut a = lock();
        let i = a.blocks.iter().position(|b| b.heap == self.heap).unwrap();
        a.blocks[i].slots.release(self.mask);
        if a.blocks[i].slots.live == 0
            && (a.blocks[i].size > MIN_BLOCK
                || a.blocks
                    .iter()
                    .enumerate()
                    .any(|(j, b)| i != j && b.slots.live == 0))
        {
            a.blocks.swap_remove(i);
        }
    }
}

pub(super) fn stats() -> (u64, u64, u64, u64) {
    let a = lock();
    let live: u64 = a
        .blocks
        .iter()
        .map(|b| u64::from(b.slots.live.count_ones()))
        .sum();
    (
        u64::from(a.committed()) * TILE,
        live * TILE,
        CREATED.load(Relaxed),
        REUSED.load(Relaxed),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_released_range_can_be_reassigned() {
        let mut s = Slots::default();
        let (a, _) = s.take(16, 5).unwrap();
        let (b, _) = s.take(16, 6).unwrap();
        let (c, _) = s.take(16, 5).unwrap();
        assert_eq!(a | b | c, 0xffff);
        assert!(s.take(16, 1).is_none());
        s.release(b);
        assert!(s.take(16, 7).is_none());
        assert_eq!(s.take(16, 6), Some((b, true)));
        assert_eq!(s.live, 0xffff);
    }

    #[test]
    fn native_tiles_fit_small_holes_without_fragmenting_larger_runs() {
        let wide = Slots::default();
        let small = Slots { live: 0xff0f, touched: 0xffff };
        assert_eq!(best_run([(64, wide), (16, small)].into_iter(), 4), Some((1, 0xf0, true)));
        assert_eq!(best_run([(64, wide)].into_iter(), 64), Some((0, u64::MAX, false)));
        for live in 0u64..=255 {
            for n in 0..=9 {
                let mut slots = Slots { live, touched: live };
                let result = best_run([(8, slots)].into_iter(), n);
                assert_eq!(result.is_some(), slots.take(8, n).is_some());
                if let Some((_, mask, _)) = result {
                    assert_eq!(mask & (live | !255), 0);
                    assert_eq!(mask.count_ones(), n);
                    assert_eq!((mask >> mask.trailing_zeros()).trailing_ones(), n);
                }
            }
        }
    }

    #[test]
    fn full_word_and_fragmented_requests_obey_capacity() {
        let mut s = Slots::default();
        assert!(s.take(64, 0).is_none());
        assert!(s.take(64, 65).is_none());
        assert_eq!(s.take(64, 64), Some((u64::MAX, false)));
        s.release(u64::MAX);
        for _ in 0..64 {
            s.take(64, 1).unwrap();
        }
        for i in (0..64).step_by(2) {
            s.release(1 << i);
        }
        assert!(s.take(64, 2).is_none());
        s.release(1 << 63);
        assert_eq!(s.take(64, 2), Some((3 << 62, true)));
    }

    #[test]
    fn concurrent_heap_requests_cannot_overcommit_the_pool() {
        let mut a = Arena {
            blocks: Vec::new(),
            pending: 0,
        };
        for _ in 0..LIMIT / MAX_RUN {
            assert_eq!(a.plan(49), Some(MAX_RUN));
        }
        assert!(a.plan(1).is_none());
        a.pending -= MIN_BLOCK;
        assert!(a.plan(17).is_none());
        assert_eq!(a.plan(1), Some(MIN_BLOCK));
    }
}
