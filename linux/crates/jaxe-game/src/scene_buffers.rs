//! The buffers nearly every draw reads: the second part of the title's descriptor table, the shader constants at
//! the top of its two frame blocks, and its scene pools. The processor fills them and the title asks for most of
//! them as ordinary cached memory, which on the console is the card's memory too. Here it is system memory, and
//! every draw fetched them over the bus again: 1.5 ms of a 14 ms frame on an RX 9070 XT.
//!
//! So once the title has laid its buffers out, the parts of them the processor only writes are kept in card
//! memory. What lies between them (the bottom of the frame blocks, bone matrices, visibility bits) it reads back
//! while it culls, and a read of card memory costs it about a microsecond: with those there too the title ran at
//! 7 frames a second, so they stay where they are.

use std::ops::Range;

use crate::frame_rate::Patched;
use crate::resolution::{Site, matches};

/// The title stores what it lays out in its own globals. Each site is an instruction that does, so another build,
/// whose globals lie elsewhere, does not match.
const SITES: [Site; 6] = [
    Site {
        at: 0x1e864ac,
        what: "where the graphics regions start, and the descriptor table's bytes",
        bytes: &[0x48, 0x89, 0x05, 0xd5, 0x8c, 0x75, 0x05, 0x48, 0x89, 0x3d, 0xd6, 0x8c, 0x75, 0x05],
    },
    Site { at: 0xcc8539, what: "the frame buffers' copies", bytes: &[0x48, 0x8d, 0x35, 0x90, 0x5c, 0xae, 0x06] },
    Site { at: 0xcc85c8, what: "the frame buffers' sizes", bytes: &[0x48, 0x8d, 0x05, 0x91, 0x5c, 0xae, 0x06] },
    Site { at: 0xcc8635, what: "how many copies there are", bytes: &[0x48, 0x8d, 0x0d, 0x44, 0x5c, 0xae, 0x06] },
    Site {
        at: 0xcc8879,
        what: "the scene pools",
        bytes: &[
            0x48, 0x89, 0x35, 0x18, 0x5b, 0xae, 0x06, 0x4c, 0x01, 0xf0, 0x48, 0x89, 0x05, 0x06, 0x5b, 0xae, 0x06,
        ],
    },
    Site { at: 0xcc88f6, what: "all of it laid out", bytes: &[0xc6, 0x05, 0xc3, 0x58, 0xae, 0x06, 0x01] },
];

const TABLE: usize = 0x75df188;
const TABLE_BYTES: usize = 0x75df190;
const COPIES: usize = 0x77ae1d0;
const BYTES: usize = 0x77ae260;
const COUNTS: usize = 0x77ae280;
const POOLS: usize = 0x77ae390;
const POOLS_BYTES: usize = 0x77ae398;
const MADE: usize = 0x77ae1c0;

/// Of the title's six kinds of frame buffer, the one with the shader constants, and the most copies a kind has.
const BLOCKS: usize = 1;
const MOST_COPIES: usize = 3;

const MIB: usize = 1 << 20;
/// Memory moves to the card in pages of this size.
const PAGE: usize = 2 * MIB;
/// The descriptor table's two parts, 10 MiB and 1 MiB. The card reads a copy of Jaxe's own of the first 9.
const TABLE_PARTS: usize = 11 * MIB;
/// The constants grow down from the top of a block; a frame filled at most 1.9 MiB.
const CONSTANTS: usize = 3 * MIB;
/// More than the title makes of either.
const MOST: usize = 256 * MIB;

#[derive(Debug, Clone, PartialEq)]
struct Layout {
    table: usize,
    table_bytes: usize,
    blocks: Vec<usize>,
    block_bytes: usize,
    pools: usize,
    pools_bytes: usize,
}

impl Layout {
    /// What is kept on the card, or none where the title's numbers are not what this was measured with.
    fn on_card(&self) -> Option<Vec<Range<usize>>> {
        let sound = |at: usize, bytes: usize| at != 0 && at.is_multiple_of(16) && bytes != 0 && bytes <= MOST;
        if self.table_bytes != TABLE_PARTS
            || !sound(self.table, self.table_bytes)
            || !sound(self.pools, self.pools_bytes)
            || self.blocks.is_empty()
            || !self.blocks.iter().all(|&at| sound(at, self.block_bytes) && at.is_multiple_of(MIB))
            || self.block_bytes < 4 * CONSTANTS
        {
            return None;
        }
        // The table's second part shares its page with the last MiB of the first, which is not in that copy.
        let table = self.table + self.table_bytes;
        let mut ranges = vec![table - PAGE..table];
        for &at in &self.blocks {
            // A block's first MiB is only written, and shares a page with the constants of the block before.
            ranges.push(at..at + MIB);
            ranges.push(at + self.block_bytes - CONSTANTS..at + self.block_bytes);
        }
        // Around the pools lie a block the title fills once and the unused end of its memory.
        let pools = self.pools..self.pools + self.pools_bytes;
        ranges.push(pools.start / PAGE * PAGE..pools.end.next_multiple_of(PAGE));
        Some(ranges)
    }
}

/// The title's layout, once it has made it.
///
/// # Safety
/// The image at `base` stays mapped and is the build whose [`SITES`] matched.
unsafe fn layout(base: usize) -> Option<Layout> {
    // SAFETY: as the function's.
    let word = |at: usize| unsafe { ((base + at) as *const usize).read_volatile() };
    // SAFETY: as the function's.
    let half = |at: usize| unsafe { ((base + at) as *const u32).read_volatile() } as usize;
    // SAFETY: as the function's. The title sets this byte after it has written all the others.
    if unsafe { ((base + MADE) as *const u8).read_volatile() } == 0 {
        return None;
    }
    let copies = half(COUNTS + 4 * BLOCKS).min(MOST_COPIES);
    Some(Layout {
        table: word(TABLE),
        table_bytes: word(TABLE_BYTES),
        blocks: (0..copies).map(|copy| word(COPIES + 8 * (MOST_COPIES * BLOCKS + copy))).collect(),
        block_bytes: half(BYTES + 4 * BLOCKS),
        pools: word(POOLS),
        pools_bytes: word(POOLS_BYTES),
    })
}

/// Waits for the title to lay its buffers out, then has `keep_on_card` keep the ones it only writes on the card.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped.
pub unsafe fn watch(base: usize, size: usize, keep_on_card: fn(usize, usize) -> u64) -> Result<(), String> {
    for site in &SITES {
        // SAFETY: the caller's promise.
        let found = unsafe { matches(base, size, site) };
        if found != Patched::Done {
            return Err(format!("{} at title+{:#x}: {found:?}", site.what, site.at));
        }
    }
    let wait = move || {
        let layout = loop {
            // SAFETY: the caller's promise, and every site matched.
            match unsafe { layout(base) } {
                Some(layout) => break layout,
                None => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
        };
        let Some(ranges) = layout.on_card() else {
            tracing::warn!(?layout, "scene buffers: not laid out as known, they stay in system memory");
            return;
        };
        for range in &ranges {
            keep_on_card(range.start, range.len());
        }
        tracing::info!(ranges = format_args!("{ranges:x?}"), "scene buffers: kept in video memory");
    };
    std::thread::Builder::new().name("jaxe-scene-buffers".into()).spawn(wait).map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured() -> Layout {
        Layout {
            table: 0x500_0000,
            table_bytes: 0xb0_0000,
            blocks: vec![0xa50_0000, 0xb70_0000],
            block_bytes: 0x120_0000,
            pools: 0xf98_0080,
            pools_bytes: 0xb7_c180,
        }
    }

    #[test]
    fn only_what_the_processor_does_not_read_back_goes_to_the_card() {
        let ranges = measured().on_card().unwrap();
        assert_eq!(
            ranges,
            [
                0x590_0000..0x5b0_0000,
                0xa50_0000..0xa60_0000,
                0xb40_0000..0xb70_0000,
                0xb70_0000..0xb80_0000,
                0xc60_0000..0xc90_0000,
                0xf80_0000..0x1060_0000,
            ]
        );
        // The bottoms of the blocks and the bone matrices behind them, which the title reads while it culls.
        for read_back in [0xa6b_0000..0xa93_0000, 0xb84_0000..0xbab_0000, 0xc90_0000..0xd08_0000] {
            assert!(ranges.iter().all(|r| r.end <= read_back.start || read_back.end <= r.start), "{read_back:x?}");
        }
    }

    #[test]
    fn a_layout_other_than_the_measured_one_stays_in_system_memory() {
        let other = |change: fn(&mut Layout)| {
            let mut layout = measured();
            change(&mut layout);
            layout.on_card()
        };
        assert_eq!(other(|l| l.table_bytes = 0xa0_0000), None);
        assert_eq!(other(|l| l.blocks.clear()), None);
        assert_eq!(other(|l| l.blocks[1] = 0), None);
        assert_eq!(other(|l| l.block_bytes = 0x20_0000), None);
        assert_eq!(other(|l| l.pools = 0), None);
        assert_eq!(other(|l| l.pools_bytes = usize::MAX), None);
    }

    #[test]
    fn the_layout_is_read_once_the_title_has_made_it() {
        let mut image = vec![0u64; (MADE + 0x1000) / 8];
        let base = image.as_ptr() as usize;
        // SAFETY: inside `image`, which is aligned for each of them.
        let word = |at: usize, value: u64| unsafe { ((base + at) as *mut u64).write_volatile(value) };
        let half = |at: usize, value: u32| unsafe { ((base + at) as *mut u32).write_volatile(value) };
        word(TABLE, 0x500_0000);
        word(TABLE_BYTES, 0xb0_0000);
        half(COUNTS + 4, 2);
        half(BYTES + 4, 0x120_0000);
        word(COPIES + 0x18, 0xa50_0000);
        word(COPIES + 0x20, 0xb70_0000);
        word(POOLS, 0xf98_0080);
        word(POOLS_BYTES, 0xb7_c180);
        assert_eq!(unsafe { layout(base) }, None);
        image[MADE / 8] = 1;
        assert_eq!(unsafe { layout(base) }, Some(measured()));
    }
}
