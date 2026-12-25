//! AVX2 tile-major 256-byte micro-tile detiling kernels for thin RDNA2
//! (`_S` / `_D`) swizzle layouts (256 B, 4 KiB, and 64 KiB blocks).
//!
//! Because address bits `0..8` depend only on `(micro-tile kind, element_bytes)`,
//! every block size shares the same micro-tile kernels. Each kernel reads one
//! contiguous 256-byte micro-tile from tiled memory and writes its linear rows
//! with at most 8 active rows per pass for clean write-combining locality.

use std::arch::x86_64::*;

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn load256(ptr: *const u8) -> __m256i {
    // SAFETY: caller guarantees `ptr` is valid for 32 bytes.
    unsafe { _mm256_loadu_si256(ptr.cast()) }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn store256(ptr: *mut u8, v: __m256i) {
    // SAFETY: caller guarantees `ptr` is valid for 32 bytes.
    unsafe { _mm256_storeu_si256(ptr.cast(), v) };
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn load128(ptr: *const u8) -> __m128i {
    // SAFETY: caller guarantees `ptr` is valid for 16 bytes.
    unsafe { _mm_loadu_si128(ptr.cast()) }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn store128(ptr: *mut u8, v: __m128i) {
    // SAFETY: caller guarantees `ptr` is valid for 16 bytes.
    unsafe { _mm_storeu_si128(ptr.cast(), v) };
}

/// Thin `_S` 16-byte (`4x4`) and 8-byte (`8x4`) micro-tiles: identical byte
/// permutation, 4 rows x 64 bytes/row.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn detile_tile_4x4_16b_s(tile: *const u8, dst: *mut u8, pitch: usize) {
    // SAFETY: caller guarantees `tile` spans 256 bytes and `dst` spans 4 rows x 64 bytes at `pitch`.
    unsafe {
        let c0_01 = load256(tile);
        let c0_23 = load256(tile.add(32));
        let c1_01 = load256(tile.add(64));
        let c1_23 = load256(tile.add(96));
        let c2_01 = load256(tile.add(128));
        let c2_23 = load256(tile.add(160));
        let c3_01 = load256(tile.add(192));
        let c3_23 = load256(tile.add(224));

        store256(dst, _mm256_permute2x128_si256::<0x20>(c0_01, c1_01));
        store256(dst.add(32), _mm256_permute2x128_si256::<0x20>(c2_01, c3_01));

        let r1 = dst.add(pitch);
        store256(r1, _mm256_permute2x128_si256::<0x31>(c0_01, c1_01));
        store256(r1.add(32), _mm256_permute2x128_si256::<0x31>(c2_01, c3_01));

        let r2 = dst.add(pitch * 2);
        store256(r2, _mm256_permute2x128_si256::<0x20>(c0_23, c1_23));
        store256(r2.add(32), _mm256_permute2x128_si256::<0x20>(c2_23, c3_23));

        let r3 = dst.add(pitch * 3);
        store256(r3, _mm256_permute2x128_si256::<0x31>(c0_23, c1_23));
        store256(r3.add(32), _mm256_permute2x128_si256::<0x31>(c2_23, c3_23));
    }
}

/// Thin `_D` 16-byte (`4x4`) micro-tile: 4 rows x 64 bytes/row, zero permutes.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn detile_tile_4x4_16b_d(tile: *const u8, dst: *mut u8, pitch: usize) {
    // SAFETY: caller guarantees `tile` spans 256 bytes and `dst` spans 4 rows x 64 bytes at `pitch`.
    unsafe {
        let l0 = load256(tile);
        let l1 = load256(tile.add(32));
        let l2 = load256(tile.add(64));
        let l3 = load256(tile.add(96));
        let l4 = load256(tile.add(128));
        let l5 = load256(tile.add(160));
        let l6 = load256(tile.add(192));
        let l7 = load256(tile.add(224));

        store256(dst, l0);
        store256(dst.add(32), l2);

        let r1 = dst.add(pitch);
        store256(r1, l1);
        store256(r1.add(32), l3);

        let r2 = dst.add(pitch * 2);
        store256(r2, l4);
        store256(r2.add(32), l6);

        let r3 = dst.add(pitch * 3);
        store256(r3, l5);
        store256(r3.add(32), l7);
    }
}

/// Thin `_D` 8-byte (`8x4`) micro-tile: 4 rows x 64 bytes/row.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn detile_tile_8x4_8b_d(tile: *const u8, dst: *mut u8, pitch: usize) {
    // SAFETY: caller guarantees `tile` spans 256 bytes and `dst` spans 4 rows x 64 bytes at `pitch`.
    unsafe {
        let l0 = load256(tile);
        let l1 = load256(tile.add(32));
        let l2 = load256(tile.add(64));
        let l3 = load256(tile.add(96));
        let l4 = load256(tile.add(128));
        let l5 = load256(tile.add(160));
        let l6 = load256(tile.add(192));
        let l7 = load256(tile.add(224));

        store256(dst, _mm256_permute2x128_si256::<0x20>(l0, l1));
        store256(dst.add(32), _mm256_permute2x128_si256::<0x20>(l2, l3));

        let r1 = dst.add(pitch);
        store256(r1, _mm256_permute2x128_si256::<0x31>(l0, l1));
        store256(r1.add(32), _mm256_permute2x128_si256::<0x31>(l2, l3));

        let r2 = dst.add(pitch * 2);
        store256(r2, _mm256_permute2x128_si256::<0x20>(l4, l5));
        store256(r2.add(32), _mm256_permute2x128_si256::<0x20>(l6, l7));

        let r3 = dst.add(pitch * 3);
        store256(r3, _mm256_permute2x128_si256::<0x31>(l4, l5));
        store256(r3.add(32), _mm256_permute2x128_si256::<0x31>(l6, l7));
    }
}

/// Thin `_S` 4-byte (`8x8`) and `_S`/`_D` 2-byte (`16x8`) micro-tiles:
/// identical byte permutation, 8 rows x 32 bytes/row.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn detile_tile_8x8_4b_s(tile: *const u8, dst: *mut u8, pitch: usize) {
    // SAFETY: caller guarantees `tile` spans 256 bytes and `dst` spans 8 rows x 32 bytes at `pitch`.
    unsafe {
        for pair in 0..4usize {
            let a = load256(tile.add(pair * 32));
            let b = load256(tile.add(128 + pair * 32));
            store256(
                dst.add((2 * pair) * pitch),
                _mm256_permute2x128_si256::<0x20>(a, b),
            );
            store256(
                dst.add((2 * pair + 1) * pitch),
                _mm256_permute2x128_si256::<0x31>(a, b),
            );
        }
    }
}

/// Thin `_D` 4-byte (`8x8`) micro-tile: 8 rows x 32 bytes/row.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn detile_tile_8x8_4b_d(tile: *const u8, dst: *mut u8, pitch: usize) {
    // SAFETY: caller guarantees `tile` spans 256 bytes and `dst` spans 8 rows x 32 bytes at `pitch`.
    unsafe {
        for pair in 0..2usize {
            let a = load256(tile.add(pair * 32));
            let b = load256(tile.add(64 + pair * 32));
            store256(
                dst.add((2 * pair) * pitch),
                _mm256_permute2x128_si256::<0x20>(a, b),
            );
            store256(
                dst.add((2 * pair + 1) * pitch),
                _mm256_permute2x128_si256::<0x31>(a, b),
            );
        }
        for pair in 0..2usize {
            let a = load256(tile.add(128 + pair * 32));
            let b = load256(tile.add(192 + pair * 32));
            store256(
                dst.add((4 + 2 * pair) * pitch),
                _mm256_permute2x128_si256::<0x20>(a, b),
            );
            store256(
                dst.add((5 + 2 * pair) * pitch),
                _mm256_permute2x128_si256::<0x31>(a, b),
            );
        }
    }
}

/// Thin `_S` 1-byte (`16x16`) micro-tile: 16 rows x 16 bytes/row.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn detile_tile_16x16_1b_s(tile: *const u8, dst: *mut u8, pitch: usize) {
    // SAFETY: caller guarantees `tile` spans 256 bytes and `dst` spans 16 rows x 16 bytes at `pitch`.
    unsafe {
        for r in 0..16usize {
            store128(dst.add(r * pitch), load128(tile.add(r * 16)));
        }
    }
}

#[repr(align(32))]
struct TileBuf([u8; 256]);

#[inline]
unsafe fn copy_tile_rows(
    tmp: &TileBuf,
    dst: *mut u8,
    pitch: usize,
    row_bytes: usize,
    copy_w: usize,
    copy_h: usize,
) {
    for r in 0..copy_h {
        // SAFETY: caller guarantees `r * row_bytes + copy_w <= 256` and
        // `dst.add(r * pitch)` has room for `copy_w` non-overlapping bytes.
        unsafe {
            core::ptr::copy_nonoverlapping(
                tmp.0.as_ptr().add(r * row_bytes),
                dst.add(r * pitch),
                copy_w,
            );
        }
    }
}

/// Thin `_S` 1-byte (`16x16`) micro-tile strip: 16 rows x 16 bytes/row,
/// written in two strip passes of 8 rows each to keep at most 8 active
/// write-combining streams open across the destination buffer.
///
/// # Safety
/// Caller guarantees AVX2 is available, every `row_base + col + 256 <= src_len`,
/// and `dst` has room for the full strip of `col_offs.len()` micro-tiles at `pitch`.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn detile_strip_16x16_1b_s(
    src: *const u8,
    dst: *mut u8,
    row_base: usize,
    col_offs: &[usize],
    pitch: usize,
) {
    for (i, &col) in col_offs.iter().enumerate() {
        // SAFETY: caller proved bounds for all micro-tiles in this strip.
        unsafe {
            let tile = src.add(row_base + col);
            let out = dst.add(i * 16);
            for r in 0..8usize {
                store128(out.add(r * pitch), load128(tile.add(r * 16)));
            }
        }
    }
    // SAFETY: `pitch * 8` stays within the 16-row strip validated by caller.
    let lower_dst = unsafe { dst.add(8 * pitch) };
    for (i, &col) in col_offs.iter().enumerate() {
        // SAFETY: caller proved bounds for all micro-tiles in this strip.
        unsafe {
            let tile = src.add(row_base + col + 128);
            let out = lower_dst.add(i * 16);
            for r in 0..8usize {
                store128(out.add(r * pitch), load128(tile.add(r * 16)));
            }
        }
    }
}

/// # Safety
/// Same as [`detile_strip_16x16_1b_s`], plus `right_col` lies in bounds for
/// 256 bytes, `1 <= rem_w < 16`, and `dst` has room for `rem_w` bytes past
/// `col_offs.len() * 16` on all 16 rows.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn detile_strip_with_right_16x16_1b_s(
    src: *const u8,
    dst: *mut u8,
    row_base: usize,
    col_offs: &[usize],
    right_col: usize,
    rem_w: usize,
    pitch: usize,
) {
    // SAFETY: caller proved bounds for all full micro-tiles and the right edge tile.
    unsafe {
        detile_strip_16x16_1b_s(src, dst, row_base, col_offs, pitch);
        let mut tmp = TileBuf([0u8; 256]);
        detile_tile_16x16_1b_s(src.add(row_base + right_col), tmp.0.as_mut_ptr(), 16);
        copy_tile_rows(&tmp, dst.add(col_offs.len() * 16), pitch, 16, rem_w, 16);
    }
}

/// # Safety
/// Caller guarantees AVX2 is available, every `row_base + col + 256 <= src_len`
/// (and `right_col` if `Some`), `1 <= rem_h < 16`, `1 <= rem_w < 16` if `Some`,
/// and `dst` has room for `rem_h` rows covering full tiles plus optional right edge.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn detile_bottom_strip_16x16_1b_s(
    src: *const u8,
    dst: *mut u8,
    row_base: usize,
    col_offs: &[usize],
    right_col: Option<(usize, usize)>,
    pitch: usize,
    rem_h: usize,
) {
    let mut tmp = TileBuf([0u8; 256]);
    for (i, &col) in col_offs.iter().enumerate() {
        // SAFETY: caller proved bounds for all full micro-tiles in the bottom strip.
        unsafe {
            detile_tile_16x16_1b_s(src.add(row_base + col), tmp.0.as_mut_ptr(), 16);
            copy_tile_rows(&tmp, dst.add(i * 16), pitch, 16, 16, rem_h);
        }
    }
    if let Some((rcol, rem_w)) = right_col {
        // SAFETY: caller proved bounds for the corner micro-tile and destination width.
        unsafe {
            detile_tile_16x16_1b_s(src.add(row_base + rcol), tmp.0.as_mut_ptr(), 16);
            copy_tile_rows(&tmp, dst.add(col_offs.len() * 16), pitch, 16, rem_w, rem_h);
        }
    }
}

macro_rules! strip_fn {
    ($name:ident, $right_name:ident, $bottom_name:ident, $row_bytes:expr, $tile_h:expr, $tile:ident) => {
        /// # Safety
        /// Caller guarantees AVX2 is available, every `row_base + col + 256 <= src_len`,
        /// and `dst` has room for the full strip of `col_offs.len()` micro-tiles at `pitch`.
        #[target_feature(enable = "avx2")]
        pub(super) unsafe fn $name(
            src: *const u8,
            dst: *mut u8,
            row_base: usize,
            col_offs: &[usize],
            pitch: usize,
        ) {
            for (i, &col) in col_offs.iter().enumerate() {
                // SAFETY: caller proved bounds for all micro-tiles in this strip.
                unsafe { $tile(src.add(row_base + col), dst.add(i * $row_bytes), pitch) };
            }
        }

        /// # Safety
        /// Same as `$name`, plus `right_col` lies in bounds for 256 bytes,
        /// `1 <= rem_w < $row_bytes`, and `dst` has room for `rem_w` bytes past
        /// `col_offs.len() * $row_bytes` on all `$tile_h` rows.
        #[target_feature(enable = "avx2")]
        pub(super) unsafe fn $right_name(
            src: *const u8,
            dst: *mut u8,
            row_base: usize,
            col_offs: &[usize],
            right_col: usize,
            rem_w: usize,
            pitch: usize,
        ) {
            for (i, &col) in col_offs.iter().enumerate() {
                // SAFETY: caller proved bounds for all full micro-tiles in this strip.
                unsafe { $tile(src.add(row_base + col), dst.add(i * $row_bytes), pitch) };
            }
            let mut tmp = TileBuf([0u8; 256]);
            // SAFETY: caller proved bounds for the right-edge micro-tile and destination width.
            unsafe {
                $tile(src.add(row_base + right_col), tmp.0.as_mut_ptr(), $row_bytes);
                copy_tile_rows(
                    &tmp,
                    dst.add(col_offs.len() * $row_bytes),
                    pitch,
                    $row_bytes,
                    rem_w,
                    $tile_h,
                );
            }
        }

        /// # Safety
        /// Caller guarantees AVX2 is available, every `row_base + col + 256 <= src_len`
        /// (and `right_col` if `Some`), `1 <= rem_h < $tile_h`, `1 <= rem_w < $row_bytes`
        /// if `Some`, and `dst` has room for `rem_h` rows covering full tiles plus optional
        /// right edge.
        #[target_feature(enable = "avx2")]
        pub(super) unsafe fn $bottom_name(
            src: *const u8,
            dst: *mut u8,
            row_base: usize,
            col_offs: &[usize],
            right_col: Option<(usize, usize)>,
            pitch: usize,
            rem_h: usize,
        ) {
            let mut tmp = TileBuf([0u8; 256]);
            for (i, &col) in col_offs.iter().enumerate() {
                // SAFETY: caller proved bounds for all full micro-tiles in the bottom strip.
                unsafe {
                    $tile(src.add(row_base + col), tmp.0.as_mut_ptr(), $row_bytes);
                    copy_tile_rows(
                        &tmp,
                        dst.add(i * $row_bytes),
                        pitch,
                        $row_bytes,
                        $row_bytes,
                        rem_h,
                    );
                }
            }
            if let Some((rcol, rem_w)) = right_col {
                // SAFETY: caller proved bounds for the corner micro-tile and destination width.
                unsafe {
                    $tile(src.add(row_base + rcol), tmp.0.as_mut_ptr(), $row_bytes);
                    copy_tile_rows(
                        &tmp,
                        dst.add(col_offs.len() * $row_bytes),
                        pitch,
                        $row_bytes,
                        rem_w,
                        rem_h,
                    );
                }
            }
        }
    };
}

strip_fn!(
    detile_strip_4x4_16b_s,
    detile_strip_with_right_4x4_16b_s,
    detile_bottom_strip_4x4_16b_s,
    64,
    4,
    detile_tile_4x4_16b_s
);
strip_fn!(
    detile_strip_4x4_16b_d,
    detile_strip_with_right_4x4_16b_d,
    detile_bottom_strip_4x4_16b_d,
    64,
    4,
    detile_tile_4x4_16b_d
);
strip_fn!(
    detile_strip_8x4_8b_d,
    detile_strip_with_right_8x4_8b_d,
    detile_bottom_strip_8x4_8b_d,
    64,
    4,
    detile_tile_8x4_8b_d
);
strip_fn!(
    detile_strip_8x8_4b_s,
    detile_strip_with_right_8x8_4b_s,
    detile_bottom_strip_8x8_4b_s,
    32,
    8,
    detile_tile_8x8_4b_s
);
strip_fn!(
    detile_strip_8x8_4b_d,
    detile_strip_with_right_8x8_4b_d,
    detile_bottom_strip_8x8_4b_d,
    32,
    8,
    detile_tile_8x8_4b_d
);
