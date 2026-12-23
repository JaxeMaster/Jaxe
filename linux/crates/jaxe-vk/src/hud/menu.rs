//! The F10 menu's picture, in the middle of the screen.

use jaxe_core::f10::{self, Tone};

use super::glass;
use super::overlay::placement;
use super::panel::{self, CYAN, DIM, GREEN, HEADING, ORANGE, Rgb, Row, Span, Style, TEXT, VALUE, WHITE};
use crate::vk::compose::glass::Glass;

fn colour(tone: Tone, chosen: bool) -> Rgb {
    match tone {
        Tone::Heading if chosen => WHITE,
        Tone::Heading => HEADING,
        Tone::Text => TEXT,
        Tone::Dim => DIM,
        Tone::Value => VALUE,
        Tone::Locked => CYAN,
        Tone::Now => GREEN,
        Tone::Later => ORANGE,
    }
}

fn rows(panel: &f10::Panel) -> Vec<Row> {
    panel
        .rows
        .iter()
        .map(|row| {
            let spans = |spans: &[f10::Span], chosen| {
                spans.iter().map(|s| Span { column: s.column, text: s.text.clone(), colour: colour(s.tone, chosen) }).collect()
            };
            match row {
                f10::Row::Text(s) => Row::Text(spans(s, false)),
                f10::Row::Chosen(s) => Row::Chosen(spans(s, true)),
                f10::Row::Rule => Row::Rule,
            }
        })
        .collect()
}

/// `JAXE_F10_STYLE=list` keeps the menu a list of text.
fn controls() -> bool {
    static CONTROLS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CONTROLS.get_or_init(|| std::env::var_os("JAXE_F10_STYLE").is_none_or(|style| style != "list"))
}

/// The panel painted for glass, growing with the output from 1080 rows, smaller where it would not fit: its size,
/// where it goes, its pixels and what it asks of the blur.
pub(crate) fn paint_glass(panel: &f10::Panel, output: (u32, u32)) -> ((u32, u32), [f32; 4], Vec<[u8; 4]>, Option<Glass>) {
    let sheet = panel.sheet.as_ref().filter(|_| controls());
    let rows = rows(panel);
    let (width, height) = if sheet.is_some() { glass::sheet::SIZE } else { glass::size(panel.columns, &rows, glass::Kind::Menu) };
    let room = |length: u32, units: usize| (length.saturating_sub(2)) as f32 / units as f32;
    let scale = (output.1 as f32 / 1080.0).min(room(output.0, width)).min(room(output.1, height)).max(0.25);
    let picture = match sheet {
        Some(sheet) => glass::sheet::draw(sheet, scale),
        None => glass::draw(panel.columns, &rows, glass::Kind::Menu, scale, 255, 255),
    };
    let size = (picture.width as u32, picture.height as u32);
    let origin = (output.0.saturating_sub(size.0) / 2, output.1.saturating_sub(size.1) / 2);
    (size, placement(origin, size, output), picture.pixels, Some(Glass { scale, cover: 1.0 }))
}

/// The panel at the largest whole scale that fits, one for each 1080 rows of the output, or smaller on a screen it
/// does not fit at one: its size, where it goes and its pixels, their colours times their alpha.
pub(crate) fn paint(panel: &f10::Panel, output: (u32, u32)) -> ((u32, u32), [f32; 4], Vec<[u8; 4]>) {
    let rows = rows(panel);
    let mut scale = (output.1 / 1080).max(1) as f32;
    let mut picture = panel::draw(panel.columns, &rows, Style::Card, scale);
    while (picture.width > output.0 as usize || picture.height > output.1 as usize) && scale > 0.25 {
        scale -= if scale > 1.0 { 1.0 } else { 0.125 };
        picture = panel::draw(panel.columns, &rows, Style::Card, scale);
    }
    let (width, height) = (picture.width as u32, picture.height as u32);
    let origin = (output.0.saturating_sub(width) / 2, output.1.saturating_sub(height) / 2);
    let pixels = picture.pixels.iter().zip(&picture.alpha).map(|(&[r, g, b], &a)| {
        let times = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
        [times(r), times(g), times(b), a]
    });
    ((width, height), placement(origin, (width, height), output), pixels.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_fits_every_screen_and_sits_in_its_middle() {
        let line = |chosen: bool| {
            let spans = vec![f10::Span { column: 2, text: "Upscaler".into(), tone: Tone::Heading }];
            if chosen { f10::Row::Chosen(spans) } else { f10::Row::Text(spans) }
        };
        let panel = f10::Panel { columns: 76, rows: (0..26).map(|n| line(n == 3)).collect(), sheet: None };
        for output in [(800, 600), (1280, 720), (1920, 1080), (2560, 1440), (3440, 1440), (3840, 2160)] {
            let (size, [left, top, right, bottom], pixels) = paint(&panel, output);
            assert_eq!(pixels.len(), (size.0 * size.1) as usize);
            assert!(left >= 0.0 && top >= 0.0 && right <= 1.0 && bottom <= 1.0, "{output:?}");
            let (w, h) = (output.0 as f32, output.1 as f32);
            assert!((1.0 - right - left).abs() * w < 1.1 && (1.0 - bottom - top).abs() * h < 1.1, "{output:?}");
            assert_eq!(pixels[0], [0; 4], "the corner is the game's");
        }
    }
}
