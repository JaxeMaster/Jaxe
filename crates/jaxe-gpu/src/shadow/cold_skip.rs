//! Refreshes of host copies that pass over title memory nothing was noted
//! written in (`JAXE_COLD_SKIP=0` turns it off, `JAXE_COLD_SKIP=alt`
//! alternates every 20 s for an A/B in one run; on by default). Ported from
//! a community `shadow/cold_skip.rs` onto this tree's
//! single journal.
//!
//! A refresh walks every 64 KiB page of its range and compares the asking
//! the copy last took the page at with the asking that last found it
//! written ([`crate::shadow::Shadow`]'s `copy_stale`). A large copy that
//! many submissions refresh is walked whole each time, mostly to find
//! nothing.
//!
//! The journal keeps, per 2 MiB chunk ([`CHUNK_PAGES`] pages, aligned to
//! the address space), the number of its last write note
//! (`crate::watch`). A copy keeps per chunk that mark plus one, taken when
//! a walk of the copy's whole part of the chunk left every page [`fresh`].
//! While the mark is below it nothing was noted written in the chunk since,
//! and a copy's pages only get fresher otherwise (taken at a later asking,
//! or a journal entry dropped), so the chunk has no stale page and is passed
//! over in O(1).

use std::ops::Range;

/// Pages of a chunk: 2 MiB of 64 KiB pages.
pub(crate) const CHUNK_PAGES: usize = 32;

/// `JAXE_COLD_SKIP`: 0 off, 1 on (default), 2 alternating (`alt`).
pub(crate) fn mode() -> u8 {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let val = std::env::var("JAXE_COLD_SKIP").ok();
        let mode = parse_mode(val.as_deref());
        tracing::info!(
            "refreshes: {} (JAXE_COLD_SKIP)",
            match mode {
                0 => "every page looked at",
                1 => "2 MiB chunks with no write since their last look passed over",
                _ => "passing over unwritten chunks alternates on and off every 20 s",
            }
        );
        mode
    })
}

fn parse_mode(val: Option<&str>) -> u8 {
    match val.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("0" | "false" | "off" | "no") => 0,
        Some("alt") => 2,
        _ => 1,
    }
}

/// Whether a page taken at asking `taken` (0: never) holds its last write,
/// found at asking `write` (0: none).
pub(crate) fn fresh(taken: u64, write: u64) -> bool {
    taken != 0 && write <= taken
}

/// Pages `[first, last]` split at chunk boundaries.
pub(crate) fn spans(first: usize, last: usize) -> impl Iterator<Item = Range<usize>> {
    (first / CHUNK_PAGES..=last / CHUNK_PAGES)
        .map(move |chunk| (chunk * CHUNK_PAGES).max(first)..((chunk + 1) * CHUNK_PAGES).min(last + 1))
}

/// A copy's chunk record (`verified`) and the journal's marks over one walk.
pub(crate) struct Chunks<'a> {
    pages: Range<usize>,
    verified: &'a mut Vec<u64>,
    marks: &'a [(usize, u64)],
}

impl<'a> Chunks<'a> {
    /// For a copy over `pages`, its record `verified` (one entry per chunk
    /// the copy touches) and the journal's `marks` (in chunk order).
    pub(crate) fn new(verified: &'a mut Vec<u64>, pages: Range<usize>, marks: &'a [(usize, u64)]) -> Self {
        let count = pages.end.div_ceil(CHUNK_PAGES).saturating_sub(pages.start / CHUNK_PAGES);
        verified.resize(count, 0);
        Chunks { pages, verified, marks }
    }

    fn of(&self, page: usize) -> (usize, u64) {
        let chunk = page / CHUNK_PAGES;
        let mark = self.marks.binary_search_by_key(&chunk, |m| m.0).map_or(0, |i| self.marks[i].1);
        (chunk.saturating_sub(self.pages.start / CHUNK_PAGES), mark)
    }

    /// Whether every page of `span` (inside one chunk) was found fresh by a
    /// walk and nothing was noted written in the chunk since.
    pub(crate) fn unchanged(&self, span: &Range<usize>) -> bool {
        let (at, mark) = self.of(span.start);
        self.verified.get(at).is_some_and(|&v| v != 0 && mark < v)
    }

    /// `span` was walked: if it is the copy's whole part of its chunk and
    /// every page was left fresh, the chunk's mark is recorded.
    pub(crate) fn walked(&mut self, span: &Range<usize>, all_fresh: bool) {
        let chunk = span.start / CHUNK_PAGES;
        let whole = span.start <= (chunk * CHUNK_PAGES).max(self.pages.start)
            && span.end >= ((chunk + 1) * CHUNK_PAGES).min(self.pages.end);
        if all_fresh && whole {
            let (at, mark) = self.of(span.start);
            if let Some(slot) = self.verified.get_mut(at) {
                *slot = mark + 1;
            }
        }
    }
}
