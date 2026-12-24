//! The F10 menu's and the performance panel's picture when the composer draws frosted glass behind it: the panels'
//! own rows with a see-through tint, light lines, round corners and proportional text, in the launcher theme's colours.

use std::sync::Mutex;

pub(super) mod sheet;

use super::font::{self, Font, Glyph};
use super::panel::{HEADING, Rgb, Row, Span, WHITE};
use crate::vk::compose::glass::RADIUS;

struct Theme {
    accent: Rgb,
    page: Rgb,
}

static THEME: Mutex<Theme> = Mutex::new(Theme { accent: [0xe5, 0x48, 0x4d], page: [0x11, 0x11, 0x12] });

/// The launcher theme's accent and page colours, which the glass panels take.
pub fn set_theme(accent: [u8; 3], page: [u8; 3]) {
    *THEME.lock().unwrap_or_else(|error| error.into_inner()) = Theme { accent, page };
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Menu,
    Card,
    Strip,
}

/// Premultiplied RGBA.
pub(super) struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 4]>,
}

// Lengths in HUD units.
const CELL: usize = 12;
const TEXT: f32 = 16.0;
const FIGURE: f32 = 34.0;
/// Inter's capitals stand this much of its size over the baseline.
const CAPITAL: f32 = 0.727;
/// The menu's first row is its title, on a band of its own.
const BAND: usize = 38;

const LINE: Rgb = [255; 3];

fn part(share: f32) -> u32 {
    (share * 255.0).round() as u32
}

impl Kind {
    fn margins(self) -> (usize, usize) {
        match self {
            Kind::Menu => (16, 10),
            Kind::Card => (16, 14),
            Kind::Strip => (14, 6),
        }
    }

    fn row(self) -> usize {
        if self == Kind::Menu { 25 } else { 22 }
    }

    fn tall(self, at: usize, row: &Row) -> usize {
        match row {
            Row::Text(_) if self == Kind::Menu && at == 0 => BAND,
            Row::Text(_) | Row::Chosen(_) => self.row(),
            Row::Head(_) | Row::Bars(_) => 2 * self.row(),
            Row::Meter { thick, .. } => thick + 4,
            Row::Rule => 12,
        }
    }
}

/// The panel's size at a scale of 1.
pub(super) fn size(columns: usize, rows: &[Row], kind: Kind) -> (usize, usize) {
    let (across, down) = kind.margins();
    let top = if kind == Kind::Menu { 0 } else { down };
    (2 * across + columns * CELL, top + down + rows.iter().enumerate().map(|(n, row)| kind.tall(n, row)).sum::<usize>())
}

/// How much of the pixel at `x`, `y` a box with round corners covers; `inset` shrinks the box on every side.
fn cover(x: usize, y: usize, [x0, y0, x1, y1]: [usize; 4], radius: f32, inset: f32) -> f32 {
    let half = [(x1 - x0) as f32 / 2.0 - inset, (y1 - y0) as f32 / 2.0 - inset];
    if half[0] <= 0.0 || half[1] <= 0.0 {
        return 0.0;
    }
    let r = (radius - inset).max(0.0).min(half[0]).min(half[1]);
    let q = [
        (x as f32 + 0.5 - (x0 + x1) as f32 / 2.0).abs() - (half[0] - r),
        (y as f32 + 0.5 - (y0 + y1) as f32 / 2.0).abs() - (half[1] - r),
    ];
    let d = q[0].max(0.0).hypot(q[1].max(0.0)) + q[0].max(q[1]).min(0.0) - r;
    (0.5 - d).clamp(0.0, 1.0)
}

struct Paint {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
}

impl Paint {
    /// The panel's tint; `ground` is how much of it there is.
    fn panel(width: usize, height: usize, page: Rgb, ground: f32) -> Self {
        let tint = part(0.6 * ground);
        let [r, g, b] = page.map(|c| ((u32::from(c) * tint + 127) / 255) as u8);
        Paint { width, height, pixels: vec![[r, g, b, tint as u8]; width * height] }
    }

    /// The light line around the panel.
    fn rim(&mut self, accent: Rgb, scale: f32, one: usize) {
        let rim = accent.map(|c| (f32::from(c) * 0.45 + 255.0 * 0.55).round() as u8);
        self.outline([0, 0, self.width, self.height], RADIUS * scale, one as f32, rim, part(0.3));
    }

    fn over(&mut self, x: usize, y: usize, colour: Rgb, alpha: u32) {
        if x >= self.width || y >= self.height || alpha == 0 {
            return;
        }
        let under = &mut self.pixels[y * self.width + x];
        let keep = 255 - alpha;
        let blend = |under: u8, over: u32| ((u32::from(under) * keep + over * alpha + 127) / 255) as u8;
        *under = [
            blend(under[0], colour[0].into()),
            blend(under[1], colour[1].into()),
            blend(under[2], colour[2].into()),
            blend(under[3], 255),
        ];
    }

    fn fill(&mut self, [x0, y0, x1, y1]: [usize; 4], colour: Rgb, alpha: u32) {
        for y in y0..y1.min(self.height) {
            for x in x0..x1.min(self.width) {
                self.over(x, y, colour, alpha);
            }
        }
    }

    fn round(&mut self, area: [usize; 4], radius: f32, colour: Rgb, alpha: u32) {
        let [x0, y0, x1, y1] = area;
        for y in y0..y1 {
            for x in x0..x1 {
                self.over(x, y, colour, (alpha as f32 * cover(x, y, area, radius, 0.0)).round() as u32);
            }
        }
    }

    /// The outermost `thick` pixels of a box with round corners.
    fn outline(&mut self, area: [usize; 4], radius: f32, thick: f32, colour: Rgb, alpha: u32) {
        let [x0, y0, x1, y1] = area;
        let corner = radius.max(thick).ceil() as usize + 1;
        for y in y0..y1 {
            let edge = y < y0 + corner || y + corner >= y1;
            let mut x = x0;
            while x < x1 {
                if !edge && x == x0 + corner && x1 > x0 + 2 * corner {
                    x = x1 - corner;
                }
                let on = cover(x, y, area, radius, 0.0) - cover(x, y, area, radius, thick);
                self.over(x, y, colour, (alpha as f32 * on.max(0.0)).round() as u32);
                x += 1;
            }
        }
    }

    /// The left edge of a box with round corners, `thick` wide and thinning out along the corners as in the launcher.
    fn edge(&mut self, area: [usize; 4], radius: f32, thick: usize, colour: Rgb) {
        let [x0, y0, x1, y1] = area;
        for y in y0..y1 {
            for x in x0..(x0 + thick + radius.ceil() as usize).min(x1) {
                let inner = if x < x0 + thick { 0.0 } else { cover(x, y, [x0 + thick, y0, x1, y1], radius, 0.0) };
                self.over(x, y, colour, (255.0 * (cover(x, y, area, radius, 0.0) - inner).max(0.0)).round() as u32);
            }
        }
    }

    /// Clears what lies outside the panel's round corners.
    fn cut(&mut self, radius: f32) {
        let area = [0, 0, self.width, self.height];
        let r = (radius.ceil() as usize).min(self.width.div_ceil(2)).min(self.height.div_ceil(2));
        for y in (0..r).chain(self.height - r..self.height) {
            for x in (0..r).chain(self.width - r..self.width) {
                let keep = cover(x, y, area, radius, 0.0);
                let pixel = &mut self.pixels[y * self.width + x];
                *pixel = pixel.map(|c| (f32::from(c) * keep).round() as u8);
            }
        }
    }

    /// `text` from `x` on `baseline`.
    fn text(&mut self, face: Face, x: f32, baseline: f32, text: &str, colour: Rgb) {
        let atlas = largest();
        let mut pen = x;
        for c in text.chars() {
            let glyph = atlas.glyph(face.font, c);
            self.glyph(&glyph, face.scale, pen + f32::from(glyph.left) * face.scale, baseline + f32::from(glyph.top) * face.scale, colour);
            pen += glyph.advance_64 as f32 / 64.0 * face.scale;
        }
    }

    /// A glyph of the largest atlas with its corner at `left`, `top`: each pixel the mean of the texels under it.
    fn glyph(&mut self, glyph: &Glyph, scale: f32, left: f32, top: f32, colour: Rgb) {
        let atlas = largest();
        let across = weights(left, scale, glyph.w.into());
        let down = weights(top, scale, glyph.h.into());
        for (y, rows) in &down {
            for (x, columns) in &across {
                let mut sum = 0.0;
                for &(v, tall) in rows {
                    let row = (usize::from(glyph.y) + v) * atlas.width as usize + usize::from(glyph.x);
                    for &(u, wide) in columns {
                        sum += f32::from(atlas.coverage[row + u]) * wide * tall;
                    }
                }
                self.over(*x, *y, colour, (sum.round() as u32).min(255));
            }
        }
    }
}

type Weights = smallvec::SmallVec<[(usize, f32); 6]>;

/// For each pixel that `length` texels from `start` reach at `scale`: the texels under it and their shares.
fn weights(start: f32, scale: f32, length: usize) -> Vec<(usize, Weights)> {
    // Under one texel wide, a pixel would skip between texels: it reads a whole one's width around its middle.
    let wide = (1.0 / scale).max(1.0);
    let first = (start - 1.0).floor().max(0.0) as usize;
    let last = (start + length as f32 * scale + 1.0).ceil().max(0.0) as usize;
    (first..last)
        .filter_map(|pixel| {
            let middle = (pixel as f32 + 0.5 - start) / scale;
            let (from, to) = (middle - wide / 2.0, middle + wide / 2.0);
            let texels: Weights = (from.floor().max(0.0) as usize..(to.ceil().max(0.0) as usize).min(length))
                .map(|texel| (texel, (to.min(texel as f32 + 1.0) - from.max(texel as f32)).max(0.0) / wide))
                .collect();
            (!texels.is_empty()).then_some((pixel, texels))
        })
        .collect()
}

fn largest() -> &'static font::Atlas {
    font::atlases().last().expect("the HUD font has a scale")
}

#[derive(Clone, Copy)]
struct Face {
    font: Font,
    scale: f32,
}

impl Face {
    /// `font` at `size` pixels, sized by how tall its capitals and figures are.
    fn new(font: Font, size: f32) -> Self {
        let tall = f32::from(-largest().glyph(font, '0').top).max(1.0);
        Face { font, scale: size * CAPITAL / tall }
    }

    fn width(self, text: &str) -> f32 {
        text.chars().map(|c| largest().glyph(self.font, c).advance_64 as f32 / 64.0 * self.scale).sum()
    }
}

/// Paints `rows` on a grid `columns` characters wide. `opacity` is all of the panel's, `background` the tint's.
pub(super) fn draw(columns: usize, rows: &[Row], kind: Kind, scale: f32, opacity: u8, background: u8) -> Picture {
    let theme = THEME.lock().unwrap_or_else(|error| error.into_inner());
    let (accent, page) = (theme.accent, theme.page);
    drop(theme);
    let px = |v: usize| (v as f32 * scale).round() as usize;
    let (wide, tall) = size(columns, rows, kind);
    let (width, height) = (px(wide).max(1), px(tall).max(1));
    let one = px(1).max(1);
    let ground = f32::from(background) / 255.0;
    let mut paint = Paint::panel(width, height, page, ground);
    if kind == Kind::Menu {
        paint.fill([0, 0, width, px(BAND) - one], LINE, part(0.05 * ground));
        paint.fill([0, px(BAND) - one, width, px(BAND)], LINE, part(0.14));
    }
    paint.rim(accent, scale, one);

    let (across, down) = kind.margins();
    let (left, right) = (px(across), px(wide - across));
    let words = Face::new(Font::Label, TEXT * scale);
    let baseline = |top: usize, tall: usize| ((top as f32 + tall as f32 / 2.0 + TEXT * CAPITAL / 2.0) * scale).round();
    let colour = |span: &Span| if span.colour == HEADING { accent } else { span.colour };
    let mut y = if kind == Kind::Menu { 0 } else { down };
    for (n, row) in rows.iter().enumerate() {
        let tall = kind.tall(n, row);
        match row {
            Row::Text(spans) | Row::Chosen(spans) => {
                if matches!(row, Row::Chosen(_)) {
                    let area = [px(across / 2), px(y), px(wide - across / 2), px(y + tall)];
                    let radius = 7.0 * scale;
                    paint.round(area, radius, accent, part(0.22));
                    paint.outline(area, radius, one as f32, accent, part(0.55));
                    paint.edge(area, radius, px(3).max(one), accent);
                }
                for (place, span) in spans.iter().enumerate() {
                    let text = span.text.trim();
                    let end = span.column + span.text.chars().count();
                    let x = if place > 0 && end + 1 >= columns && kind != Kind::Strip {
                        right as f32 - words.width(text)
                    } else {
                        let lead = span.text.chars().take_while(|&c| c == ' ').count();
                        left as f32 + ((span.column + lead) * CELL) as f32 * scale
                    };
                    paint.text(words, x, baseline(y, tall), text, colour(span));
                }
            }
            Row::Head(spans) => {
                let base = ((y + tall) as f32 - 10.0) * scale;
                let mut x = left as f32;
                for (place, span) in spans.iter().enumerate() {
                    if place == 0 {
                        let figures = !span.text.is_empty() && span.text.chars().all(|c| c.is_ascii_digit());
                        let face = Face::new(if figures { Font::Display } else { Font::Value }, FIGURE * scale);
                        paint.text(face, x, base.round(), &span.text, colour(span));
                        x += face.width(&span.text) + 8.0 * scale;
                    } else if span.column + span.text.chars().count() >= columns {
                        paint.text(words, right as f32 - words.width(&span.text), base.round(), &span.text, colour(span));
                    } else {
                        paint.text(words, x, base.round(), &span.text, colour(span));
                        x += words.width(&span.text) + 8.0 * scale;
                    }
                }
            }
            Row::Rule => paint.fill([left, px(y + tall / 2), right, px(y + tall / 2) + one], LINE, part(0.12)),
            Row::Bars(bars) => {
                let base = y + tall - 3;
                // Whole pixels, so every bar and gap is as wide as the next: at a small scale fewer of the oldest show.
                let step = px(3).max(3);
                let shown = bars.len().min((right - left) / step);
                let mut x = right - shown * step;
                for &(h, colour) in &bars[bars.len() - shown..] {
                    let bar = (usize::from(h) * (tall - 4) / 255).max(usize::from(h > 0));
                    paint.fill([x, px(base - bar), x + step - one, px(base)], colour, 255);
                    x += step;
                }
                paint.fill([left, px(base), right, px(base) + one], LINE, part(0.18));
            }
            Row::Meter { parts, mark, thick } => {
                let (top, bottom) = (px(y + 1), px(y + 1 + thick).max(px(y + 1) + 1));
                paint.fill([left, top, right, bottom], LINE, part(0.16));
                let along = |at: usize| left + at * (right - left) / usize::from(u16::MAX);
                let mut at = 0;
                for &(length, colour) in parts {
                    let next = (at + usize::from(length)).min(usize::from(u16::MAX));
                    paint.fill([along(at), top, along(next), bottom], colour, 255);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(usize::from(*mark)).min(right - one);
                    paint.fill([x, px(y), x + one, px(y + tall)], WHITE, 255);
                }
            }
        }
        y += tall;
    }
    paint.cut(RADIUS * scale);
    if opacity != 255 {
        for pixel in &mut paint.pixels {
            *pixel = pixel.map(|c| ((u16::from(c) * u16::from(opacity) + 127) / 255) as u8);
        }
    }
    Picture { width, height, pixels: paint.pixels }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(column: usize, text: &str) -> Span {
        Span { column, text: text.into(), colour: WHITE }
    }

    #[test]
    fn a_panel_is_see_through_with_clear_corners_solid_text_and_colours_within_their_alpha() {
        for kind in [Kind::Menu, Kind::Card, Kind::Strip] {
            for scale in [0.5, 0.75, 1.0, 1.333, 2.0] {
                let rows = [Row::Text(vec![text(0, "HHHH")]), Row::Chosen(vec![text(0, "Upscaler"), text(16, "Now")]), Row::Rule];
                let p = draw(20, &rows, kind, scale, 255, 255);
                assert_eq!(p.pixels.len(), p.width * p.height);
                assert!(p.pixels.iter().all(|&[r, g, b, a]| r.max(g).max(b) <= a.saturating_add(1)));
                let last = p.pixels.len() - 1;
                for corner in [0, p.width - 1, last + 1 - p.width, last] {
                    assert_eq!(p.pixels[corner], [0; 4], "the corner is the game's");
                }
                assert!(p.pixels.iter().any(|p| p[3] > 240), "text is drawn over the tint");
                let middle = p.pixels[(p.height - 3) * p.width + p.width / 2][3];
                assert!((150..=160).contains(&middle), "{middle}: the tint covers three fifths");
            }
        }
    }

    #[test]
    fn the_chosen_rows_edge_follows_its_round_corners() {
        // Arrange: a box ten pixels in from every side.
        let (area, radius) = ([10, 10, 90, 40], 9.0);
        let mut paint = Paint { width: 100, height: 50, pixels: vec![[0; 4]; 100 * 50] };

        // Act
        paint.edge(area, radius, 4, [255; 3]);

        // Assert
        let at = |x: usize, y: usize| paint.pixels[y * 100 + x][3];
        assert!((10..14).all(|x| at(x, 25) == 255) && at(14, 25) == 0, "four pixels wide in the middle");
        assert_eq!(at(10, 10), 0, "nothing outside the round corner");
        assert!((14..23).any(|x| at(x, 11) > 60), "it runs on along the corner");
        for y in 0..50 {
            for x in 0..100 {
                assert!(f32::from(at(x, y)) <= 255.0 * cover(x, y, area, radius, 0.0) + 1.0, "past the box at {x}, {y}");
            }
        }
    }

    #[test]
    fn opacity_fades_everything_and_background_only_the_tint() {
        let rows = [Row::Text(vec![text(0, "HHHH")])];
        let at = |opacity, background| {
            let p = draw(20, &rows, Kind::Card, 1.0, opacity, background);
            (p.pixels.iter().map(|p| p[3]).max().unwrap(), p.pixels[(p.height - 5) * p.width + p.width / 2][3])
        };
        let (text, tint) = at(255, 255);
        assert_eq!(at(255, 0), (at(255, 0).0, 0));
        assert!(at(255, 0).0 >= text - 6);
        let (faded_text, faded_tint) = at(128, 255);
        assert!(faded_text.abs_diff(text / 2) <= 1 && faded_tint.abs_diff(tint / 2) <= 1);
    }

    #[test]
    fn spans_that_end_at_the_right_edge_are_set_against_it() {
        let ink = |rows: &[Row]| {
            let p = draw(20, rows, Kind::Card, 1.0, 255, 0);
            let lit = |x: usize| (20..p.height - 14).any(|y| p.pixels[y * p.width + x][3] > 128);
            (p.width, (2..p.width - 2).rev().find(|&x| lit(x)).unwrap())
        };
        let (width, end) = ink(&[Row::Text(vec![text(0, "GPU"), text(17, "97%")])]);
        assert!((width - 16 - 3..=width - 16).contains(&end), "{end} of {width}");
    }
}
