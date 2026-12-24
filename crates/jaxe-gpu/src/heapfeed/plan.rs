//! Resolve a submission's staged writes before recording D3D12 copies.
//! All sources are immutable until the submission retires. Nothing can
//! observe intermediate writes to the destination within this batch.

use std::collections::BinaryHeap;

#[derive(Default)]
pub(super) struct Plan {
    starts: Vec<(u64, usize)>,
    active: BinaryHeap<(usize, u64)>,
    pub(super) spans: Vec<Span>,
}

pub(super) struct Span {
    pub(super) index: usize,
    pub(super) at: u64,
    pub(super) len: u64,
}

impl Plan {
    /// Sweep in destination order. At each byte the newest covering
    /// announcement wins. Remove expired intervals lazily at the top.
    /// The output never spans a gap, including bytes owned by the GPU.
    pub(super) fn build(&mut self, n: usize, resolve: bool, range: impl Fn(usize) -> (u64, u64)) {
        self.starts.clear();
        self.active.clear();
        self.spans.clear();
        // Preserve original indices even when batching consumed a piece.
        // Already ordered writes need neither sorting nor an active heap.
        let mut end = 0;
        let mut ordered = true;
        for index in 0..n {
            let (at, len) = range(index);
            if len == 0 {
                continue;
            }
            if !resolve {
                self.spans.push(Span { index, at, len });
                continue;
            }
            ordered &= at >= end;
            end = at + len;
            self.starts.push((at, index));
        }
        if ordered {
            self.spans.extend(self.starts.iter().map(|&(at, index)| Span {
                index,
                at,
                len: range(index).1,
            }));
            return;
        }
        self.starts.sort_unstable_by_key(|&(at, _)| at);
        let mut next = self.starts.iter().copied().peekable();
        let mut at = 0;
        loop {
            if self.active.is_empty() {
                let Some(&(start, _)) = next.peek() else {
                    break;
                };
                at = start;
            }
            while let Some((_, i)) = next.next_if(|&(start, _)| start == at) {
                let (_, len) = range(i);
                self.active.push((i, at + len));
            }
            let Some(&(index, end)) = self.active.peek() else {
                break;
            };
            if end <= at {
                self.active.pop();
                continue;
            }
            let until = next.peek().map_or(end, |&(start, _)| end.min(start));
            if let Some(last) = self.spans.last_mut()
                && last.index == index
                && last.at + last.len == at
            {
                last.len += until - at;
            } else {
                self.spans.push(Span {
                    index,
                    at,
                    len: until - at,
                });
            }
            at = until;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_resolution_keeps_order_and_skips_consumed_pieces() {
        let mut plan = Plan::default();
        for (ranges, resolve, expected) in [
            ([(4, 8), (12, 0), (6, 2)], false, vec![(0, 4, 8), (2, 6, 2)]),
            ([(4, 8), (12, 0), (6, 2)], true, vec![(0, 4, 2), (2, 6, 2), (0, 8, 4)]),
            ([(4, 8), (12, 0), (18, 2)], true, vec![(0, 4, 8), (2, 18, 2)]),
        ] {
            plan.build(ranges.len(), resolve, |i| ranges[i]);
            let got: Vec<_> = plan.spans.iter().map(|s| (s.index, s.at, s.len)).collect();
            assert_eq!(got, expected);
        }
    }

    #[test]
    fn staged_spans_match_sequential_writes() {
        let mut plan = Plan::default();
        let mut state = 17u32;
        let mut rand = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 16) as usize
        };
        for n in (0..128).cycle().take(2048) {
            let mut reference = [None; 512];
            let mut actual = [None; 512];
            let mut copies = Vec::new();
            for index in 0..n {
                let start = rand() % 448;
                let len = rand() % 65;
                copies.push((start as u64, len as u64));
                for byte in 0..len {
                    reference[start + byte] = Some((index, byte));
                }
            }
            plan.build(n, true, |i| copies[i]);
            let mut cursor = 0;
            for span in &plan.spans {
                let (start, len) = copies[span.index];
                assert!(span.at >= cursor && span.len > 0);
                cursor = span.at + span.len;
                assert!(span.at >= start && cursor <= start + len);
                for at in span.at..cursor {
                    actual[at as usize] = Some((span.index, (at - start) as usize));
                }
            }
            assert_eq!(reference, actual);
        }
    }
}
