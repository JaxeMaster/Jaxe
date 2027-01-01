//! Ultrawide and any-resolution output, natively: VI-Ultrawide (github.com/outcome/VI-Ultrawide, MIT, Copyright (c)
//! 2026 PicaroDL; its licence is LICENSE-VI-Ultrawide beside this crate) brought into jaxe. Its patches of the title
//! (output size, field of view, HUD and menu scale, safe zone, loading art, lighting past 4096 px) are applied by
//! jaxe at the title's own mapped image, before any of its code runs, in place of the dll the launcher fetched
//! (`JAXE_ULTRAWIDE_DLL`, still taken when set): no proxy dll, no search of the process memory, no wait.
//!
//! The size is jaxe's (`JAXE_ULTRAWIDE`, else the settings file's `ultrawide` line); the mod's other options are read
//! from its own options file, `uw-options.ini`, as it reads them.
#![allow(clippy::all)] // the mod's code as it is, so its fixes can be taken again as they come

mod options;
mod patches;
mod sys;
mod tiles;

use std::path::Path;

pub use options::{DisableUpscaling, INI_NAME, Options};
pub use patches::{JaxeSizes, series_s_temporal_patch, series_s_upscaler_patch};

/// The options of the file at `path` (written with its defaults if there is none), with `size` over its size:
/// `Some(None)` the monitor's, `Some(Some(size))` that one, `None` the file's own.
pub fn options(path: &Path, size: Option<Option<(u32, u32)>>) -> Options {
    options::options_at(path, size.flatten(), size.is_some_and(|s| s.is_none()))
}

/// Auto keeps the monitor aspect ratio and never exceeds its native height.
/// Explicit ultrawide sizes bypass this limit. Round to the nearest even width.
pub fn auto_size((w, h): (u32, u32), resolution: Option<(u32, u32)>) -> (u32, u32) {
    match resolution {
        Some((_, height)) if height < h && w * 9 > h * 16 => {
            let width = (w * height + h) / (2 * h) * 2;
            (width, height)
        }
        _ => (w, h),
    }
}

#[test]
fn auto_respects_resolution_height() {
    let monitor = (3440, 1440);
    assert_eq!(auto_size(monitor, Some((1920, 1080))), (2580, 1080));
    assert_eq!(auto_size(monitor, Some((1664, 936))), (2236, 936));
    assert_eq!(auto_size((5120, 1440), Some((1920, 1080))), (3840, 1080));
    assert_eq!(auto_size(monitor, None), monitor);
    assert_eq!(auto_size(monitor, Some((3840, 2160))), monitor);
    assert_eq!(auto_size((2560, 1440), Some((1920, 1080))), (2560, 1440));
}

/// Whether the options ask for any patch at all.
pub fn wanted(o: &Options) -> bool {
    patches::wanted(o)
}

/// The alias pool's count of 64 KiB pages the size of `o` needs (its page pool, which the patches grow past 4K or at a
/// native render), or None when the stock count is enough. For jaxe's capacities hook when it sizes the pool
/// ([`JaxeSizes::alias_pool`]).
pub fn alias_pages(o: &Options) -> Option<u32> {
    patches::alias_pages(o)
}

/// The patches' rewrite of the block that loads both consoles' alias page counts, for `pages` (past the count that
/// the block's 32-bit shift turns into bytes): (offset in the title, the stock bytes, the new ones).
pub fn page_block(pages: u32) -> (usize, Vec<u8>, Vec<u8>) {
    patches::page_block(pages)
}

/// Patches the title's image mapped at `base`, as `o` asks; `dir`: the game folder (its MicrosoftGame.Config names
/// the version for the log); `jaxe`: what jaxe's own hooks size, which the patches leave to them. Returns the number
/// of patches made, or why none were.
///
/// # Safety
/// `base` is the title's mapped image, and no thread runs its code yet.
pub unsafe fn patch(
    o: &Options,
    base: usize,
    dir: Option<&Path>,
    jaxe: JaxeSizes,
) -> Result<usize, String> {
    // SAFETY: the caller's.
    unsafe { patches::patch_at(o, base, dir, jaxe) }
}
