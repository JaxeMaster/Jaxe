//! Candidate colour bursts on the existing present strips. No new GPU copies.
use super::{FLASH_ROWS, bytes_per_texel, half};

pub(crate) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_LIGHTING_COLOR").as_deref() == Ok("1"))
}

#[derive(Default, Debug, Clone, Copy)]
pub(crate) struct Counts {
    pub(crate) magenta: u32,
    pub(crate) green: u32,
    pub(crate) total: u32,
}

// Red and blue are symmetric in both tests, so BGRA and RGBA are identical.
pub(crate) fn channels(format: u32, p: &[u8]) -> [f32; 3] {
    match format {
        26 => {
            let v = u32::from_le_bytes(p[..4].try_into().unwrap());
            [(v & 2047) << 4, ((v >> 11) & 2047) << 4, (v >> 22) << 5]
                .map(|c| half(c as u16) * 255.0)
        }
        24 => {
            let v = u32::from_le_bytes(p[..4].try_into().unwrap());
            [0, 10, 20].map(|shift| ((v >> shift) & 1023u32) as f32 * (255.0 / 1023.0))
        }
        10 => [0, 2, 4].map(|i| half(u16::from_le_bytes([p[i], p[i + 1]])) * 255.0),
        _ => [p[0] as f32, p[1] as f32, p[2] as f32],
    }
}

impl Counts {
    pub(crate) fn observe(&mut self, format: u32, p: &[u8]) {
        let [r, g, b] = channels(format, p);
        if r.is_finite() && g.is_finite() && b.is_finite() {
            self.magenta += u32::from(r.min(b) - g >= 24.0);
            self.green += u32::from(g - r.max(b) >= 24.0);
            self.total += 1;
        }
    }
}

pub(super) fn sample(bytes: &[u8], format: u32, width: u32, stride: u64) -> Option<Counts> {
    let bpp = bytes_per_texel(format)? as usize;
    let stride = usize::try_from(stride).ok()?;
    let width = width as usize;
    let rows = FLASH_ROWS as usize;
    if width == 0 || stride < width.checked_mul(bpp)? || bytes.len() < stride.checked_mul(rows)? {
        return None;
    }
    // Leave out the left HUD and caption margins. Always use the same grid,
    // including when the recorder switches luminance to full-width sampling.
    let mut c = Counts::default();
    for row in 2..rows - 2 {
        let line = &bytes[row * stride..][..width * bpp];
        for x in (width.div_ceil(5).next_multiple_of(8)..width).step_by(8) {
            c.observe(format, &line[x * bpp..]);
        }
    }
    (c.total != 0).then_some(c)
}

#[derive(Default)]
pub(super) struct Detector {
    previous: Counts,
    last: Option<u64>,
}

impl Detector {
    pub(super) fn rise(&mut self, frame: u64, now: Counts) -> bool {
        let old = std::mem::replace(&mut self.previous, now);
        let jumped = |n: u32, before: u32| {
            let base = if old.total == now.total { before } else { 0 };
            n >= now.total.div_ceil(100) && n.saturating_sub(base) >= now.total.div_ceil(200)
        };
        if (jumped(now.magenta, old.magenta) || jumped(now.green, old.green))
            && self
                .last
                .is_none_or(|last| frame.saturating_sub(last) >= 12)
        {
            self.last = Some(frame);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn color_strips_exclude_overlay_and_padding() {
        let mut packed = Counts::default();
        packed.observe(26, &(960u32 | (480 << 22)).to_le_bytes());
        packed.observe(26, &(960u32 << 11).to_le_bytes());
        assert_eq!((packed.magenta, packed.green, packed.total), (1, 1, 2));
        for format in [28, 29, 87, 91, 24, 10] {
            let bpp = bytes_per_texel(format).unwrap() as usize;
            let pitch = 48 * bpp;
            let mut rows = vec![0; pitch * 36];
            for row in rows.chunks_exact_mut(pitch) {
                for x in [0, 8, 40] {
                    let p = &mut row[x * bpp..][..bpp];
                    match format {
                        24 => p.copy_from_slice(&(1023u32 | (1023 << 20)).to_le_bytes()),
                        10 => p.copy_from_slice(&[0, 60, 0, 0, 0, 60, 0, 60]),
                        _ => p.copy_from_slice(&[70, 46, 99, 255]),
                    }
                }
            }
            let c = sample(&rows, format, 40, pitch as u64).unwrap();
            assert_eq!((c.magenta, c.green, c.total), (32, 0, 128));
            assert!(sample(&rows[1..], format, 40, pitch as u64).is_none());
        }
        assert!(sample(&[0; 144], 28, 2, 4).is_none());
        assert!(sample(&[0; 144], 0, 1, 4).is_none());
    }
    #[test]
    fn color_trigger_catches_repeat_pulses_ignores_fade_and_steady_green() {
        let mut detector = Detector::default();
        for (frame, magenta, hit) in [
            (1, 3, false),
            (2, 260, true),
            (10, 2, false),
            (190, 932, true),
            (200, 74, false),
            (208, 8, false),
            (218, 1, false),
        ] {
            assert_eq!(
                detector.rise(
                    frame,
                    Counts {
                        magenta,
                        green: 0,
                        total: 8192
                    }
                ),
                hit
            );
        }
        let green = sample(&[0, 255, 0, 255].repeat(40 * 36), 28, 40, 160).unwrap();
        assert_eq!((green.green, green.total), (128, 128));
        assert!(detector.rise(300, green));
        assert!(!detector.rise(400, green));
        for pixel in [[255, 255, 255, 255], [255, 0, 0, 255], [0, 0, 255, 255]] {
            let c = sample(&pixel.repeat(40 * 36), 28, 40, 160).unwrap();
            assert_eq!((c.magenta, c.green), (0, 0));
        }
    }
}
