//! The title's own bytes (ABI v1.6 `detours_more.original_bytes`): read from its executable and
//! laid out and relocated as the loader mapped them, so a jump, a detour chain or a patch written
//! over them since changes nothing. The file is opened at the first call; plain play pays nothing.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use jaxe_pe::{ImageInfo, layout};

/// `IMAGE_OPTIONAL_HEADER64::SizeOfHeaders` (u32).
const OPT_SIZE_OF_HEADERS: usize = 60;
/// `IMAGE_FILE_HEADER::TimeDateStamp` (u32).
const FILE_HEADER_TIME_DATE_STAMP: usize = 4;
/// What is read of the file to find its headers' fields.
const HEADER_PROBE: usize = 4096;
/// `IMAGE_REL_BASED_DIR64`: the only kind the loader applies.
const DIR64: u16 = 10;
/// A DIR64 field's length.
const FIELD: usize = 8;

/// Where the title was mapped, and from which file.
struct Title {
    path: PathBuf,
    base: usize,
    size: usize,
    timestamp: u32,
    preferred: u64,
    sections: Vec<Section>,
}

static TITLE: OnceLock<Title> = OnceLock::new();
static IMAGE: OnceLock<Option<Image>> = OnceLock::new();

/// Notes the title's executable, mapped at `base` as `info` describes it. Once, at load.
pub(super) fn set_title(path: &Path, base: usize, info: &ImageInfo) {
    let _ = TITLE.set(Title {
        path: path.to_owned(),
        base,
        size: info.size_of_image as usize,
        timestamp: info.timestamp,
        preferred: info.image_base,
        sections: info.sections.iter().map(Section::of).collect(),
    });
}

/// A section as the loader copies it: `len` bytes from `file_offset` to `rva`; the rest of its
/// pages stay zero.
#[derive(Clone, Copy, Debug)]
struct Section {
    rva: usize,
    len: usize,
    file_offset: u64,
}

impl Section {
    fn of(s: &jaxe_pe::SectionInfo) -> Self {
        // As `map_image_at_base`: the raw data, never past the virtual size.
        Self { rva: s.rva as usize, len: s.file_size.min(s.virtual_size) as usize, file_offset: u64::from(s.file_offset) }
    }
}

/// The title's executable, opened, with what lays its bytes out as mapped.
struct Image {
    file: File,
    base: usize,
    size: usize,
    header_size: usize,
    sections: Vec<Section>,
    /// What the loader added to every DIR64 field: the mapped base less the preferred one.
    delta: u64,
    /// The RVA of every DIR64 field, ascending.
    fields: Vec<u32>,
}

impl Image {
    /// `None` when the file cannot be read or is not the image that was mapped.
    fn open(title: &Title) -> Option<Image> {
        let file = File::open(&title.path)
            .inspect_err(|why| tracing::warn!(path = %title.path.display(), %why, "mods: the title's executable cannot be read for its own bytes"))
            .ok()?;
        let length = file.metadata().ok()?.len();
        let mut headers = vec![0; HEADER_PROBE.min(length as usize)];
        file.read_exact_at(&mut headers, 0).ok()?;
        let stamp = layout::file_header_offset(&headers)?.checked_add(FILE_HEADER_TIME_DATE_STAMP)?;
        if layout::read_u32(&headers, stamp)? != title.timestamp {
            tracing::warn!(path = %title.path.display(), "mods: the title's executable changed since it was mapped; its own bytes are not answered");
            return None;
        }
        let opt = layout::optional_header_offset(&headers)?;
        let header_size = layout::read_u32(&headers, opt.checked_add(OPT_SIZE_OF_HEADERS)?)? as usize;
        let mut image = Image {
            file,
            base: title.base,
            size: title.size,
            header_size,
            sections: title.sections.clone(),
            delta: (title.base as u64).wrapping_sub(title.preferred),
            fields: Vec::new(),
        };
        if image.delta != 0
            && let Some(at) = layout::data_directory_offset(&headers, layout::dir::BASERELOC)
        {
            let rva = layout::read_u32(&headers, at)? as usize;
            let len = layout::read_u32(&headers, at + 4)? as usize;
            if rva != 0 && len != 0 && rva.checked_add(len)? <= image.size {
                // The loader reads the blocks from the mapped image, so they are laid out as it is.
                let mut blocks = vec![0; len];
                image.lay_out(rva, &mut blocks).ok()?;
                image.fields = dir64_fields(&blocks);
            }
        }
        Some(image)
    }

    /// Fills `out` with the image's bytes from `rva` on, as mapped before relocation: headers and
    /// sections from the file, every other byte zero.
    fn lay_out(&self, rva: usize, out: &mut [u8]) -> std::io::Result<()> {
        out.fill(0);
        let end = rva + out.len();
        let header = Section { rva: 0, len: self.header_size, file_offset: 0 };
        for s in std::iter::once(&header).chain(&self.sections) {
            let (from, to) = (rva.max(s.rva), end.min(s.rva + s.len));
            if from < to {
                self.file.read_exact_at(&mut out[from - rva..to - rva], s.file_offset + (from - s.rva) as u64)?;
            }
        }
        Ok(())
    }

    /// The bytes at `addr..addr + out.len()` as mapped and relocated; false outside the image.
    fn read(&self, addr: usize, out: &mut [u8]) -> bool {
        let Some(rva) = addr.checked_sub(self.base) else {
            return false;
        };
        if out.is_empty() || rva.checked_add(out.len()).is_none_or(|end| end > self.size) {
            return false;
        }
        // Wide enough to hold whole every field that overlaps the asked range.
        let low = rva.saturating_sub(FIELD - 1);
        let high = (rva + out.len() + FIELD - 1).min(self.size);
        let mut window = vec![0; high - low];
        if let Err(why) = self.lay_out(low, &mut window) {
            tracing::warn!(%why, "mods: the title's executable could not be read for its own bytes");
            return false;
        }
        if self.delta != 0 {
            let first = self.fields.partition_point(|&f| (f as usize) < low);
            for &field in self.fields[first..].iter().take_while(|&&f| f as usize + FIELD <= high) {
                let at = field as usize - low;
                let value = u64::from_le_bytes(window[at..at + FIELD].try_into().expect("a field's 8 bytes"));
                window[at..at + FIELD].copy_from_slice(&value.wrapping_add(self.delta).to_le_bytes());
            }
        }
        out.copy_from_slice(&window[rva - low..rva - low + out.len()]);
        true
    }
}

/// The RVA of every DIR64 field the base-relocation blocks name, ascending, walked as the loader
/// walks them.
fn dir64_fields(blocks: &[u8]) -> Vec<u32> {
    let mut fields = Vec::new();
    let mut at = 0;
    while at + 8 <= blocks.len() {
        let page = u32::from_le_bytes(blocks[at..at + 4].try_into().expect("4 bytes"));
        let size = u32::from_le_bytes(blocks[at + 4..at + 8].try_into().expect("4 bytes")) as usize;
        at += 8;
        if size < 8 {
            break;
        }
        let count = (size - 8) / 2;
        for &entry in blocks[at..].as_chunks::<2>().0.iter().take(count) {
            let entry = u16::from_le_bytes(entry);
            if entry >> 12 == DIR64 {
                fields.push(page.wrapping_add(u32::from(entry & 0xFFF)));
            }
        }
        at += count * 2;
    }
    fields.sort_unstable();
    fields
}

/// The title's own bytes at `addr`, into `out`; false outside its image or without its file.
pub(super) fn read(addr: usize, out: &mut [u8]) -> bool {
    IMAGE
        .get_or_init(|| TITLE.get().and_then(Image::open))
        .as_ref()
        .is_some_and(|image| image.read(addr, out))
}

pub(super) unsafe extern "C" fn original_bytes_ffi(ctx: usize, target: usize, out: *mut u8, len: usize) -> bool {
    // SAFETY: `ctx` is the mod's own context, as the host gave it.
    if unsafe { super::mod_ctx(ctx) }.is_none() || out.is_null() || len == 0 || len > isize::MAX as usize {
        return false;
    }
    // Inside the image before any buffer is made, so no `len` can ask for more than its size.
    let inside = TITLE.get().is_some_and(|title| {
        target.checked_sub(title.base).and_then(|rva| rva.checked_add(len)).is_some_and(|end| end <= title.size)
    });
    if !inside {
        return false;
    }
    let mut own = vec![0; len];
    if !read(target, &mut own) {
        return false;
    }
    // SAFETY: the mod lends `len` writable bytes at `out` for the call.
    unsafe { std::ptr::copy_nonoverlapping(own.as_ptr(), out, len) };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREFERRED: u64 = 0x1_4000_0000;
    const STAMP: u32 = 0x6512_3456;

    /// An executable: 0x200 bytes of headers ("MZ", a file header stamped `stamp`, an optional
    /// header with 0x200 bytes of headers and its relocations at 0x240), then the raw data of
    /// three sections, A (0x80.., 0x10 of 0x20 bytes backed), B (0x90.., 0x20 bytes) and the
    /// relocations: one block naming a DIR64 field at 0x220 and padding.
    fn executable(stamp: u32) -> Vec<u8> {
        let mut file = vec![0u8; 0x240];
        file[..2].copy_from_slice(b"MZ");
        file[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        let fh = 0x44;
        file[fh + 4..fh + 8].copy_from_slice(&stamp.to_le_bytes());
        let opt = 0x58;
        file[opt + 60..opt + 64].copy_from_slice(&0x200u32.to_le_bytes());
        file[opt + 108..opt + 112].copy_from_slice(&6u32.to_le_bytes());
        let reloc = opt + 112 + 5 * 8;
        file[reloc..reloc + 4].copy_from_slice(&0x240u32.to_le_bytes());
        file[reloc + 4..reloc + 8].copy_from_slice(&12u32.to_le_bytes());
        for (k, byte) in file[0x200..0x230].iter_mut().enumerate() {
            *byte = 0x80 + k as u8;
        }
        file[0x230..0x23C].copy_from_slice(&[0x00, 0x02, 0, 0, 12, 0, 0, 0, 0x20, 0xA0, 0, 0]);
        file
    }

    fn title(path: &Path, base: usize) -> Title {
        let section = |rva, virtual_size, file_offset, file_size| Section::of(&jaxe_pe::SectionInfo {
            name: String::new(),
            rva,
            virtual_size,
            file_offset,
            file_size,
            characteristics: 0,
        });
        Title {
            path: path.to_owned(),
            base,
            size: 0x250,
            timestamp: STAMP,
            preferred: PREFERRED,
            sections: vec![section(0x200, 0x20, 0x200, 0x10), section(0x220, 0x20, 0x210, 0x20), section(0x240, 0x10, 0x230, 0x10)],
        }
    }

    #[test]
    fn own_bytes_are_the_files_laid_out_and_relocated_as_mapped() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("title.exe");
        std::fs::write(&path, executable(STAMP)).unwrap();
        // Mapped 0x70 above its preferred base: the field at 0x220 (90 91 .. 97) carries into its
        // second byte.
        let base = PREFERRED as usize + 0x70;
        let image = Image::open(&title(&path, base)).expect("opens");
        let cases: [(&str, usize, usize, Option<&[u8]>); 7] = [
            ("headers", 0, 2, Some(&[0x4D, 0x5A])),
            ("past a section's raw data", 0x20E, 4, Some(&[0x8E, 0x8F, 0, 0])),
            ("into a relocated field", 0x21F, 3, Some(&[0, 0x00, 0x92])),
            ("out of a relocated field", 0x226, 4, Some(&[0x96, 0x97, 0x98, 0x99])),
            ("the image's last byte", 0x24F, 1, Some(&[0])),
            ("past the image", 0x24E, 4, None),
            ("nothing", 0x10, 0, None),
        ];
        for (name, rva, len, want) in cases {
            let mut out = vec![0xEE; len];
            let read = image.read(base + rva, &mut out);
            assert_eq!(read.then_some(out.as_slice()), want, "{name}");
        }
        assert!(!image.read(base - 1, &mut [0]), "below the image");

        let at_preferred = Image::open(&title(&path, PREFERRED as usize)).expect("opens");
        let mut out = [0; 2];
        assert!(at_preferred.read(PREFERRED as usize + 0x220, &mut out));
        assert_eq!(out, [0x90, 0x91], "not moved, not relocated");
    }

    #[test]
    fn an_executable_that_is_not_the_mapped_one_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("title.exe");
        std::fs::write(&path, executable(STAMP + 1)).unwrap();
        assert!(Image::open(&title(&path, PREFERRED as usize)).is_none());
        assert!(Image::open(&title(&folder.path().join("gone.exe"), PREFERRED as usize)).is_none());
    }

    #[test]
    fn dir64_fields_are_every_blocks_dir64_entries_in_order() {
        let block = |page: u32, entries: &[u16]| {
            let mut b = page.to_le_bytes().to_vec();
            b.extend((8 + 2 * entries.len() as u32).to_le_bytes());
            b.extend(entries.iter().flat_map(|e| e.to_le_bytes()));
            b
        };
        let cases: [(&str, Vec<u8>, Vec<u32>); 4] = [
            ("padding is skipped", block(0x1000, &[0xA010, 0x0000]), vec![0x1010]),
            ("HIGHLOW is not applied", block(0x2000, &[0x3004, 0xAFF8]), vec![0x2FF8]),
            ("blocks out of order", [block(0x3000, &[0xA000]), block(0x1000, &[0xA008])].concat(), vec![0x1008, 0x3000]),
            ("a block shorter than its header ends the walk", [vec![0, 0x10, 0, 0, 4, 0, 0, 0], block(0x1000, &[0xA000])].concat(), vec![]),
        ];
        for (name, blocks, want) in cases {
            assert_eq!(dir64_fields(&blocks), want, "{name}");
        }
    }
}
