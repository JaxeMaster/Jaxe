//! Only lines the native wheel cannot typeset. Preserve the other native
//! labels and keep this slot independent of notices, F1 and settings.
use super::{Band, Look, Panel, Picture, Place, Row, Span, Tone, font};

pub struct Caption(u64);

impl Caption {
    pub fn show(title: &str, artist: &str) -> Self {
        Self(super::put(Place::Radio, panel(title, artist)))
    }
}

impl Drop for Caption {
    fn drop(&mut self) {
        let slot = &super::SLOTS[Place::Radio as usize];
        let stored = slot.panel.lock().unwrap_or_else(|e| e.into_inner());
        if stored.as_ref().is_some_and(|(n, _)| *n == self.0) {
            super::take_away(Place::Radio);
        }
    }
}

fn panel(title: &str, artist: &str) -> Panel {
    let rows = [title, artist]
        .into_iter()
        .map(|line| {
            let mut text = String::new();
            let mut cells = 0;
            for c in line.chars() {
                cells += jaxe_core::i18n::char_width(c);
                if cells > 52 {
                    text.push('…');
                    break;
                }
                text.push(c);
            }
            Row {
                band: Band::Plain,
                spans: vec![Span {
                    column: 0,
                    text,
                    tone: Tone::Notice,
                }],
            }
        })
        .collect();
    Panel { columns: 54, rows }
}

// The wheel scales with output height. At 1440p the title and artist
// centers are 338 and 376 pixels from the top, both on the screen axis.
pub(super) fn position(w: u32, h: u32, width: u32, height: u32) -> Option<(u32, u32)> {
    let x = w.checked_sub(width)? / 2;
    let y = (357 * h / 1440).checked_sub(height / 2)?;
    (y + height <= h).then_some((x, y))
}

pub(super) fn raster(panel: &Panel, look: Look) -> Picture {
    let row = look.px(38).clamp(10, 160) as usize;
    let outline = look.px(2).clamp(1, 8) as usize;
    let em = look.px(30).clamp(8, 128);
    let lines = panel
        .rows
        .iter()
        .map(|r| {
            let text = &r.spans[0].text;
            if text.is_empty() {
                return None;
            }
            let line = font::line(text, em, true)?;
            // Center the visible ink, independent of the fallback font's metrics.
            let top = line.cover.iter().position(|&a| a > 0)? / line.width;
            let bottom = line.cover.iter().rposition(|&a| a > 0)? / line.width + 1;
            Some((line, top, bottom))
        })
        .collect::<Vec<_>>();
    let max = look.px(980).max(16) as usize;
    let width = lines
        .iter()
        .flatten()
        .map(|(line, _, _)| line.width)
        .max()
        .unwrap_or(1)
        .min(max)
        + 2 * outline;
    let height = 2 * row;
    let mut ink = vec![0u8; width * height];
    for (i, line) in lines.into_iter().enumerate() {
        let Some((line, top, bottom)) = line else {
            continue;
        };
        let w = line.width.min(max);
        let h = (bottom - top).min(row - 2 * outline);
        let x0 = (width - w) / 2;
        let y0 = i * row + (row - h) / 2;
        for y in 0..h {
            for x in 0..w {
                let source = (top + y * (bottom - top) / h) * line.width + x * line.width / w;
                ink[(y0 + y) * width + x0 + x] = line.cover[source];
            }
        }
    }
    let mut pixels = vec![[0u8; 4]; ink.len()];
    for (i, &a) in ink.iter().enumerate() {
        if a == 0 {
            continue;
        }
        let x = i % width;
        let y = i / width;
        for dy in y - outline..=y + outline {
            for dx in x - outline..=x + outline {
                let p = &mut pixels[dy * width + dx];
                p[3] = p[3].max(a);
            }
        }
    }
    for (pixel, a) in pixels.iter_mut().zip(ink) {
        // The copy-only path reserves pure black for transparent runs.
        if pixel[3] > 0 {
            pixel[..3].fill(a.max(1));
        }
    }
    Picture {
        width: width as u32,
        height: height as u32,
        pixels,
        glass: look.glass,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires installed Japanese, Korean and Chinese Windows fonts"]
    fn only_the_current_song_publishes_to_the_wheel_slot() {
        use crate::overlay::{SLOTS, picture};
        use std::{
            sync::atomic::Ordering,
            time::{Duration, Instant},
        };
        let index = Place::Radio as usize;
        let old = Caption::show("東京", "");
        let current = Caption::show("あいう", "");
        drop(old);
        assert!(SLOTS[index].shown.load(Ordering::Acquire));
        let look = Look::corner(1.);
        let since = Instant::now();
        loop {
            if let Some((number, image, _)) = picture(index, 0, |_| Some(look)) {
                assert_eq!(number, current.0);
                assert!(image.pixels == raster(&panel("あいう", ""), look).pixels);
                assert!(image.pixels != raster(&panel("???", ""), look).pixels);
                break;
            }
            assert!(since.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(current);
        assert!(!SLOTS[index].shown.load(Ordering::Acquire));
    }

    #[test]
    #[ignore = "requires installed Japanese, Korean and Chinese Windows fonts"]
    fn wheel_glyphs_replace_only_the_missing_lines_at_output_scale() {
        for h in [720, 1080, 1440, 2160] {
            let look = Look::corner(h as f32 / 1440.);
            let draw = |t, a| raster(&panel(t, a), look);
            for (a, b) in [
                ("あいえ", "うおか"),
                ("서울", "한국"),
                ("東京", "京都"),
                ("Звёзды", "Москва"),
                ("听见", "聽見"),
            ] {
                let one = draw(a, "");
                let two = draw(b, "");
                let artist = draw("", a);
                let missing = draw("???", "");
                let split = one.pixels.len() / 2;
                assert!(one.pixels[..split].iter().any(|p| p[0] > 128));
                assert!(one.pixels[split..].iter().all(|p| p[3] == 0));
                assert_eq!(one.pixels[..split], artist.pixels[split..]);
                assert!(one.pixels != two.pixels && one.pixels != missing.pixels);
                let (x, y) = position(2560, h, one.width, one.height).unwrap();
                assert!((x + one.width / 2).abs_diff(1280) <= 1);
                assert!((y + one.height / 4).abs_diff(338 * h / 1440) <= 1);
            }
            let both = draw(&"か".repeat(64), "アーティスト 한국");
            assert!(both.width < h);
        }
    }
}
