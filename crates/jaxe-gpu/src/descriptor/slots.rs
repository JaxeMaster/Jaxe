//! Next-fit dynamic descriptors. One set bit per free slot, and a summary
//! bit per nonempty word. Both levels are protected by the heap's lock.

const WORD: usize = u64::BITS as usize;

pub(super) struct Slots {
    free: Vec<u64>,
    available: Vec<u64>,
    cursor: usize,
    reserved: usize,
    len: usize,
}

/// Bits in [start, end) belonging to the word at base.
fn mask(base: usize, start: usize, end: usize) -> u64 {
    (u64::MAX << start.saturating_sub(base)) & (u64::MAX >> (base + WORD).saturating_sub(end))
}

impl Slots {
    pub(super) fn new(len: u32, reserved: u32) -> Self {
        let len = len as usize;
        let reserved = (reserved as usize).min(len);
        let words = len.div_ceil(WORD);
        let mut slots = Self {
            free: vec![0; words],
            available: vec![0; words.div_ceil(WORD)],
            cursor: reserved,
            reserved,
            len,
        };
        if reserved < len {
            for word in reserved / WORD..words {
                slots.update(word, mask(word * WORD, reserved, len));
            }
        }
        slots
    }

    #[inline]
    fn update(&mut self, word: usize, bits: u64) {
        let old = std::mem::replace(&mut self.free[word], bits);
        if (old == 0) != (bits == 0) {
            self.available[word / WORD] ^= 1 << (word % WORD);
        }
    }

    pub(super) fn take(&mut self, count: usize) -> Option<usize> {
        if count == 0 || count > self.len - self.reserved {
            return None;
        }
        // Most lists ask for the next single slot or a small table.
        let word = self.cursor / WORD;
        let offset = self.cursor % WORD;
        if count <= WORD - offset {
            let bits = (u64::MAX >> (WORD - count)) << offset;
            if self.free[word] & bits == bits {
                let first = self.cursor;
                let end = first + count;
                self.update(word, self.free[word] & !bits);
                self.cursor = if end == self.len { self.reserved } else { end };
                return Some(first);
            }
        }
        // Search all possible starts once. A range may straddle the cursor,
        // but must always fit before the physical end of the heap.
        let first = self.find(self.cursor, self.len, count).or_else(|| {
            self.find(
                self.reserved,
                (self.cursor + count - 1).min(self.len),
                count,
            )
        })?;
        let end = first + count;
        for word in first / WORD..end.div_ceil(WORD) {
            self.update(word, self.free[word] & !mask(word * WORD, first, end));
        }
        self.cursor = if end == self.len { self.reserved } else { end };
        Some(first)
    }

    fn find(&self, start: usize, end: usize, count: usize) -> Option<usize> {
        if start + count > end {
            return None;
        }
        let mut carry = 0;
        let mut previous = start / WORD;
        for group in start / (WORD * WORD)..end.div_ceil(WORD * WORD) {
            let mut candidates =
                self.available[group] & mask(group * WORD, start / WORD, end.div_ceil(WORD));
            while candidates != 0 {
                let word = group * WORD + candidates.trailing_zeros() as usize;
                candidates &= candidates - 1;
                let base = word * WORD;
                let free = self.free[word] & mask(base, start, end);
                if word != previous + 1 {
                    carry = 0;
                }
                previous = word;
                let prefix = free.trailing_ones() as usize;
                if carry + prefix >= count {
                    return Some(base - carry);
                }
                if free == u64::MAX {
                    carry += WORD;
                    continue;
                }
                if count < WORD && free.count_ones() as usize >= count {
                    // After each intersection a set bit marks the start of a
                    // run of twice the length (or the final shorter step).
                    let mut starts = free;
                    let mut width = 1;
                    while width < count && starts != 0 {
                        let shift = width.min(count - width);
                        starts &= starts >> shift;
                        width += shift;
                    }
                    if starts != 0 {
                        return Some(base + starts.trailing_zeros() as usize);
                    }
                }
                carry = free.leading_ones() as usize;
            }
        }
        None
    }

    /// Retire each allocated slot once, before making its bit available.
    pub(super) fn release(&mut self, first: u32, count: u32, mut retire: impl FnMut(usize)) -> u32 {
        let start = (first as usize).max(self.reserved);
        let end = (first.saturating_add(count) as usize).min(self.len);
        if start >= end {
            return 0;
        }
        if end == start + 1 {
            let word = start / WORD;
            let bit = 1 << (start % WORD);
            if self.free[word] & bit != 0 {
                return 0;
            }
            retire(start);
            self.update(word, self.free[word] | bit);
            return 1;
        }
        let mut released = 0;
        for word in start / WORD..end.div_ceil(WORD) {
            let base = word * WORD;
            let bits = mask(base, start, end);
            let mut live = bits & !self.free[word];
            released += live.count_ones();
            while live != 0 {
                retire(base + live.trailing_zeros() as usize);
                live &= live - 1;
            }
            self.update(word, self.free[word] | bits);
        }
        released
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_table_straddling_cursor_but_never_wraps_at_heap_end() {
        for n in [16, 1024] {
            let mut slots = Slots::new(131072, 1);
            assert_eq!(slots.take(131071), Some(1));
            slots.release(1, n, |_| {});
            assert_eq!(slots.take(n as usize / 2), Some(1));
            slots.release(1, n / 2, |_| {});
            assert_eq!(slots.take(n as usize), Some(1));
            slots.release(1, n / 2, |_| {});
            slots.release(131072 - n / 2, n / 2, |_| {});
            assert_eq!(slots.take(n as usize), None);
        }
    }

    #[test]
    fn overlapping_releases_keep_reservations_and_retire_once() {
        let mut slots = Slots::new(70, 3);
        assert_eq!(slots.take(67), Some(3));
        let mut retired = Vec::new();
        assert_eq!(slots.release(0, 65, |i| retired.push(i)), 62);
        assert_eq!(slots.release(62, u32::MAX, |i| retired.push(i)), 5);
        assert_eq!(retired, (3..70).collect::<Vec<_>>());
        assert_eq!(slots.take(68), None);
        assert_eq!(slots.take(67), Some(3));
        assert_eq!(slots.take(1), None);
    }

    #[test]
    fn next_fit_matches_linear_search() {
        let mut seed = 1217u64;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 32) as usize % n
        };
        for len in [0, 1, 63, 64, 65, 192, 4097, 8195] {
            let reserved = 3.min(len);
            let mut slots = Slots::new(len as u32, 3);
            let mut used = vec![false; len];
            let mut cursor = reserved;
            for _ in 0..2000 {
                let count = [1, 2, 3, 16, 32, 63, 64, 65, 77, 128, 257][random(11)];
                if random(3) == 0 {
                    let start = random(len + 1);
                    let end = (start + count).min(len);
                    let released = slots.release(start as u32, count as u32, |i| {
                        assert!(i >= reserved && i >= start && i < end && used[i]);
                        used[i] = false;
                    });
                    assert!(released <= count as u32);
                    assert!(used[start..end].iter().all(|v| !v));
                } else {
                    let found = (cursor..len)
                        .chain(reserved..cursor)
                        .find(|&at| at + count <= len && !used[at..at + count].contains(&true));
                    assert_eq!(
                        slots.take(count),
                        found,
                        "len={len} count={count} cursor={cursor}"
                    );
                    if let Some(at) = found {
                        used[at..at + count].fill(true);
                        cursor = if at + count == len {
                            reserved
                        } else {
                            at + count
                        };
                    }
                }
            }
        }
    }
}
