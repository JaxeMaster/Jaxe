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
// Original art. Rebuild with tools/self_radio_icon.ps1 after SVG changes.
const ART: &[u8; TILE] = include_bytes!("self-radio.bc7");
const TILE_PAGES: u64 = TILE as u64 / 4096;
const HEADER: usize = 16;

struct Artwork {
    chunks: Vec<u64>,
    index: Vec<u8>,
    active: AtomicBool,
    seen: AtomicBool,
}
static UI: OnceLock<Artwork> = OnceLock::new();

// Append after the sorted stock codes, including the two off-wheel logos.
pub(super) const CODE: u64 = 0xffff_4a41_5845_0001;

pub(super) fn prepare(dir: &Path) -> bool {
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
    Artwork::build(&prefix).is_some_and(|ui| UI.set(ui).is_ok())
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
    fn build(prefix: &[u8]) -> Option<Self> {
        if prefix.len() != INDEX + HEADER + TEXTURES * 24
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
            .any(|w| u64::from_le_bytes(w.try_into().unwrap()) >= CODE)
        {
            return None;
        }
        let mut index = descriptors.to_vec();
        index[8..12].copy_from_slice(&((TEXTURES + 1) as u32).to_le_bytes());
        // Single 256x256 tiled BC7 surface, starting page in the second word.
        index.extend_from_slice(&0x0120_0310_103f_c0ffu64.to_le_bytes());
        index.extend_from_slice(&PAGES.to_le_bytes());
        index.extend_from_slice(codes);
        index.extend_from_slice(&CODE.to_le_bytes());
        Some(Self {
            chunks,
            index,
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
        let (data, pos): (&[u8], usize) = if offset >= BYTES {
            (ART, (offset - BYTES) as usize)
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
    let count = CHUNKS + 1;
    let new = unsafe { allocate(count * 8) as *mut u64 };
    if new.is_null() {
        return;
    }
    // SAFETY: new has exactly count words, and no title code has seen the old table.
    ui.extend_chunks(unsafe { std::slice::from_raw_parts_mut(new, count) });
    let old = std::mem::replace(&mut pack.chunks, new);
    pack.count = count as u32;
    pack.size += TILE as u64;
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
        assert!(Artwork::build(&bytes[..INDEX]).is_none());
        let i = INDEX + HEADER + TEXTURES * 16;
        bytes[i..i + 8].copy_from_slice(&CODE.to_le_bytes());
        assert!(Artwork::build(&bytes).is_none());
        bytes[i..i + 8].fill(0);
        bytes[HEADER + 8 * (CHUNKS - 1)] ^= 1;
        assert!(Artwork::build(&bytes).is_none());
    }

    #[test]
    fn index_preserves_stock_records_and_appends_exactly_one_tile() {
        let prefix = fixture();
        let ui = Artwork::build(&prefix).unwrap();
        let mut chunks = vec![0; CHUNKS + 1];
        ui.extend_chunks(&mut chunks);
        assert_eq!(chunks[..CHUNKS - 1], ui.chunks[..CHUNKS - 1]);
        let mut header = [0; HEADER];
        assert!(!ui.serve(INDEX as u64, &mut header));
        ui.active.store(true, Ordering::Release);
        assert!(ui.serve(INDEX as u64, &mut header));
        let count = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
        assert_eq!(count, TEXTURES + 1);
        let mut desc = vec![0; count * 16];
        let mut codes = vec![0; count * 8];
        let start = INDEX + HEADER;
        assert!(ui.serve(start as u64, &mut desc));
        assert!(ui.serve((start + desc.len()) as u64, &mut codes));
        assert_eq!(desc[..TEXTURES * 16], prefix[start..start + TEXTURES * 16]);
        assert_eq!(codes[..TEXTURES * 8], prefix[start + TEXTURES * 16..]);
        assert!(!ui.serve((start + 24 * count) as u64, &mut header));
        assert_eq!(codes[TEXTURES * 8..], CODE.to_le_bytes());
        assert_eq!(desc[TEXTURES * 16 + 8..], PAGES.to_le_bytes());
        assert_eq!(chunks[CHUNKS - 1] >> 30, PAGES);
        assert_eq!(chunks[CHUNKS] >> 30, PAGES + TILE_PAGES);
        let mut tile = vec![0; TILE];
        assert!(ui.serve(BYTES, &mut tile));
        assert_eq!(&tile[..], ART);
        let mut blended = 0usize;
        for block in tile.chunks_exact(16) {
            assert_eq!(block[0] & 127, 64); // BC7 mode 6
            let indices = u64::from_le_bytes(block[8..].try_into().unwrap()) >> 3;
            blended += (0..15)
                .filter(|i| !matches!((indices >> (i * 4)) & 15, 0 | 15))
                .count();
        }
        assert!(blended > 1000, "missing antialiased edges");
        assert!(!ui.serve(BYTES + TILE as u64, &mut header));
    }
}
