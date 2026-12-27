//! An in-memory extension of the wheel's UI texture archive. Never replace
//! a stock texture. The title still loads every ordinary page from disk.
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

const BYTES: u64 = 0x325f_7100;
const PAGES: u64 = 0x52e74;
const CHUNKS: usize = 11912; // includes the end marker
const INDEX: usize = 0x17500;
const TEXTURES: usize = 10013;
const TILE: usize = 65536;
const TILE_PAGES: u64 = TILE as u64 / 4096;
const HEADER: usize = 16;

struct Artwork {
    chunks: Vec<u64>,
    index: Vec<u8>,
    tiles: Vec<u8>,
    active: AtomicBool,
    seen: AtomicBool,
}
static UI: OnceLock<Artwork> = OnceLock::new();

// Append after the sorted stock codes, including the two off-wheel logos.
pub(super) fn code(i: usize) -> u64 {
    0xffff_4a41_5845_0001 + i as u64
}

pub(super) fn prepare(dir: &Path, count: usize) -> bool {
    let path = dir.join("data/ttdb/ui/ttdb_ui.ttpf");
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    if file.metadata().map_or(true, |m| m.len() != BYTES) {
        return false;
    }
    let mut prefix = vec![0; INDEX + HEADER + TEXTURES * 24];
    if file.read_exact(&mut prefix).is_err() {
        return false;
    }
    Artwork::build(&prefix, count).is_some_and(|ui| UI.set(ui).is_ok())
}

pub(crate) fn matches(name: &str, file: &std::fs::File) -> bool {
    UI.get().is_some()
        && name
            .rsplit(['/', '\\'])
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("ttdb_ui.ttpf"))
        && file.metadata().is_ok_and(|m| m.len() == BYTES)
}

impl Artwork {
    fn build(prefix: &[u8], count: usize) -> Option<Self> {
        if !(1..=super::MAX_STATIONS).contains(&count)
            || prefix.len() != INDEX + HEADER + TEXTURES * 24
            || &prefix[..4] != b"RDS5"
            || prefix[4..8] != (CHUNKS as u32).to_le_bytes()
            || prefix[8..13] != (PAGES << 12).to_le_bytes()[..5]
            || &prefix[INDEX..INDEX + 4] != b"ETPF"
            || prefix[INDEX + 4..INDEX + 8] != 634u32.to_le_bytes()
            || prefix[INDEX + 8..INDEX + 12] != (TEXTURES as u32).to_le_bytes()
        {
            return None;
        }
        let chunks: Vec<_> = prefix[HEADER..HEADER + CHUNKS * 8]
            .chunks_exact(8)
            .map(|w| u64::from_le_bytes(w.try_into().unwrap()))
            .collect();
        let end = chunks[CHUNKS - 1];
        if chunks[0] != (INDEX >> 8) as u64
            || (end & 0x3ff_ffff) << 8 != BYTES
            || end >> 30 & 0x3f_ffff != PAGES
        {
            return None;
        }
        let (descriptors, codes) = prefix[INDEX..].split_at(HEADER + TEXTURES * 16);
        if codes
            .chunks_exact(8)
            .any(|w| u64::from_le_bytes(w.try_into().unwrap()) >= code(0))
        {
            return None;
        }
        let mut index = descriptors.to_vec();
        index[8..12].copy_from_slice(&((TEXTURES + count) as u32).to_le_bytes());
        let mut tiles = vec![0; TILE * count];
        for (i, dst) in tiles.chunks_exact_mut(TILE).enumerate() {
            // Single 256x256 tiled BC7 surface, starting page in the second word.
            index.extend_from_slice(&0x0120_0310_103f_c0ffu64.to_le_bytes());
            index.extend_from_slice(&(PAGES + i as u64 * TILE_PAGES).to_le_bytes());
            draw(i, dst);
        }
        index.extend_from_slice(codes);
        for i in 0..count {
            index.extend_from_slice(&code(i).to_le_bytes());
        }
        Some(Self {
            chunks,
            index,
            tiles,
            active: AtomicBool::new(false),
            seen: AtomicBool::new(false),
        })
    }

    fn extend_chunks(&self, out: &mut [u64]) {
        // The next offset determines the preceding compressed length. Start
        // exactly at the old end, with no compression or padding on new pages.
        out[..CHUNKS - 1].copy_from_slice(&self.chunks[..CHUNKS - 1]);
        for (i, word) in out[CHUNKS - 1..].iter_mut().enumerate() {
            let page = PAGES + i as u64 * TILE_PAGES;
            let position = BYTES + i as u64 * TILE as u64;
            *word = (page << 30) | (position >> 8);
        }
    }

    fn serve(&self, offset: u64, out: &mut [u8]) -> bool {
        if !self.active.load(Ordering::Acquire) {
            return false;
        }
        let (data, pos) = if offset >= BYTES {
            (&self.tiles, (offset - BYTES) as usize)
        } else if offset >= INDEX as u64 {
            (&self.index, offset as usize - INDEX)
        } else {
            return false;
        };
        let Some(bytes) = data.get(pos..pos.saturating_add(out.len())) else {
            return false;
        };
        out.copy_from_slice(bytes);
        if offset >= BYTES && !self.seen.swap(true, Ordering::Relaxed) {
            tracing::info!("local radio: wheel requested a local logo");
        }
        true
    }
}

// The opener is the sole owner until it returns. Use its own allocator and
// leave the new chunk table with the pack for its normal destructor.
#[repr(C)]
struct Pack {
    file: usize,
    size: u64,
    reserved: [usize; 2],
    chunks: *mut u64,
    count: u32,
}

pub(super) unsafe fn extend(
    pack: usize,
    allocate: unsafe extern "system" fn(usize) -> usize,
    release: unsafe extern "system" fn(usize),
) {
    let Some(ui) = UI.get() else { return };
    // SAFETY: the checked opener returns a private, initialized pack.
    let Some(pack) = (unsafe { (pack as *mut Pack).as_mut() }) else {
        return;
    };
    if pack.size != PAGES << 12 || pack.count as usize != CHUNKS || pack.chunks.is_null() {
        return;
    }
    // SAFETY: compare every entry of the title-owned table before replacing it.
    if unsafe { std::slice::from_raw_parts(pack.chunks, CHUNKS) } != ui.chunks {
        return;
    }
    let count = CHUNKS + ui.tiles.len() / TILE;
    let new = unsafe { allocate(count * 8) as *mut u64 };
    if new.is_null() {
        return;
    }
    // SAFETY: new has exactly count words, and no title code has seen the old table.
    ui.extend_chunks(unsafe { std::slice::from_raw_parts_mut(new, count) });
    let old = std::mem::replace(&mut pack.chunks, new);
    pack.count = count as u32;
    pack.size += ui.tiles.len() as u64;
    unsafe { release(old as usize) };
    ui.active.store(true, Ordering::Release);
    tracing::info!(
        tiles = count - CHUNKS,
        "local radio: wheel artwork registered"
    );
}

pub(crate) fn read(offset: u64, out: &mut [u8]) -> bool {
    UI.get().is_some_and(|ui| ui.serve(offset, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        let mut bytes = vec![0x31; INDEX + HEADER + TEXTURES * 24];
        bytes[..4].copy_from_slice(b"RDS5");
        bytes[4..8].copy_from_slice(&(CHUNKS as u32).to_le_bytes());
        bytes[8..16].copy_from_slice(&(PAGES << 12).to_le_bytes());
        bytes[16..24].copy_from_slice(&((INDEX >> 8) as u64).to_le_bytes());
        let end = HEADER + (CHUNKS - 1) * 8;
        bytes[end..end + 8]
            .copy_from_slice(&((PAGES << 30) | (BYTES >> 8) | (1 << 26)).to_le_bytes());
        bytes[INDEX..INDEX + 4].copy_from_slice(b"ETPF");
        bytes[INDEX + 4..INDEX + 8].copy_from_slice(&634u32.to_le_bytes());
        bytes[INDEX + 8..INDEX + 12].copy_from_slice(&(TEXTURES as u32).to_le_bytes());
        bytes
    }

    #[test]
    fn invalid_or_conflicting_archive_cannot_publish_new_textures() {
        let mut bytes = fixture();
        assert!(Artwork::build(&bytes, 7).is_none());
        assert!(Artwork::build(&bytes[..INDEX], 1).is_none());
        let i = INDEX + HEADER + TEXTURES * 16;
        bytes[i..i + 8].copy_from_slice(&code(0).to_le_bytes());
        assert!(Artwork::build(&bytes, 1).is_none());
        bytes[i..i + 8].fill(0);
        bytes[HEADER + 8 * (CHUNKS - 1)] ^= 1;
        assert!(Artwork::build(&bytes, 1).is_none());
    }

    #[test]
    fn index_preserves_stock_records_and_routes_each_extra_page_to_its_own_tile() {
        let prefix = fixture();
        for n in 1..=super::super::MAX_STATIONS {
            let ui = Artwork::build(&prefix, n).unwrap();
            let mut chunks = vec![0; CHUNKS + n];
            ui.extend_chunks(&mut chunks);
            assert_eq!(chunks[..CHUNKS - 1], ui.chunks[..CHUNKS - 1]);
            let mut header = [0; HEADER];
            assert!(!ui.serve(INDEX as u64, &mut header));
            ui.active.store(true, Ordering::Release);
            assert!(ui.serve(INDEX as u64, &mut header));
            let count = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
            assert_eq!(count, TEXTURES + n);
            let mut desc = vec![0; count * 16];
            let mut codes = vec![0; count * 8];
            let start = INDEX + HEADER;
            assert!(ui.serve(start as u64, &mut desc));
            assert!(ui.serve((start + desc.len()) as u64, &mut codes));
            assert_eq!(desc[..TEXTURES * 16], prefix[start..start + TEXTURES * 16]);
            assert_eq!(codes[..TEXTURES * 8], prefix[start + TEXTURES * 16..]);
            assert!(!ui.serve((start + 24 * count) as u64, &mut header));
            let mut tiles = Vec::new();
            for i in 0..n {
                let id = (TEXTURES + i) * 8;
                assert_eq!(codes[id..id + 8], code(i).to_le_bytes());
                let page = chunks[CHUNKS - 1 + i] >> 30;
                assert_eq!(desc[2 * id + 8..2 * id + 16], page.to_le_bytes());
                let address = (chunks[CHUNKS - 1 + i] & 0x3ff_ffff) << 8;
                assert_eq!(address, BYTES + (i * TILE) as u64);
                let mut tile = vec![0; TILE];
                assert!(ui.serve(address, &mut tile));
                assert!(!tiles.contains(&tile));
                assert!(tile.chunks_exact(16).all(|b| b[0] & 127 == 64));
                tiles.push(tile);
            }
            assert!(!ui.serve(BYTES + (n * TILE) as u64, &mut header));
        }
    }
}

// One opaque, solid-color BC7 mode 6 block per cell. Both endpoints
// are identical, so all indices (including the anchor) are zero.
fn solid(rgb: u32) -> [u8; 16] {
    let mut bits = (1u128 << 6) | (3u128 << 63);
    for (i, c) in [rgb >> 16, rgb >> 8, rgb, 255].into_iter().enumerate() {
        let v = u128::from((c & 255) >> 1);
        bits |= (v | (v << 7)) << (7 + 14 * i);
    }
    bits.to_le_bytes()
}

fn draw(i: usize, dst: &mut [u8]) {
    const BRAND: [[u8; 7]; 4] = [
        [7, 2, 2, 2, 2, 18, 12],
        [14, 17, 17, 31, 17, 17, 17],
        [17, 17, 10, 4, 10, 17, 17],
        [31, 16, 16, 30, 16, 16, 31],
    ];
    const DIGITS: [[u8; 7]; 7] = [
        [14, 17, 17, 17, 17, 17, 14],
        [4, 12, 4, 4, 4, 4, 14],
        [14, 17, 1, 2, 4, 8, 31],
        [30, 1, 1, 14, 1, 1, 30],
        [2, 6, 10, 18, 31, 2, 2],
        [31, 16, 16, 30, 1, 1, 30],
        [14, 16, 16, 30, 17, 17, 14],
    ];
    let accent = solid([0x49f5c9, 0xff7849, 0xfad94d, 0x82baff, 0xff89bd, 0xbda2ff][i]);
    let dark = solid(0x151327);
    let white = solid(0xfff9ed);
    let mut cells = [[dark; 64]; 64];
    let mut letters = |text: &[[u8; 7]], top: usize, scale: usize, ink| {
        let left = (64 - (text.len() * 6 - 1) * scale) / 2;
        for (n, glyph) in text.iter().enumerate() {
            for (row, mask) in glyph.iter().enumerate() {
                for col in 0..5 {
                    if mask & (16 >> col) != 0 {
                        let x = left + (n * 6 + col) * scale;
                        let y = top + row * scale;
                        for line in &mut cells[y..y + scale] {
                            line[x..x + scale].fill(ink);
                        }
                    }
                }
            }
        }
    };
    letters(&BRAND, 7, 2, white);
    letters(&[DIGITS[0], DIGITS[i + 1]], 26, 4, accent);
    cells[..2].fill([accent; 64]);
    cells[59..].fill([accent; 64]);
    for (y, line) in cells.iter().enumerate() {
        for (x, block) in line.iter().enumerate() {
            // 16x16-block macrotiles with interleaved local address bits.
            let slot = (y / 16 * 4 + x / 16) * 256
                + (y & 3)
                + ((x & 3) << 2)
                + ((y & 4) << 2)
                + ((x & 4) << 3)
                + ((y & 8) << 3)
                + ((x & 8) << 4);
            dst[slot * 16..slot * 16 + 16].copy_from_slice(block);
        }
    }
}
