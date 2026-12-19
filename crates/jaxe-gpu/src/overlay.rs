//! Panels of text the layer draws over the frame it presents: the settings
//! menu (`jaxe_hle::settings`) in the middle, the performance panel
//! ([`perf`]) in the top left corner, and the pipelines' progress
//! (`crate::pipeline`) in the middle of the top, each shown and hidden on
//! its own.
//! Drawn on the host side, at the output size, after the title's frame is
//! copied into the swap chain's buffer.
//!
//! A panel is opaque. It is drawn into pixels on the processor once per
//! change of its content, into an upload buffer of its own, and each
//! present while it shows copies that buffer into the back buffer
//! (`CopyTextureRegion`), on either path a picture reaches the swap chain
//! by (`Host::present`, and frame generation's own presents). With none
//! shown, the present reads one flag and nothing else is done; nothing runs
//! on the recording threads.

mod drives;
pub use drives::probe_drives;
mod font;
pub mod perf;
mod sensors;
mod temperature;
pub(crate) mod threads;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The additional run-log diagnostics leave F9 and the benchmark counters unchanged.
pub fn hardware_log() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        !matches!(
            std::env::var("JAXE_HARDWARE_LOG").as_deref(),
            Ok("0" | "off" | "false" | "no")
        ) && tracing::enabled!(tracing::Level::INFO)
    })
}

/// The colour of a span of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Text,
    Dim,
    /// A value as it stands.
    Value,
    /// A value fixed elsewhere (by the environment).
    Fixed,
    /// "Takes effect at once".
    Now,
    /// "Takes effect at the next start".
    Later,
    /// A colour of its own (the performance panel's memory pools).
    Rgb([u8; 3]),
}

/// What a row is, which sets its height and its background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Band {
    Plain,
    /// The panel's title row.
    Title,
    /// The row the cursor is on.
    Selected,
    /// A thin row with a line across.
    Rule,
    /// A bar graph across the row, oldest bar first, the newest against
    /// the right margin: each bar's height (255 the row's) and colour.
    /// Its spans are not drawn.
    Bars(Vec<(u8, Tone)>),
    /// A row of two lines' height whose first span is drawn at twice the
    /// size (each of its characters takes two columns); the other spans
    /// stand on its baseline.
    Head,
    /// A thin bar across the row, `thick` pixels high before scaling, a
    /// pixel below the row's top: a dim track, the parts laid on it from
    /// the left (each's length in 65,535ths of the track, and its colour),
    /// and a light mark across the row's height at `mark` (the same
    /// scale). The row is three pixels higher than the bar. Its spans are
    /// not drawn.
    Meter {
        parts: Vec<(u16, [u8; 3])>,
        mark: Option<u16>,
        thick: u8,
    },
}

/// Text at a column of the panel's grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub column: u16,
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub band: Band,
    pub spans: Vec<Span>,
}

/// A panel: rows of spans on a grid `columns` characters wide (what is
/// past the edge is cut).
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub columns: u16,
    pub rows: Vec<Row>,
}

/// A place a panel is drawn at, each with a panel of its own: the middle
/// of the output (the menu's, [`show`]), its top left corner
/// ([`show_in_corner`]) and the middle of its top ([`show_at_top`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Middle = 0,
    Corner = 1,
    Top = 2,
}

const PLACES: [Place; 3] = [Place::Middle, Place::Corner, Place::Top];

/// A place's panel: whether it shows, and the panel with its number (one
/// more at each show, over all places).
struct Slot {
    shown: AtomicBool,
    panel: Mutex<Option<(u64, Panel)>>,
}

static SLOTS: [Slot; 3] = [const {
    Slot {
        shown: AtomicBool::new(false),
        panel: Mutex::new(None),
    }
}; 3];
/// Whether any panel shows: the one thing the present reads while none does.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Held while a place's flag and [`SHOWN`] change together, so that one
/// place hiding does not clear [`SHOWN`] while the other is being shown.
static CHANGING: Mutex<()> = Mutex::new(());
static NUMBER: AtomicU64 = AtomicU64::new(0);

fn put(place: Place, panel: Panel) -> u64 {
    let slot = &SLOTS[place as usize];
    let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    *slot.panel.lock().unwrap_or_else(|e| e.into_inner()) = Some((number, panel));
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    slot.shown.store(true, Ordering::Release);
    SHOWN.store(true, Ordering::Release);
    number
}

fn take_away(place: Place) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    SLOTS[place as usize].shown.store(false, Ordering::Release);
    SHOWN.store(
        SLOTS.iter().any(|s| s.shown.load(Ordering::Acquire)),
        Ordering::Release,
    );
}

/// Shows `panel` in the middle from the next present on, in place of the
/// one shown there.
pub fn show(panel: Panel) {
    put(Place::Middle, panel);
}

/// Shows no panel in the middle from the next present on.
pub fn hide() {
    take_away(Place::Middle);
}

/// Shows `panel` in the top left corner from the next present on, in place
/// of the one shown there.
pub(crate) fn show_in_corner(panel: Panel) {
    put(Place::Corner, panel);
}

/// Which corner the performance panel (F9) sits in: `JAXE_PERF_CORNER` = `top-left` (default),
/// `top-right`, `bottom-left` or `bottom-right` (also `tl`/`tr`/`bl`/`br`). Read once.
fn perf_corner() -> (bool, bool) {
    static AT: std::sync::OnceLock<(bool, bool)> = std::sync::OnceLock::new();
    *AT.get_or_init(|| parse_corner(std::env::var("JAXE_PERF_CORNER").ok().as_deref()))
}

/// `(right, bottom)` for a corner's name; anything else is the top left.
fn parse_corner(v: Option<&str>) -> (bool, bool) {
    match v.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("top-right" | "topright" | "tr") => (true, false),
        Some("bottom-left" | "bottomleft" | "bl") => (false, true),
        Some("bottom-right" | "bottomright" | "br") => (true, true),
        _ => (false, false),
    }
}

/// The top left pixel of a `size` panel `inset` in from the corner `(right, bottom)` of `out`.
/// The caller has checked the panel and its inset fit.
fn corner_at((right, bottom): (bool, bool), out: [u32; 2], size: [u32; 2], inset: u32) -> (u32, u32) {
    let x = if right { out[0].saturating_sub(size[0] + inset) } else { inset };
    let y = if bottom { out[1].saturating_sub(size[1] + inset) } else { inset };
    (x, y)
}

#[cfg(test)]
#[test]
fn perf_corner_places_the_panel_in_each_corner() {
    assert_eq!(parse_corner(None), (false, false));
    assert_eq!(parse_corner(Some("Bottom-Right")), (true, true));
    assert_eq!(parse_corner(Some("tr")), (true, false));
    assert_eq!(parse_corner(Some("nonsense")), (false, false));
    let (out, size) = ([1920, 1080], [300, 100]);
    assert_eq!(corner_at((false, false), out, size, 16), (16, 16));
    assert_eq!(corner_at((true, false), out, size, 16), (1604, 16));
    assert_eq!(corner_at((false, true), out, size, 16), (16, 964));
    assert_eq!(corner_at((true, true), out, size, 16), (1604, 964));
}

/// Shows no panel in the corner from the next present on.
pub(crate) fn hide_corner() {
    take_away(Place::Corner);
}

/// Shows `panel` in the middle of the top from the next present on, in
/// place of the one shown there.
pub(crate) fn show_at_top(panel: Panel) {
    put(Place::Top, panel);
}

/// Shows `panel` in the middle of the top from the next present on and returns
/// its panel number so the caller can later hide only this panel
/// ([`hide_top_if`]).
pub(crate) fn show_at_top_numbered(panel: Panel) -> u64 {
    put(Place::Top, panel)
}

/// Shows no panel at the top from the next present on.
pub(crate) fn hide_top() {
    take_away(Place::Top);
}

/// Shows no panel at the top from the next present on, only if the panel
/// currently stored there is still the one numbered `number`.
pub(crate) fn hide_top_if(number: u64) {
    let slot = &SLOTS[Place::Top as usize];
    let panel = slot.panel.lock().unwrap_or_else(|e| e.into_inner());
    if panel.as_ref().is_some_and(|(n, _)| *n == number) {
        take_away(Place::Top);
    }
}

/// Whether a panel is to be drawn.
pub(crate) fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

/// A cell of the grid before scaling: the smoothed glyph (10 x 18) and a
/// pixel of space on either side and below it.
const CELL_W: u32 = 12;
const GLYPH_H: u32 = 18;
/// Rows' heights before scaling, and the panel's margin.
const ROW_H: u32 = 26;
const TITLE_H: u32 = 34;
const RULE_H: u32 = 12;
const MARGIN: u32 = 20;

/// How a panel is drawn: the scale of its pixels, and its spacing before
/// scaling.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// Pixels of the picture for one before scaling; need not be whole.
    scale: f32,
    /// Around the rows, and between the panel's sides and its text.
    margin: u32,
    /// A plain row's height.
    row: u32,
    /// A line around the panel.
    border: bool,
    /// No panel behind the text: drawn on black, and only the text's pixels are copied out (F3's fps-only mode).
    bare: bool,
}

impl Look {
    /// The settings menu's, at a whole scale.
    fn menu(scale: u32) -> Look {
        Look {
            scale: scale as f32,
            margin: MARGIN,
            row: ROW_H,
            border: true,
            bare: false,
        }
    }

    /// The corner panel's: closer set, with no line around it.
    fn corner(scale: f32) -> Look {
        Look {
            scale,
            margin: 12,
            row: 22,
            border: false,
            bare: false,
        }
    }

    /// A length before scaling, in the picture's pixels.
    fn px(&self, v: u32) -> u32 {
        (v as f32 * self.scale).round() as u32
    }
}

// jaxe's look, shared by the F10 menu and the F9 panel, as the launcher's: its Theme pick (JAXE_THEME): purple
// (purple panels, magenta rim, sunset headings) or red (near-black panels, a red rim and headings).
// Cyan values, orange figures fixed elsewhere, green "at once" in both. The other skins follow [`palette`].
#[derive(Clone, Copy)]
struct Palette {
    background: [u8; 3],
    border: [u8; 3],
    title_band: [u8; 3],
    selected_band: [u8; 3],
    rule: [u8; 3],
    heading: [u8; 3],
    text: [u8; 3],
    dim: [u8; 3],
}

const PURPLE: Palette = Palette {
    background: [38, 16, 64],
    border: [214, 51, 160],
    title_band: [70, 32, 110],
    selected_band: [150, 40, 125],
    rule: [104, 56, 150],
    heading: [255, 176, 84],
    text: [246, 238, 250],
    dim: [196, 172, 214],
};

const RED: Palette = Palette {
    background: [14, 14, 16],
    border: [237, 28, 36],
    title_band: [31, 31, 35],
    selected_band: [92, 22, 28],
    rule: [50, 50, 55],
    heading: [237, 28, 36],
    text: [232, 232, 234],
    dim: [140, 140, 148],
};

/// A colour from the launcher's "#RRGGBB".
fn hex(text: &str) -> Option<[u8; 3]> {
    let t = text.trim().trim_start_matches('#');
    if t.len() != 6 || !t.is_ascii() {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&t[at..at + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// `a` moved `part` of the way to `b`.
fn mix(a: [u8; 3], b: [u8; 3], part: f32) -> [u8; 3] {
    let m = |x: u8, y: u8| {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * part)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])]
}

/// The look of any other skin of the launcher, from its accent and background: the accent for the rim and the
/// headings, the bands and lines the background tinted with it, light text.
fn derived(accent: [u8; 3], background: [u8; 3]) -> Palette {
    let text = [236, 236, 240];
    Palette {
        background,
        border: accent,
        title_band: mix(background, accent, 0.16),
        selected_band: mix(background, accent, 0.32),
        rule: mix(background, accent, 0.26),
        heading: accent,
        text,
        dim: mix(text, background, 0.40),
    }
}

/// F10 > Interface colour: 0 the launcher's skin ([`launched`]), 1 to 8 one of its skins by name (Sunset, Purple,
/// Red, Blue, Green, Gold, Pink, Slate). Read at every drawing, so a pick shows at the menu's next frame.
static COLOUR: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The menu's Interface colour line: `None` (its default) the launcher's skin, else 1 to 8.
pub fn ask_colour(pick: Option<u8>) {
    COLOUR.store(pick.unwrap_or(0).min(8), std::sync::atomic::Ordering::Relaxed);
}

/// The look drawn now: the menu's Interface colour pick, else the launcher's skin.
fn palette() -> Palette {
    match COLOUR.load(std::sync::atomic::Ordering::Relaxed) {
        1 => derived([0xFF, 0x8A, 0x1F], [0x14, 0x0C, 0x08]),
        2 => PURPLE,
        3 => RED,
        4 => derived([0x38, 0xBD, 0xF8], [0x13, 0x1A, 0x24]),
        5 => derived([0x34, 0xD3, 0x99], [0x16, 0x1B, 0x19]),
        6 => derived([0xEA, 0xB3, 0x08], [0x12, 0x12, 0x16]),
        7 => derived([0xEC, 0x48, 0x99], [0x18, 0x0E, 0x26]),
        8 => derived([0xCB, 0xD5, 0xE1], [0x1C, 0x1D, 0x21]),
        _ => *launched(),
    }
}

/// The launcher's skin as it passes it (`JAXE_THEME_ACCENT` and `JAXE_THEME_BG`, each "#RRGGBB"): Purple and Red
/// keep their drawn palettes, every other skin (Midnight, Santos, Gold, Synth, Slate) its own from its colours.
/// Without them, `JAXE_THEME` (red or purple) as before.
fn launched() -> &'static Palette {
    static PICK: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
    PICK.get_or_init(|| {
        let skin = std::env::var("JAXE_THEME_ACCENT")
            .ok()
            .and_then(|a| hex(&a));
        let ground = std::env::var("JAXE_THEME_BG").ok().and_then(|b| hex(&b));
        let red = || {
            std::env::var("JAXE_THEME")
                .ok()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("red"))
        };
        match (skin, ground) {
            (Some([0xFF, 0xA8, 0x46]), Some([0x3A, 0x1A, 0x5C])) => PURPLE,
            (Some([0xED, 0x1C, 0x24]), Some([0x16, 0x16, 0x19])) => RED,
            (Some(accent), Some(background)) => derived(accent, background),
            _ if red() => RED,
            _ => PURPLE,
        }
    })
}

/// The skin's accent (its headings' colour), for a panel's own marks: the F9 panel's "FPS".
pub(crate) fn accent() -> [u8; 3] {
    palette().heading
}

const MARK: [u8; 3] = [236, 236, 238];

fn tone(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Heading => palette().heading,
        Tone::Text => palette().text,
        Tone::Dim => palette().dim,
        Tone::Value => [120, 220, 230],
        Tone::Fixed => [245, 140, 50],
        Tone::Now => [88, 200, 124],
        Tone::Later => [242, 184, 64],
        Tone::Rgb(colour) => colour,
    }
}

fn row_height(band: &Band, look: &Look) -> u32 {
    match band {
        Band::Title => TITLE_H,
        Band::Rule => RULE_H,
        Band::Bars(_) | Band::Head => 2 * look.row,
        Band::Meter { thick, .. } => u32::from(*thick) + 3,
        Band::Plain | Band::Selected => look.row,
    }
}

/// Where the first row starts before scaling: a title row against the
/// border, any other a margin below it.
fn top(panel: &Panel, look: &Look) -> u32 {
    if panel.rows.first().is_some_and(|r| r.band == Band::Title) {
        1
    } else {
        look.margin
    }
}

/// The panel's size in pixels before scaling.
fn size(panel: &Panel, look: &Look) -> (u32, u32) {
    let width = 2 * look.margin + u32::from(panel.columns) * CELL_W;
    let height = top(panel, look)
        + look.margin
        + panel
            .rows
            .iter()
            .map(|r| row_height(&r.band, look))
            .sum::<u32>();
    (width, height)
}

/// The largest whole scale at which the menu's panel fits the output, from
/// one for each 1080 rows of it; 0 if it does not fit at 1.
fn scale(panel: &Panel, width: u32, height: u32) -> u32 {
    let (w, h) = size(panel, &Look::menu(1));
    let mut s = (height / 1080).max(1);
    while s > 0 && (w * s > width || h * s > height) {
        s -= 1;
    }
    s
}

/// A panel drawn: `width` x `height` pixels, RGB, rows top to bottom.
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[u8; 3]>,
}

/// Draws `panel` as `look` has it. An edge is its place before scaling
/// times the look's scale, rounded to a pixel. A glyph's pixels are laid
/// over the picture by how much of each of the picture's they cover, so
/// text keeps its shape at a scale that is not whole; at a whole scale
/// every pixel is covered wholly or not at all.
fn raster(panel: &Panel, look: Look) -> Picture {
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let mut pixels = vec![
        if look.bare {
            [0; 3]
        } else {
            palette().background
        };
        (width * height) as usize
    ];
    let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32, colour: [u8; 3]| {
        let (x0, x1) = (x0.min(width), x1.min(width));
        for y in y0..y1.min(height) {
            let row = (y * width) as usize;
            if x0 < x1 {
                pixels[row + x0 as usize..row + x1 as usize].fill(colour);
            }
        }
    };
    if look.border {
        fill(0, 0, width, one, palette().border);
        fill(0, height - one, width, height, palette().border);
        fill(0, 0, one, height, palette().border);
        fill(width - one, 0, width, height, palette().border);
    }
    let mut y = top(panel, &look);
    // Text, drawn once the bands are down: column, top before scaling, the
    // glyphs' size (1, or 2 for a head row's first span), text, colour.
    let mut texts: Vec<(u32, u32, u32, &str, [u8; 3])> = Vec::new();
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        let (y0, y1) = (px(y), px(y + rh));
        match &row.band {
            Band::Title => fill(one, y0, width - one, y1, palette().title_band),
            Band::Selected => fill(
                px(look.margin / 2),
                y0,
                width - px(look.margin / 2),
                y1,
                palette().selected_band,
            ),
            Band::Rule => {
                let line = px(y + rh / 2);
                fill(
                    px(look.margin),
                    line,
                    width - px(look.margin),
                    line + one,
                    palette().rule,
                );
            }
            Band::Bars(bars) => {
                // A baseline, and the bars standing on it in slots of three
                // (two of bar, one of gap) before scaling.
                let (left, right) = (look.margin, w - look.margin);
                let base = y + rh - 1;
                fill(px(left), px(base), px(right), y1, palette().rule);
                let shown = bars.len().min(((right - left) / 3) as usize);
                let mut x = right - shown as u32 * 3;
                for &(tall, tone_of) in &bars[bars.len() - shown..] {
                    let bar = (u32::from(tall) * (rh - 2) / 255).max(u32::from(tall > 0));
                    fill(px(x), px(base - bar), px(x + 2), px(base), tone(tone_of));
                    x += 3;
                }
                y += rh;
                continue;
            }
            Band::Meter { parts, mark, thick } => {
                let (left, right) = (px(look.margin), px(w - look.margin));
                let (top, bottom) = (px(y + 1), px(y + 1 + u32::from(*thick)));
                let bottom = bottom.max(top + 1);
                fill(left, top, right, bottom, palette().rule);
                let along =
                    |at: u64| left + (at * u64::from(right - left) / u64::from(u16::MAX)) as u32;
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    fill(along(at), top, along(next), bottom, colour);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - one);
                    fill(x, y0, x + one, y1, MARK);
                }
                y += rh;
                continue;
            }
            Band::Plain | Band::Head => {}
        }
        // Glyphs sit in the middle of their row. In a head row the first
        // span's are twice the size and the others stand on its baseline (a
        // glyph's is 14 of its 18 rows down).
        let head = row.band == Band::Head;
        let first = y + rh.saturating_sub(GLYPH_H * if head { 2 } else { 1 }) / 2;
        for (n, span) in row.spans.iter().enumerate() {
            let (big, at) = match (head, n) {
                (true, 0) => (2, first),
                (true, _) => (1, first + 14),
                (false, _) => (1, first),
            };
            texts.push((
                u32::from(span.column),
                at,
                big,
                span.text.as_str(),
                tone(span.tone),
            ));
        }
        y += rh;
    }
    let is_zh_tw = jaxe_core::i18n::language() == "zh-TW";
    for (column, top, big, text, colour) in texts {
        let mut col = column;
        for c in text.chars() {
            let cw = jaxe_core::i18n::char_width(c) as u32 * big;
            if col + cw > u32::from(panel.columns) {
                break;
            }
            if c == ' ' {
                col += cw;
                continue;
            }
            if c.is_ascii() {
                let left = look.margin + col * CELL_W + big;
                // The picture's pixels for one of the glyph's: the glyph's coverage depends on the character
                // and this alone (its corner is a whole pixel), so it is worked out once and kept.
                let k = look.scale * big as f32;
                let (x0, y0) = (px(left), px(top));
                let x1 = px(left + 2 * font::WIDTH as u32 * big).min(width);
                let y1 = px(top + GLYPH_H * big).min(height);
                let shape = glyph_cover(c, k);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let cover = shape.at((x - x0) as usize, (y - y0) as usize);
                        if cover > 0.0 {
                            let at = (y * width + x) as usize;
                            let under = pixels[at];
                            pixels[at] = std::array::from_fn(|n| {
                                (f32::from(under[n])
                                    + (f32::from(colour[n]) - f32::from(under[n])) * cover)
                                    .round() as u8
                            });
                        }
                    }
                }
            } else {
                let left = look.margin + col * CELL_W;
                let (x0, y0) = (px(left), px(top));
                let cell_w_px = px(cw * CELL_W).max(1);
                let cell_h_px = px(GLYPH_H * big).max(1);
                if let Some(mask) = font::rasterize_unicode(c, cell_w_px, cell_h_px, is_zh_tw) {
                    let x1 = (x0 + cell_w_px).min(width);
                    let y1 = (y0 + cell_h_px).min(height);
                    for y in y0..y1 {
                        let my = (y - y0) as usize;
                        for x in x0..x1 {
                            let mx = (x - x0) as usize;
                            let alpha = mask[my * cell_w_px as usize + mx];
                            if alpha > 0 {
                                let cover = f32::from(alpha) / 255.0;
                                let at = (y * width + x) as usize;
                                let under = pixels[at];
                                pixels[at] = std::array::from_fn(|n| {
                                    (f32::from(under[n])
                                        + (f32::from(colour[n]) - f32::from(under[n])) * cover)
                                        .round() as u8
                                });
                            }
                        }
                    }
                }
            }
            col += cw;
        }
    }
    Picture {
        width,
        height,
        pixels,
    }
}

/// A glyph's coverage of the picture's pixels at one scale ([`glyph_cover`]), row by row.
struct Cover {
    width: usize,
    cells: Vec<f32>,
}

impl Cover {
    fn at(&self, x: usize, y: usize) -> f32 {
        if x >= self.width {
            0.0
        } else {
            self.cells.get(y * self.width + x).copied().unwrap_or(0.0)
        }
    }
}

/// The coverage of ASCII `c`'s smoothed glyph over the pixels from its corner, `k` picture pixels to one of
/// the glyph's, kept per character and scale: the same sums the drawing made per pixel before.
fn glyph_cover(c: char, k: f32) -> std::sync::Arc<Cover> {
    use std::collections::HashMap;
    use std::sync::{Arc, OnceLock};
    static SHAPES: OnceLock<Mutex<HashMap<(char, u32), Arc<Cover>>>> = OnceLock::new();
    let shapes = SHAPES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = shapes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(c, k.to_bits()))
    {
        return hit.clone();
    }
    let glyph = font::glyph(c);
    let width = (glyph[0].len() as f32 * k).ceil() as usize + 1;
    let height = (glyph.len() as f32 * k).ceil() as usize + 1;
    let mut cells = vec![0.0f32; width * height];
    for y in 0..height {
        let (v0, v1) = (y as f32 / k, (y + 1) as f32 / k);
        for x in 0..width {
            let (u0, u1) = (x as f32 / k, (x + 1) as f32 / k);
            let mut cover = 0.0f32;
            for gy in (v0 as usize)..glyph.len().min(v1.ceil() as usize) {
                let tall = v1.min(gy as f32 + 1.0) - v0.max(gy as f32);
                for gx in (u0 as usize)..glyph[gy].len().min(u1.ceil() as usize) {
                    if glyph[gy][gx] {
                        cover += tall * (u1.min(gx as f32 + 1.0) - u0.max(gx as f32));
                    }
                }
            }
            cells[y * width + x] = (cover / ((u1 - u0) * (v1 - v0))).clamp(0.0, 1.0);
        }
    }
    let shape = Arc::new(Cover { width, cells });
    shapes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((c, k.to_bits()), shape.clone());
    shape
}

/// How a back buffer's texel is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Texel {
    Rgba8,
    Bgra8,
    Rgb10a2,
    /// Ten bits a channel, PQ on Rec.2020, for an HDR10 back buffer: display
    /// values are placed at paper white.
    Rgb10a2Pq,
    /// Four half floats; the colours are made linear.
    Rgba16f,
}

impl Texel {
    pub(crate) fn bytes(self) -> usize {
        if self == Texel::Rgba16f { 8 } else { 4 }
    }
}

/// An f32 in [0, 1] as an IEEE half (normal values and zero only).
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exp <= 0 {
        return 0;
    }
    ((exp as u16) << 10) | ((bits >> 13) & 0x3FF) as u16
}

/// Writes `picture` into `to`, rows `pitch` bytes apart, as `texel`s.
/// The colours are display values: stored as they are in the eight- and
/// ten-bit formats (which the title's frame fills with display values),
/// made linear for the float one.
///
/// # Safety
/// `to` must be writable for `pitch * picture.height` bytes, and `pitch`
/// at least `picture.width * texel.bytes()`.
pub(crate) unsafe fn encode(picture: &Picture, texel: Texel, to: *mut u8, pitch: usize) {
    let linear = |v: u8| {
        let c = f32::from(v) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    // Each colour is worked out once: a panel has a few hundred colours but
    // hundreds of thousands of pixels, and the HDR10 code took 9 powf a pixel
    // (with HDR on, every F3 refresh was a frame-time spike of tens of ms).
    let linear: [f32; 256] = std::array::from_fn(|v| linear(v as u8));
    let linear = |v: u8| linear[v as usize];
    let white = crate::hdr::paper_white();
    let mut pq_codes: std::collections::HashMap<[u8; 3], u32> = std::collections::HashMap::new();
    for y in 0..picture.height as usize {
        let row = &picture.pixels[y * picture.width as usize..(y + 1) * picture.width as usize];
        // SAFETY: inside the caller's rows.
        let out = unsafe { to.add(y * pitch) };
        for (x, &[r, g, b]) in row.iter().enumerate() {
            // SAFETY: as above; `x` is below the width.
            unsafe {
                match texel {
                    Texel::Rgba8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([r, g, b, 255]),
                    Texel::Bgra8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([b, g, r, 255]),
                    Texel::Rgb10a2 => {
                        let ten = |v: u8| u32::from(v) * 1023 / 255;
                        let v = ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30;
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgb10a2Pq => {
                        // The panel is drawn as SDR display values: decode
                        // its sRGB, place them at paper white in Rec.2020, and
                        // write the PQ code.
                        let v = *pq_codes.entry([r, g, b]).or_insert_with(|| {
                            let (lr, lg, lb) = (linear(r), linear(g), linear(b));
                            let code = |nits: f32| {
                                (crate::hdr::pq_encode_nits(nits) * 1023.0)
                                    .round()
                                    .clamp(0.0, 1023.0) as u32
                            };
                            let r = (0.6274039 * lr + 0.3292830 * lg + 0.0433131 * lb) * white;
                            let g = (0.0690973 * lr + 0.9195404 * lg + 0.0113623 * lb) * white;
                            let b = (0.0163914 * lr + 0.0880133 * lg + 0.8955953 * lb) * white;
                            code(r) | code(g) << 10 | code(b) << 20 | 3 << 30
                        });
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgba16f => {
                        let v = [half(linear(r)), half(linear(g)), half(linear(b)), half(1.0)];
                        out.add(8 * x).cast::<[u16; 4]>().write_unaligned(v);
                    }
                }
            }
        }
    }
}

/// The panel to draw at `place`: its number, its picture and the look it
/// was drawn with (`look_of` gives it, or none if the panel does not fit),
/// unless it is the one numbered `drawn`. Drawn outside the place's lock,
/// which [`show`] takes.
fn picture(
    place: Place,
    drawn: u64,
    look_of: impl FnOnce(&Panel) -> Option<Look>,
) -> Option<(u64, Picture, Look)> {
    let (number, panel) = {
        let panel = SLOTS[place as usize]
            .panel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (number, panel) = panel.as_ref()?;
        if *number == drawn {
            return None;
        }
        (*number, panel.clone())
    };
    let look = look_of(&panel)?;
    Some((number, raster(&panel, look), look))
}

pub(crate) use copy::record;

/// The copy of the drawn panel into the back buffer (D3D12).
mod copy {
    use std::sync::Mutex;

    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    use super::{Look, PLACES, Panel, Place, SLOTS, Texel, encode, picture, scale, size};

    /// A place's drawn panel: an upload buffer laid out as a texture of the
    /// back buffer's format, for one output, and the number of the panel in
    /// it. A changed panel is drawn into a new buffer; the one before lives
    /// on with the lists that copy from it.
    struct Drawn {
        output: (u32, u32, i32),
        buffer: Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
        number: u64,
        /// How far the picture stands in from the output's edges (the
        /// corner's panel).
        inset: u32,
        /// A bare picture's text as runs of pixels (row, first, past last): only these are copied, so the frame
        /// shows between the letters.
        runs: Vec<(u32, u32, u32)>,
    }

    /// Between the corner's panel and the output's edges, before scaling.
    const CORNER_INSET: u32 = 16;

    /// The scale the corner's panel is drawn at: the monitor's scale for
    /// text (its DPI over 96) times how much the picture is stretched into
    /// the window, so that the panel is as large on the screen as the
    /// system's setting asks of text. At 96 DPI it is 3/4: the font's lines
    /// are 18 pixels, a little above the system's own text. In eighths, so
    /// that the panel's edges fall the same from one drawing to the next.
    fn corner_scale(back_height: u32) -> f32 {
        const AT_96_DPI: f32 = 0.75;
        let (dpi, client_height) = crate::host::shown_dpi().unwrap_or((96, back_height));
        let stretch = if client_height > 0 {
            back_height as f32 / client_height as f32
        } else {
            1.0
        };
        ((dpi as f32 / 96.0 * AT_96_DPI * stretch * 8.0).round() / 8.0).clamp(0.5, 4.0)
    }

    static DRAWN: [Mutex<Option<Drawn>>; 3] = [const { Mutex::new(None) }; 3];

    fn texel(format: DXGI_FORMAT) -> Option<Texel> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM => Texel::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM => Texel::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM => Texel::Rgb10a2,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
            _ => return None,
        })
    }

    /// Records into `list` the copies of the panels shown into `back` (in
    /// the copy-destination state, `width` x `height` of `format`), drawing
    /// a panel first if it changed. Returns the buffers copied from, which
    /// the caller keeps until the list has run; `None` if nothing was
    /// recorded.
    pub(crate) fn record(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<Vec<ID3D12Resource>> {
        let texel = texel(format)?;
        // A ten-bit HDR10 back buffer holds PQ, so the panel's SDR values
        // are placed at paper white instead of written as PQ codes.
        let texel = if crate::hdr::hdr_active() && texel == Texel::Rgb10a2 {
            Texel::Rgb10a2Pq
        } else {
            texel
        };
        let buffers: Vec<ID3D12Resource> = PLACES
            .iter()
            .filter(|&&place| {
                SLOTS[place as usize]
                    .shown
                    .load(std::sync::atomic::Ordering::Acquire)
            })
            .filter_map(|&place| record_one(host, list, back, format, texel, width, height, place))
            .collect();
        (!buffers.is_empty()).then_some(buffers)
    }

    /// [`record`] for the panel at `place`.
    #[allow(clippy::too_many_arguments)]
    fn record_one(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        texel: Texel,
        width: u32,
        height: u32,
        place: Place,
    ) -> Option<ID3D12Resource> {
        let mut drawn = DRAWN[place as usize]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let output = (width, height, format.0);
        if drawn.as_ref().is_some_and(|d| d.output != output) {
            *drawn = None;
        }
        let d = drawn.get_or_insert_with(|| Drawn {
            output,
            buffer: None,
            number: 0,
            inset: 0,
            runs: Vec::new(),
        });
        let look_of = |panel: &Panel| match place {
            Place::Middle => {
                let s = scale(panel, width, height);
                (s > 0).then(|| Look::menu(s))
            }
            Place::Corner | Place::Top => {
                let look = Look {
                    bare: place == Place::Corner && super::perf::fps_only(),
                    ..Look::corner(corner_scale(height))
                };
                let (w, h) = size(panel, &look);
                (look.px(w + 2 * CORNER_INSET) <= width && look.px(h + 2 * CORNER_INSET) <= height)
                    .then_some(look)
            }
        };
        if let Some((number, picture, look)) = picture(place, d.number, look_of) {
            let pitch = (picture.width as u64 * texel.bytes() as u64)
                .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
            let (resource, data) = host.upload_buffer(
                crate::hostmem::Pool::Upload,
                pitch * u64::from(picture.height),
            )?;
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: picture.width,
                    Height: picture.height,
                    Depth: 1,
                    RowPitch: pitch as u32,
                },
            };
            // SAFETY: the new buffer, mapped, is `pitch` bytes a row for the
            // picture's rows, and nothing reads it yet.
            unsafe { encode(&picture, texel, data, pitch as usize) };
            d.buffer = Some((resource, footprint));
            d.number = number;
            d.inset = if place == Place::Middle {
                0
            } else {
                look.px(CORNER_INSET)
            };
            d.runs.clear();
            if look.bare {
                for y in 0..picture.height {
                    let row = &picture.pixels
                        [(y * picture.width) as usize..((y + 1) * picture.width) as usize];
                    let mut x = 0;
                    while x < picture.width {
                        if row[x as usize] == [0; 3] {
                            x += 1;
                            continue;
                        }
                        let start = x;
                        while x < picture.width && row[x as usize] != [0; 3] {
                            x += 1;
                        }
                        d.runs.push((y, start, x));
                    }
                }
            }
        }
        let (buffer, footprint) = d.buffer.as_ref()?;
        let f = footprint.Footprint;
        let inset = d.inset;
        if f.Width + inset > width || f.Height + inset > height {
            return None;
        }
        let (x, y) = match place {
            Place::Middle => ((width - f.Width) / 2, (height - f.Height) / 2),
            Place::Corner => super::corner_at(super::perf_corner(), [width, height], [f.Width, f.Height], inset),
            Place::Top => ((width - f.Width) / 2, inset),
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: *footprint,
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(back) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        // SAFETY: an open list; the back buffer is a copy destination and
        // holds the footprint at (x, y); the caller keeps the buffer until
        // the list has run.
        if d.runs.is_empty() {
            unsafe { list.CopyTextureRegion(&to, x, y, 0, &from, None) };
        }
        // ponytail: one copy per run of text pixels (a few hundred small copies); a blending draw if it ever shows.
        for &(row, x0, x1) in &d.runs {
            let src = D3D12_BOX {
                left: x0,
                top: row,
                front: 0,
                right: x1,
                bottom: row + 1,
                back: 1,
            };
            // SAFETY: as above; the box lies inside the footprint.
            unsafe { list.CopyTextureRegion(&to, x + x0, y + row, 0, &from, Some(&src)) };
        }
        Some(buffer.clone())
    }
}
