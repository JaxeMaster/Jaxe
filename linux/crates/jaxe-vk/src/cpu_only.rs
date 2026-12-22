//! Decisions and registry removal happen under unified memory's state lock; readers take none, and a half-written slot reads as no slot (the card is shown more, never less).

use jaxe_probe::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

const SLOTS: usize = 32;

struct Slot {
    start: AtomicUsize,
    end: AtomicUsize,
}

pub(crate) struct Registry {
    slots: [Slot; SLOTS],
    filled: AtomicUsize,
    buckets: AtomicU64,
    min_start: AtomicUsize,
    max_end: AtomicUsize,
    write: Mutex<()>,
}

const BUCKET_SHIFT: u32 = 30;

#[inline]
const fn bucket_mask(start: usize, end: usize) -> u64 {
    let raw_lo = start >> BUCKET_SHIFT;
    let raw_hi = end.saturating_sub(1) >> BUCKET_SHIFT;
    let lo = if raw_lo < 63 { raw_lo } else { 63 };
    let hi = if raw_hi < 63 { raw_hi } else { 63 };
    let width = hi - lo + 1;
    if width >= 64 {
        u64::MAX
    } else {
        ((1u64 << width) - 1) << lo
    }
}

impl Registry {
    pub(crate) const fn new() -> Registry {
        Registry {
            slots: [const {
                Slot {
                    start: AtomicUsize::new(0),
                    end: AtomicUsize::new(0),
                }
            }; SLOTS],
            filled: AtomicUsize::new(0),
            buckets: AtomicU64::new(0),
            min_start: AtomicUsize::new(usize::MAX),
            max_end: AtomicUsize::new(0),
            write: Mutex::new(()),
        }
    }

    fn refresh_summary(&self) {
        let mut buckets = 0u64;
        let mut min_start = usize::MAX;
        let mut max_end = 0usize;
        for slot in &self.slots {
            let start = slot.start.load(Ordering::Relaxed);
            if start != 0 {
                let end = slot.end.load(Ordering::Relaxed);
                buckets |= bucket_mask(start, end);
                min_start = min_start.min(start);
                max_end = max_end.max(end);
            }
        }
        self.min_start.store(min_start, Ordering::Release);
        self.max_end.store(max_end, Ordering::Release);
        self.buckets.store(buckets, Ordering::Release);
    }

    fn vacant(&self) -> Option<(usize, &Slot)> {
        let i = self.filled.load(Ordering::Relaxed).trailing_ones() as usize;
        self.slots.get(i).map(|slot| (i, slot))
    }

    #[inline]
    fn occupied(&self) -> impl Iterator<Item = &Slot> {
        let mut mask = self.filled.load(Ordering::Acquire);
        std::iter::from_fn(move || {
            if mask == 0 {
                return None;
            }
            let i = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            Some(&self.slots[i])
        })
    }

    pub(crate) fn add(&self, at: usize, len: usize) -> bool {
        let Some(end) = at.checked_add(len).filter(|_| at != 0 && len != 0) else {
            return false;
        };
        let _write = self.write.lock().unwrap_or_else(|e| e.into_inner());
        if self.touches(at, len) {
            return false;
        }
        let Some((i, slot)) = self.vacant() else {
            return false;
        };
        self.min_start.fetch_min(at, Ordering::Release);
        self.max_end.fetch_max(end, Ordering::Release);
        self.buckets.fetch_or(bucket_mask(at, end), Ordering::Release);
        slot.end.store(end, Ordering::Relaxed);
        slot.start.store(at, Ordering::Release);
        self.filled.fetch_or(1 << i, Ordering::Release);
        true
    }

    pub(crate) fn carve(&self, at: usize, len: usize) -> Vec<(usize, usize)> {
        if len == 0 || self.filled.load(Ordering::Acquire) == 0 {
            return Vec::new();
        }
        let _write = self.write.lock().unwrap_or_else(|e| e.into_inner());
        let cut_end = at.saturating_add(len);
        let mut gone = Vec::new();
        let mut keep = Vec::new();
        for (i, slot) in self.slots.iter().enumerate() {
            let start = slot.start.load(Ordering::Acquire);
            let slot_end = slot.end.load(Ordering::Relaxed);
            if start != 0 && start < cut_end && at < slot_end {
                slot.start.store(0, Ordering::Release);
                slot.end.store(0, Ordering::Relaxed);
                self.filled.fetch_and(!(1 << i), Ordering::Release);
                let ov_start = start.max(at);
                let ov_end = slot_end.min(cut_end);
                gone.push((ov_start, ov_end - ov_start));
                if start < at {
                    keep.push((start, at));
                }
                if cut_end < slot_end {
                    keep.push((cut_end, slot_end));
                }
            }
        }
        for (s, e) in keep {
            if let Some((i, slot)) = self.vacant() {
                slot.end.store(e, Ordering::Relaxed);
                slot.start.store(s, Ordering::Release);
                self.filled.fetch_or(1 << i, Ordering::Release);
            } else {
                gone.push((s, e - s));
            }
        }
        if !gone.is_empty() {
            self.refresh_summary();
        }
        gone
    }

    pub(crate) fn holds(&self, at: usize, len: usize) -> bool {
        let Some(end) = at.checked_add(len) else {
            return false;
        };
        self.occupied().any(|slot| {
            let start = slot.start.load(Ordering::Acquire);
            start != 0 && start <= at && end <= slot.end.load(Ordering::Relaxed)
        })
    }

    /// Whether `[at, at + len)` is exactly one registered range, no more and no less.
    pub(crate) fn is(&self, at: usize, len: usize) -> bool {
        let Some(end) = at.checked_add(len).filter(|_| at != 0 && len != 0) else {
            return false;
        };
        self.occupied().any(|slot| {
            slot.start.load(Ordering::Acquire) == at && slot.end.load(Ordering::Relaxed) == end
        })
    }

    /// Whether any byte of `[at, at + len)` (at least one byte) is in a registered range.
    #[inline]
    pub(crate) fn touches(&self, at: usize, len: usize) -> bool {
        let buckets = self.buckets.load(Ordering::Acquire);
        if buckets == 0 {
            return false;
        }
        let end = at.saturating_add(len.max(1));
        if at >= self.max_end.load(Ordering::Acquire)
            || end <= self.min_start.load(Ordering::Acquire)
            || (buckets & bucket_mask(at, end)) == 0
        {
            return false;
        }
        self.occupied().any(|slot| {
            let start = slot.start.load(Ordering::Acquire);
            start != 0 && start < end && at < slot.end.load(Ordering::Relaxed)
        })
    }
}

pub(crate) static REGISTRY: Registry = Registry::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CardStep {
    Reveal,
    Free,
    Queue,
    Keep,
}

pub(crate) fn card_step(cpu_only: bool, defer: bool, changed: bool) -> CardStep {
    match (cpu_only, defer, changed) {
        (true, _, _) => CardStep::Keep,
        (false, false, true) => CardStep::Reveal,
        (false, false, false) => CardStep::Free,
        (false, true, true) => CardStep::Queue,
        (false, true, false) => CardStep::Keep,
    }
}

static LEFT_OUT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

pub(crate) fn left_out(shown: bool, len: usize) {
    if !jaxe_probe::ON {
        return;
    }
    let n = LEFT_OUT[usize::from(!shown)].fetch_add(1, Ordering::Relaxed) + 1;
    let bytes = LEFT_OUT[2].fetch_add(len as u64, Ordering::Relaxed) + len as u64;
    if n.is_power_of_two() {
        tracing::info!(
            shows = LEFT_OUT[0].load(Ordering::Relaxed),
            hides = LEFT_OUT[1].load(Ordering::Relaxed),
            mb = bytes >> 20,
            "page mappings in title memory the card never reaches, left out of the card's page table"
        );
    }
}

pub fn left_out_totals() -> [u64; 3] {
    [0, 1, 2].map(|i| LEFT_OUT[i].load(Ordering::Relaxed))
}

static REACHED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn reached(what: &str, at: u64, len: u64) {
    let times = REACHED.fetch_add(1, Ordering::Relaxed) + 1;
    if times <= 32 || times.is_power_of_two() {
        tracing::error!(
            what,
            at = format_args!("{at:#x}"),
            len = format_args!("{len:#x}"),
            times,
            "the card is given an address in title memory asked for without GPU access, whose page mappings it is not shown"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CPU: usize = 0x1_4180_0000;
    const GPU: usize = 0x7_4180_0000;
    const RES: usize = 0x6_0000_0000;
    const PAGE: usize = 64 << 10;

    #[test]
    fn a_registered_reservation_holds_its_pages_and_no_other() {
        let r = Registry::new();
        assert!(!r.holds(CPU, PAGE));
        assert!(r.add(CPU, RES));
        assert!(r.holds(CPU, PAGE));
        assert!(r.holds(CPU + RES - PAGE, PAGE));
        assert!(r.holds(CPU, RES));
        assert!(!r.holds(CPU - PAGE, 2 * PAGE));
        assert!(!r.holds(CPU + RES - PAGE, 2 * PAGE));
        assert!(r.touches(CPU - PAGE, 2 * PAGE));
        // Only the whole reservation is it.
        assert!(r.is(CPU, RES));
        assert!(!r.is(CPU, RES - PAGE));
        assert!(!r.is(CPU + PAGE, RES - PAGE));
        assert!(!r.is(CPU - PAGE, RES + PAGE));
        assert!(!r.is(CPU, 0));
        // The card's twin reservation is not held.
        assert!(!r.holds(GPU, PAGE));
        assert!(!r.touches(GPU, RES));
        assert!(!r.touches(CPU + RES, PAGE));
        assert!(r.touches(CPU + RES - 1, 0));
    }

    #[test]
    fn carving_splits_sub_placeholders_and_ignores_zero_length() {
        let r = Registry::new();
        assert!(r.add(CPU, RES));
        assert!(r.add(0x1_2400_0000, 0x140_0000));
        assert!(!r.add(CPU + PAGE, PAGE), "overlap refused");
        assert_eq!(r.carve(CPU, 0), vec![]);
        assert!(r.holds(CPU, RES));
        assert_eq!(r.carve(GPU, PAGE), vec![]);
        assert_eq!(r.carve(CPU + 2 * PAGE, 3 * PAGE), vec![(CPU + 2 * PAGE, 3 * PAGE)]);
        assert!(r.holds(CPU, 2 * PAGE));
        assert!(!r.holds(CPU + 2 * PAGE, PAGE));
        assert!(!r.touches(CPU + 2 * PAGE, 3 * PAGE));
        assert!(r.holds(CPU + 5 * PAGE, RES - 5 * PAGE));
        assert!(r.holds(0x1_2400_0000, PAGE));
        assert_eq!(r.carve(CPU, RES), vec![(CPU, 2 * PAGE), (CPU + 5 * PAGE, RES - 5 * PAGE)]);
        assert_eq!(r.carve(0x1_2400_0000, 0x140_0000), vec![(0x1_2400_0000, 0x140_0000)]);
        assert_eq!(r.filled.load(Ordering::Relaxed), 0);
        assert_eq!(r.buckets.load(Ordering::Relaxed), 0);
        assert!(!r.touches(CPU, PAGE));
    }

    #[test]
    fn summary_bounds_stay_sound_across_gaps_and_high_buckets() {
        let r = Registry::new();
        let low = 0x0_8000_0000usize; // bucket 2
        let mid = 0x8_0000_0000usize; // bucket 32
        let high = 0x14_0000_0000usize; // bucket 63 (clamped)
        assert!(r.add(low, PAGE));
        assert!(r.add(mid, PAGE));
        assert!(r.add(high, PAGE));
        // Inside gap between buckets (bucket 16) is rejected without false negative on neighbors.
        assert!(!r.touches(0x4_0000_0000, PAGE));
        assert!(r.touches(low, PAGE));
        assert!(r.touches(mid, PAGE));
        assert!(r.touches(high, PAGE));
        assert!(!r.touches(high + PAGE, PAGE));
        // Carving the highest entry shrinks max_end without losing lower ranges.
        assert_eq!(r.carve(high, PAGE), vec![(high, PAGE)]);
        assert!(!r.touches(high, PAGE));
        assert!(r.touches(mid, PAGE));
        assert!(r.touches(low, PAGE));
    }

    #[test]
    fn carving_when_full_reports_evicted_split_tail() {
        let r = Registry::new();
        for k in 0..SLOTS {
            assert!(r.add(CPU + k * 10 * PAGE, 8 * PAGE));
        }
        let gone = r.carve(CPU + 2 * PAGE, 2 * PAGE);
        assert_eq!(gone, vec![(CPU + 2 * PAGE, 2 * PAGE), (CPU + 4 * PAGE, 4 * PAGE)]);
        assert!(r.holds(CPU, 2 * PAGE));
        assert!(!r.holds(CPU + 4 * PAGE, PAGE));
    }

    #[test]
    fn a_full_registry_or_an_empty_range_registers_nothing() {
        let r = Registry::new();
        for k in 0..SLOTS {
            assert!(r.add(CPU + k * RES, RES));
        }
        assert!(!r.add(CPU + SLOTS * RES, RES));
        assert!(!r.holds(CPU + SLOTS * RES, PAGE));
        assert!(!Registry::new().add(CPU, 0));
        assert!(!Registry::new().add(0, PAGE));
        assert!(!Registry::new().add(usize::MAX, PAGE));
    }

    #[test]
    fn a_page_copy_from_cpu_only_memory_to_the_cards_twin_still_reveals_its_destination() {
        let r = Registry::new();
        assert!(r.add(CPU, RES));
        let (source, destination) = (CPU + 7 * PAGE, GPU + 7 * PAGE);
        assert!(r.holds(source, PAGE));
        assert_eq!(card_step(r.holds(destination, PAGE), true, true), CardStep::Queue);
        assert_eq!(card_step(r.holds(destination, PAGE), false, true), CardStep::Reveal);
    }
}
