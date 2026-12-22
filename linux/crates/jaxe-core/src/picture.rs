//! Where the presenter last put the title's picture in the window, for mods that place things
//! over the whole window. Kept only once something asks for it, so plain play pays one load.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static WANTED: AtomicBool = AtomicBool::new(false);
/// Left, top, right and bottom as fractions of the window in 16-bit steps; 0 before a present.
static SHOWN: AtomicU64 = AtomicU64::new(0);
/// The window's width (high half) and height (low half) in presented pixels; 0 before a present.
static WINDOW: AtomicU64 = AtomicU64::new(0);

/// Starts keeping the picture's place from the next present on.
pub fn want() {
    WANTED.store(true, Ordering::Relaxed);
}

/// Whether the presenter should call [`publish`].
#[inline]
pub fn wanted() -> bool {
    WANTED.load(Ordering::Relaxed)
}

fn step(fraction: f32) -> u64 {
    (fraction.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u64
}

fn pack(rect: [f32; 4]) -> u64 {
    rect.iter().enumerate().fold(0, |all, (i, &v)| all | step(v) << (i * 16))
}

fn unpack(packed: u64) -> [f32; 4] {
    std::array::from_fn(|i| ((packed >> (i * 16)) & 0xffff) as f32 / f32::from(u16::MAX))
}

/// The picture's left, top, right and bottom in the window, as fractions of its width and height,
/// and the window's size in the pixels presented to it.
pub fn publish(rect: [f32; 4], window: (u32, u32)) {
    if rect.iter().any(|v| !v.is_finite()) || rect[2] <= rect[0] || rect[3] <= rect[1] {
        return;
    }
    let packed = pack(rect);
    if SHOWN.load(Ordering::Relaxed) != packed {
        SHOWN.store(packed, Ordering::Relaxed);
    }
    let size = (u64::from(window.0) << 32) | u64::from(window.1);
    if window.0 > 0 && window.1 > 0 && WINDOW.load(Ordering::Relaxed) != size {
        WINDOW.store(size, Ordering::Relaxed);
    }
}

/// The last published picture; `None` before the first present that published one.
pub fn shown() -> Option<[f32; 4]> {
    let packed = SHOWN.load(Ordering::Relaxed);
    (packed != 0).then(|| unpack(packed))
}

/// The window's width and height in presented pixels at the last publish; `None` before it.
pub fn window() -> Option<(u32, u32)> {
    let size = WINDOW.load(Ordering::Relaxed);
    (size != 0).then_some(((size >> 32) as u32, size as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rect_round_trips_within_a_16_bit_step_and_bad_rects_are_not_kept() {
        let cases: [([f32; 4], bool); 5] = [
            ([0.0, 0.0, 1.0, 1.0], true),
            ([0.125, 0.0, 0.875, 1.0], true),
            ([0.0, 0.05, 1.0, 0.95], true),
            ([0.5, 0.0, 0.5, 1.0], false),
            ([f32::NAN, 0.0, 1.0, 1.0], false),
        ];
        for (rect, kept) in cases {
            SHOWN.store(0, Ordering::Relaxed);
            WINDOW.store(0, Ordering::Relaxed);
            publish(rect, (2560, 1440));
            assert_eq!(window(), kept.then_some((2560, 1440)), "{rect:?}");
            match shown() {
                Some(got) => {
                    assert!(kept, "{rect:?} must not be kept");
                    for (g, w) in got.iter().zip(rect) {
                        assert!((g - w).abs() <= 1.0 / 65535.0, "{got:?} vs {rect:?}");
                    }
                }
                None => assert!(!kept, "{rect:?} must be kept"),
            }
        }
        SHOWN.store(0, Ordering::Relaxed);
        WINDOW.store(0, Ordering::Relaxed);
    }
}
