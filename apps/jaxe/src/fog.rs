//! Finer atmospheric fog. Grid scaling idea from Joey and Doc in Sauce
//! (wearefreess/Sauce 2.0, fogscale.rs). Use fixed ratios at startup so
//! no live resize, mutable code or extra storage is needed during play.

use jaxe_game::native_render::{BUILD, TEXT};

// After packing the two render dimensions, the full-resolution path halves
// both signed lanes. The ordinary 3/8 path starts just past this jump.
const SITE: usize = 0x01ee_d9af;
const HALF: [u8; 16] = [
    0xc5, 0xf1, 0x72, 0xd0, 0x1f, // vpsrld xmm1,xmm0,31
    0xc5, 0xf9, 0xfe, 0xc1, // vpaddd xmm0,xmm0,xmm1
    0xc5, 0xf9, 0x72, 0xe0, 1, // vpsrad xmm0,xmm0,1
    0xeb, 0x25,
];

// Width and height are nonnegative and bounded by texture dimensions.
// Reuse only the two original registers. The following block overwrites xmm1.
fn scaled(percent: u32) -> Option<[u8; 16]> {
    let mut bytes = HALF;
    match percent {
        75 => bytes[..14].copy_from_slice(&[
            0xc5, 0xf9, 0xfe, 0xc8, // vpaddd xmm1,xmm0,xmm0
            0xc5, 0xf9, 0xfe, 0xc1, // vpaddd xmm0,xmm0,xmm1
            0xc5, 0xf9, 0x72, 0xe0, 2, // vpsrad xmm0,xmm0,2
            0x90,
        ]),
        100 => bytes[..14].fill(0x90),
        _ => return None,
    }
    Some(bytes)
}

fn site(hash: &str, base: usize, size: usize) -> Option<usize> {
    let end = SITE + HALF.len();
    if hash != BUILD || base == 0 || !TEXT.contains(&SITE) || end > TEXT.end || size < end {
        return None;
    }
    base.checked_add(end)?;
    base.checked_add(SITE)
}

/// # Safety
/// The mapped executable must match `hash` and occupy `size` bytes at
/// `base`. Only called before starting the title's threads.
pub(super) unsafe fn install(hash: &str, base: usize, size: usize) {
    let Some(percent) = jaxe_hle::settings::fine_fog_grid() else {
        return;
    };
    let Some(at) = site(hash, base, size) else {
        tracing::warn!("fog grid: unsupported image, using ordinary full resolution");
        return;
    };
    let Some(code) = scaled(percent) else { return };
    // SAFETY: the exact image and text range were checked above. The loader
    // verifies the entire original calculation and jump before writing.
    if let Err(error) = unsafe { jaxe_loader::callhook::patch_bytes(at, &HALF, &code) } {
        tracing::warn!(%error, "fog grid unavailable, using ordinary full resolution");
        return;
    }
    jaxe_gpu::enable_fine_fog(percent);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_matching_complete_image_can_select_fine_fog() {
        let size = SITE + HALF.len();
        assert_eq!(site(BUILD, 1, size), Some(1 + SITE));
        for (hash, base, len) in [
            ("unknown", 1, size),
            (BUILD, 0, size),
            (BUILD, 1, size - 1),
            (BUILD, usize::MAX - SITE, size),
        ] {
            assert_eq!(site(hash, base, len), None);
        }
        for percent in [0, 1, 50, 74, 101] {
            assert!(scaled(percent).is_none());
        }
        for percent in [75, 100] {
            let code = scaled(percent).unwrap();
            assert_ne!(code, HALF);
            assert_eq!(&code[14..], &HALF[14..]);
        }
    }
}
