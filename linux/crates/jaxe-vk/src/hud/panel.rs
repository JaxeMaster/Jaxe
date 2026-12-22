//! The performance panel's and the F10 menu's drawing: rows of coloured text, bars and meters on a character grid, drawn on the
//! processor in jaxe's red and black.

use super::panel_font as font;

pub(super) type Rgb = [u8; 3];

pub(super) const HEADING: Rgb = [230, 38, 70];
pub(super) const TEXT: Rgb = [245, 242, 242];
pub(super) const DIM: Rgb = [180, 171, 174];
pub(super) const VALUE: Rgb = [250, 226, 214];
pub(super) const CYAN: Rgb = [120, 220, 230];
pub(super) const ORANGE: Rgb = [245, 140, 50];
pub(super) const PINK: Rgb = [240, 90, 160];
pub(super) const WHITE: Rgb = [236, 236, 238];
pub(super) const GREEN: Rgb = [132, 204, 148];
const GROUND: Rgb = [13, 12, 14];
const RIM: Rgb = [209, 20, 48];
const RULE: Rgb = [50, 43, 46];
const CHOSEN: Rgb = [74, 18, 30];

pub(super) struct Span {
    pub column: usize,
    pub text: String,
    pub colour: Rgb,
}

pub(super) enum Row {
    Text(Vec<Span>),
    /// A line of text on a leaning slab, lit from above: the menu's cursor.
    Chosen(Vec<Span>),
    /// Two lines tall, its first span at twice the size and the others on its baseline.
    Head(Vec<Span>),
    /// Each bar's height (255 the row's) and colour, oldest first, the newest against the right margin.
    Bars(Vec<(u8, Rgb)>),
    /// Parts (65,535ths of the width) laid from the left on a dim track, with a light mark across it.
    Meter { parts: Vec<(u16, Rgb)>, mark: Option<u16>, thick: usize },
    Rule,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Style {
    /// The text alone, with a dark edge, over the picture.
    Bare,
    /// One line with a narrow margin.
    Strip,
    Card,
}

pub(super) struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<Rgb>,
    /// 0 where the game's picture shows: the rounded corners, and around a bare panel's text.
    pub alpha: Vec<u8>,
    /// 255 where a pixel is still the panel's ground.
    pub surface: Vec<u8>,
}

const CELL_W: usize = 12;
const GLYPH_H: usize = 18;
const ROW_H: usize = 22;

/// Draws `rows` on a grid `columns` characters wide. An edge is its place before scaling times `scale`, rounded.
pub(super) fn draw(columns: usize, rows: &[Row], style: Style, scale: f32) -> Picture {
    let (margin, radius) = match style {
        Style::Bare => (12, 0),
        Style::Strip => (6, 4),
        Style::Card => (12, 8),
    };
    let px = |v: usize| (v as f32 * scale).round() as usize;
    let tall = |row: &Row| match row {
        Row::Text(_) | Row::Chosen(_) => ROW_H,
        Row::Head(_) | Row::Bars(_) => 2 * ROW_H,
        Row::Meter { thick, .. } => thick + 3,
        Row::Rule => 12,
    };
    let inner = 2 * margin + columns * CELL_W;
    let (width, height) = (px(inner).max(1), px(2 * margin + rows.iter().map(tall).sum::<usize>()).max(1));
    let one = px(1).max(1);
    // A soft fall from a touch of the rim's colour at the top to the plain ground below.
    let ground: Vec<Rgb> = (0..height)
        .map(|y| if style == Style::Bare { [0; 3] } else { mix(GROUND, RIM, 0.07 * (1.0 - y as f32 / height as f32)) })
        .collect();
    let mut pixels: Vec<Rgb> = ground.iter().flat_map(|&g| std::iter::repeat_n(g, width)).collect();
    // Where a figure, a line or a bar was drawn.
    let mut drawn = vec![0u8; width * height];
    let mut fill = |x0: usize, y0: usize, x1: usize, y1: usize, colour: Rgb| {
        let (x0, x1) = (x0.min(width), x1.min(width));
        for y in y0..y1.min(height) {
            if x0 < x1 {
                pixels[y * width + x0..y * width + x1].fill(colour);
                drawn[y * width + x0..y * width + x1].fill(255);
            }
        }
    };
    if style == Style::Card {
        fill(0, 0, width, px(3).max(one), HEADING);
    }
    let mut texts = Vec::new();
    let mut y = margin;
    let (left, right) = (px(margin), px(inner - margin));
    for row in rows {
        let rh = tall(row);
        match row {
            Row::Text(spans) | Row::Chosen(spans) => {
                if matches!(row, Row::Chosen(_)) {
                    let (y0, y1) = (px(y), px(y + rh));
                    let (from, to) = (px(margin / 2), px(inner - margin / 2));
                    for yy in y0..y1 {
                        let down = (yy - y0) as f32 / (y1 - y0) as f32;
                        let x0 = from + (y1 - 1 - yy) / 3;
                        fill(x0, yy, to - (yy - y0) / 3, yy + 1, mix(HEADING, CHOSEN, 0.72 + 0.28 * down));
                        fill(x0, yy, x0 + px(3).max(one), yy + 1, HEADING);
                    }
                }
                let top = y + (ROW_H - GLYPH_H) / 2;
                texts.extend(spans.iter().map(|s| (s, top, 1)));
            }
            Row::Head(spans) => {
                let top = y + (rh - 2 * GLYPH_H) / 2;
                // A glyph's baseline is 14 of its 18 rows down.
                texts.extend(spans.iter().enumerate().map(|(n, s)| if n == 0 { (s, top, 2) } else { (s, top + 14, 1) }));
            }
            Row::Rule => fill(left, px(y + rh / 2), right, px(y + rh / 2) + one, RULE),
            Row::Bars(bars) => {
                let base = y + rh - 1;
                fill(left, px(base), right, px(y + rh), RULE);
                let shown = bars.len().min(columns * CELL_W / 3);
                let mut x = inner - margin - shown * 3;
                for &(h, colour) in &bars[bars.len() - shown..] {
                    let bar = (usize::from(h) * (rh - 2) / 255).max(usize::from(h > 0));
                    fill(px(x), px(base - bar), px(x + 2), px(base), colour);
                    x += 3;
                }
            }
            Row::Meter { parts, mark, thick } => {
                let (top, bottom) = (px(y + 1), px(y + 1 + thick).max(px(y + 1) + 1));
                fill(left, top, right, bottom, RULE);
                let along = |at: usize| left + at * (right - left) / usize::from(u16::MAX);
                let mut at = 0;
                for &(len, colour) in parts {
                    let next = (at + usize::from(len)).min(usize::from(u16::MAX));
                    fill(along(at), top, along(next), bottom, colour);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(usize::from(*mark)).min(right - one);
                    fill(x, px(y), x + one, px(y + rh), WHITE);
                }
            }
        }
        y += rh;
    }
    for (span, top, big) in texts {
        for (i, c) in span.text.chars().enumerate() {
            let column = span.column + i * big;
            if column + big > columns {
                break;
            }
            if c == ' ' {
                continue;
            }
            let (x0, y0) = (px(margin + column * CELL_W + big), px(top));
            for (dx, dy, cover) in glyph_cover(c, scale * big as f32) {
                let (x, y) = (x0 + dx, y0 + dy);
                if x < width && y < height {
                    let at = y * width + x;
                    pixels[at] = mix(pixels[at], span.colour, cover);
                    drawn[at] = drawn[at].max((cover * 255.0).round() as u8);
                }
            }
        }
    }
    let surface = drawn.iter().map(|&d| 255 - d).collect();
    let alpha = if style == Style::Bare { edged(&drawn, width) } else { rounded(width, height, px(radius)) };
    Picture { width, height, pixels, alpha, surface }
}

fn mix(a: Rgb, b: Rgb, part: f32) -> Rgb {
    std::array::from_fn(|n| (f32::from(a[n]) + (f32::from(b[n]) - f32::from(a[n])) * part).round() as u8)
}

/// The pixels a glyph `k` times its size covers, each with how much of it.
fn glyph_cover(c: char, k: f32) -> Vec<(usize, usize, f32)> {
    let glyph = font::glyph(c);
    let mut out = Vec::new();
    for y in 0..(glyph.len() as f32 * k).ceil() as usize {
        let (v0, v1) = (y as f32 / k, (y + 1) as f32 / k);
        for x in 0..(glyph[0].len() as f32 * k).ceil() as usize {
            let (u0, u1) = (x as f32 / k, (x + 1) as f32 / k);
            let mut cover = 0.0;
            for gy in v0 as usize..glyph.len().min(v1.ceil() as usize) {
                let tall = v1.min(gy as f32 + 1.0) - v0.max(gy as f32);
                for gx in u0 as usize..glyph[gy].len().min(u1.ceil() as usize) {
                    if glyph[gy][gx] {
                        cover += tall * (u1.min(gx as f32 + 1.0) - u0.max(gx as f32));
                    }
                }
            }
            if cover > 0.0 {
                out.push((x, y, (cover * k * k).min(1.0)));
            }
        }
    }
    out
}

/// The text and a one-pixel edge around it.
fn edged(drawn: &[u8], width: usize) -> Vec<u8> {
    let lit = |at: Option<usize>| at.and_then(|at| drawn.get(at)).is_some_and(|&d| d >= 64);
    (0..drawn.len())
        .map(|i| {
            let near = [Some(i), i.checked_sub(1), Some(i + 1), i.checked_sub(width), Some(i + width)];
            if near.into_iter().any(lit) { 255 } else { 0 }
        })
        .collect()
}

/// All of a `width` x `height` panel but what lies outside a quarter circle of `r` pixels at each corner.
fn rounded(width: usize, height: usize, r: usize) -> Vec<u8> {
    let mut alpha = vec![255; width * height];
    let r = r.min(width / 2).min(height / 2);
    for dy in 0..r {
        for dx in 0..r {
            let (fx, fy) = ((r - dx) as f32 - 0.5, (r - dy) as f32 - 0.5);
            if fx.hypot(fy) > r as f32 {
                for (x, y) in [(dx, dy), (width - 1 - dx, dy), (dx, height - 1 - dy), (width - 1 - dx, height - 1 - dy)] {
                    alpha[y * width + x] = 0;
                }
            }
        }
    }
    alpha
}
