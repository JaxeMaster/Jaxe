//! Panels of text the layer draws over the frame it presents: the settings
//! menu (`jaxe_hle::settings`) in the middle, the performance panel
//! ([`perf`]) in the top left corner, and the pipelines' progress
//! (`crate::pipeline`) in the middle of the top, each shown and hidden on
//! its own.
//! Drawn on the host side, at the output size, after the title's frame is
//! copied into the swap chain's buffer.
//!
//! A panel is drawn into pixels on the processor once per change of its
//! content, into an upload buffer of its own. It is glass ([`glass`]) where
//! the back buffer allows: each present while it shows lays it over the
//! frame blurred behind it. Else it is opaque, and each present copies that
//! buffer into the back buffer (`CopyTextureRegion`). Either way on either
//! path a picture reaches the swap chain by (`Host::present`, and frame
//! generation's own presents). With none
//! shown, the present reads one flag and nothing else is done; nothing runs
//! on the recording threads.

mod drives;
pub use drives::probe_drives;
mod font;
mod glass;
mod pcie;
pub(crate) use pcie::interface_node;
pub mod perf;
pub mod radio;
mod sensors;
mod temperature;
pub(crate) mod threads;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The additional run-log diagnostics leave F1 and the benchmark counters unchanged.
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
    /// A single, horizontally centered notification.
    Notice,
    /// "Takes effect at the next start".
    Later,
    /// A colour of its own (the performance panel's memory pools).
    Rgb([u8; 3]),
    /// The page's tab: dark text on a pill of the accent.
    Tab,
    /// A key's name in the hints: an outlined cap.
    Key,
    /// When a change takes effect, as a pill of its tone: at once, at the next start, fixed elsewhere.
    NowTag,
    LaterTag,
    FixedTag,
    /// The shapes below are drawn over the span's columns (its text, spaces, gives the width) and no text.
    /// A value's box.
    Field,
    /// A switch, on or off, against the span's right edge.
    Switch(bool),
    /// A track filled from the left, in 65,535ths.
    Slider(u16),
    /// Which of a value's choices it is, as a row of dashes under the middle of the span's columns: the choice
    /// in the high byte, how many there are in the low.
    Dots(u16),
    /// A card behind rows, over the span's columns: the rows from the one marked `first` to the one marked
    /// `last`.
    Card { first: bool, last: bool },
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
    /// A filled line graph across a row of three lines' height, oldest point first, the newest at the right
    /// margin: each point's height (255 the row's), and the heights that have a line and a label at the left.
    Curve {
        points: Vec<u8>,
        marks: Vec<(u8, &'static str)>,
    },
    /// A row of two lines' height whose first span is drawn at twice the
    /// size (each of its characters takes two columns); the other spans
    /// stand on its baseline.
    Head,
    /// FPS-only counter, laid out like a head but copied without a background.
    Counter,
    /// One line of performance figures with a narrow margin.
    Strip,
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
    /// Blank room this many pixels high before scaling (a menu page kept as high as the others). Its spans are
    /// not drawn.
    Gap(u16),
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
#[repr(usize)]
enum Place {
    Middle = 0,
    Corner = 1,
    Top = 2,
    Radio = 3 + perf::ITEMS.len(),
}

const PLACES: [Place; 4] = [Place::Radio, Place::Middle, Place::Corner, Place::Top];

/// A place's panel: whether it shows, and the panel with its number (one
/// more at each show, over all places).
struct Slot {
    shown: AtomicBool,
    panel: Mutex<Option<(u64, Panel)>>,
}

const SLOT_COUNT: usize = Place::Radio as usize + 1;
static SLOTS: [Slot; SLOT_COUNT] = [const {
    Slot {
        shown: AtomicBool::new(false),
        panel: Mutex::new(None),
    }
}; SLOT_COUNT];
/// Whether any panel shows: the one thing the present reads while none does.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Held while a place's flag and [`SHOWN`] change together, so that one
/// place hiding does not clear [`SHOWN`] while the other is being shown.
static CHANGING: Mutex<()> = Mutex::new(());
static NUMBER: AtomicU64 = AtomicU64::new(0);

fn put(place: Place, panel: Panel) -> u64 {
    put_at(place as usize, panel)
}

fn put_at(index: usize, panel: Panel) -> u64 {
    let slot = &SLOTS[index];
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

/// Which corner the performance panel (F1) sits in: `JAXE_PERF_CORNER` = `top-left` (default),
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
    clear_parts(0);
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

pub(crate) fn notice(text: &str) -> u64 {
    show_at_top_numbered(notice_panel(text))
}

/// Dropping the owner clears its notice, leaving any newer panel intact.
pub struct Notice(u64);

impl Notice {
    pub fn show(text: &str) -> Self {
        Self(notice(text))
    }
}

impl Drop for Notice {
    fn drop(&mut self) {
        hide_top_if(self.0);
    }
}

fn notice_panel(text: &str) -> Panel {
    Panel {
        columns: jaxe_core::i18n::display_width(text) as u16,
        rows: vec![Row {
            band: Band::Plain,
            spans: vec![Span {
                column: 0,
                text: text.to_owned(),
                tone: Tone::Notice,
            }],
        }],
    }
}

/// Publish immediately, so rapid changes always leave the newest value on screen.
pub fn flash(text: &str) {
    let id = notice(text);
    if std::thread::Builder::new()
        .name("jaxe notice".into())
        .spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            hide_top_if(id);
        })
        .is_err()
    {
        hide_top_if(id);
    }
}

#[cfg(windows)]
#[test]
#[ignore = "requires installed Japanese, Korean and Chinese Windows fonts"]
fn unicode_notice_has_distinct_glyphs_in_both_overlay_styles() {
    for (a, b) in [('あ', 'い'), ('한', '글'), ('中', '文'), ('聽', '風')] {
        let panel = notice_panel(&format!("{a}{b}"));
        assert_eq!(panel.columns, 4);
        let mask = |c| font::rasterize_unicode(c, 36, 32, false).unwrap();
        let line = |c: char| font::line(&c.to_string(), 32, false).unwrap();
        for (left, right) in [
            (mask(a), mask(b)),
            (line(a).cover.clone(), line(b).cover.clone()),
        ] {
            assert!(left.iter().any(|&v| v != 0) && right.iter().any(|&v| v != 0));
            assert!(left != right, "missing distinct glyphs for {a} and {b}");
        }
    }
}

#[test]
fn camera_notice_centers_proportional_text_without_moving_right_aligned_values() {
    for label in [
        "Driving camera auto-center - Auto (1.5 s)",
        "Camera off",
        "Camera on",
    ] {
        let mut panel = notice_panel(label);
        for scale in [0.75, 1.0, 1.5] {
            let mut look = Look::corner(scale);
            look.glass = true;
            let margins = |panel: &Panel| {
                let pic = raster(panel, look);
                let mut left = pic.width;
                let mut right = 0;
                for (i, p) in pic.pixels.iter().enumerate() {
                    if p[1] > 110
                        && p[1] > p[0].saturating_add(35)
                        && p[1] > p[2].saturating_add(25)
                    {
                        let x = i as u32 % pic.width;
                        left = left.min(x);
                        right = right.max(x);
                    }
                }
                assert!(left < right);
                (left, pic.width - right - 1)
            };
            let (left, right) = margins(&panel);
            assert!(
                left.abs_diff(right) <= 5,
                "{label} at {scale}: {left} vs {right}"
            );
            let saved = panel.rows[0].spans[0].tone;
            panel.rows[0].spans[0].tone = Tone::Now;
            let (left, right) = margins(&panel);
            assert!(left > right + 5);
            panel.rows[0].spans[0].tone = saved;
        }
    }
}

// Keep each test's top panel until its asynchronous draw or expiry has finished.
#[cfg(test)]
static TOP_PANEL_TEST: Mutex<()> = Mutex::new(());

#[test]
fn latest_flash_replaces_the_previous_notice_and_expires() {
    let _top = TOP_PANEL_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let top = &SLOTS[Place::Top as usize];
    let local = Notice::show("Local station");
    assert!(top.shown.load(Ordering::Acquire));
    drop(local);
    assert!(!top.shown.load(Ordering::Acquire));
    let old = Notice::show("Screenshot saved");
    let label = jaxe_core::i18n::text("menu.camera.auto");
    let start = std::time::Instant::now();
    flash(label);
    drop(old);
    assert!(top.shown.load(Ordering::Acquire));
    {
        let held = top.panel.lock().unwrap();
        let (_, panel) = held.as_ref().unwrap();
        assert_eq!(panel.rows[0].spans[0].text, label);
        assert_eq!(
            usize::from(panel.columns),
            jaxe_core::i18n::display_width(label)
        );
        let image = raster(panel, Look::corner(1.0));
        assert!(image.pixels.windows(2).any(|p| p[0] != p[1]));
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while top.shown.load(Ordering::Acquire) {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Catch immediate removal even if the label assertions won the race.
    // Leave room for timer granularity around the two-second expiry.
    assert!(start.elapsed() >= std::time::Duration::from_millis(1900));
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
const ROW_H: u32 = 32;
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
    /// Only the text pixels are copied out in F1's FPS-only mode.
    bare: bool,
    /// See-through: the panel's tint and marks are laid over the frame blurred behind it (`glass`), its
    /// corners round; else it is opaque and square.
    glass: bool,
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
            glass: false,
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
            glass: false,
        }
    }

    // The F1 mode can change after the sampler publishes a panel. Style
    // the rows being drawn, even if a newer mode has been requested.
    fn performance(scale: f32, panel: &Panel) -> Look {
        let mut look = Self::corner(scale);
        match panel.rows.first().map(|row| &row.band) {
            Some(Band::Counter) => look.bare = true,
            Some(Band::Strip) => look.margin = 6,
            _ => {}
        }
        look
    }

    /// A length before scaling, in the picture's pixels.
    fn px(&self, v: u32) -> u32 {
        (v as f32 * self.scale).round() as u32
    }
}

// jaxe's look, shared by the F10 menu and the F1 panel, as the launcher's: its Theme pick (JAXE_THEME): purple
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
/// Without them, red and black, or `JAXE_THEME=purple`.
fn launched() -> &'static Palette {
    static PICK: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
    PICK.get_or_init(|| {
        let skin = std::env::var("JAXE_THEME_ACCENT")
            .ok()
            .and_then(|a| hex(&a));
        let ground = std::env::var("JAXE_THEME_BG").ok().and_then(|b| hex(&b));
        let purple = || {
            std::env::var("JAXE_THEME")
                .ok()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("purple"))
        };
        match (skin, ground) {
            (Some([0xFF, 0xA8, 0x46]), Some([0x3A, 0x1A, 0x5C])) => PURPLE,
            (Some([0xED, 0x1C, 0x24]), Some([0x16, 0x16, 0x19])) => RED,
            (Some(accent), Some(background)) => derived(accent, background),
            _ if purple() => PURPLE,
            _ => RED,
        }
    })
}

/// The skin's accent (its headings' colour), for a panel's own marks: the F1 panel's "FPS".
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
        Tone::Now | Tone::Notice => [88, 200, 124],
        Tone::Later => [242, 184, 64],
        Tone::Rgb(colour) => colour,
        Tone::Tab => palette().heading,
        Tone::Key => palette().text,
        Tone::NowTag => [88, 200, 124],
        Tone::LaterTag => [242, 184, 64],
        Tone::FixedTag => [245, 140, 50],
        Tone::Field | Tone::Switch(_) | Tone::Slider(_) | Tone::Dots(_) | Tone::Card { .. } => palette().text,
    }
}

fn row_height(band: &Band, look: &Look) -> u32 {
    match band {
        Band::Title => TITLE_H,
        Band::Rule => RULE_H,
        Band::Bars(_) | Band::Head | Band::Counter => 2 * look.row,
        Band::Curve { .. } => 3 * look.row,
        Band::Meter { thick, .. } => u32::from(*thick) + 3,
        Band::Gap(high) => u32::from(*high),
        Band::Plain | Band::Selected | Band::Strip => look.row,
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

/// The menu panel's height before scaling (what [`Band::Gap`] counts in).
pub fn menu_height(panel: &Panel) -> u32 {
    size(panel, &Look::menu(1)).1
}

/// Prefer whole scales at 1080p and above. Smaller outputs still need to show
/// the entire menu while it captures input, including at 1280x720.
fn menu_look(panel: &Panel, width: u32, height: u32) -> Option<Look> {
    let mut look = Look::menu(1);
    let (w, h) = size(panel, &look);
    let fit = (width as f32 / w as f32).min(height as f32 / h as f32);
    look.scale = if fit < 1.0 {
        fit
    } else {
        fit.floor().min((height / 1080).max(1) as f32)
    };
    (look.scale > 0.0).then_some(look)
}

// Back buffer dimensions can differ from the title window's client area.
static MENU_OUTPUT: AtomicU64 = AtomicU64::new(0);

/// Client-pixel bounds of the requested track and its row in the centred menu.
/// Use the same fit, row heights and column spacing as the rasterizer.
pub fn menu_slider_rect(row: usize, column: u16, (w, h): (i32, i32)) -> Option<[i32; 4]> {
    let slot = &SLOTS[Place::Middle as usize];
    let held = slot.panel.lock().unwrap_or_else(|e| e.into_inner());
    let (_, panel) = held.as_ref()?;
    let output = MENU_OUTPUT.load(Ordering::Relaxed);
    let (ow, oh) = if output == 0 {
        (u32::try_from(w).ok()?, u32::try_from(h).ok()?)
    } else {
        ((output >> 32) as u32, output as u32)
    };
    let look = menu_look(panel, ow, oh)?;
    let line = panel.rows.get(row)?;
    let track = line
        .spans
        .iter()
        .find(|s| s.column == column && matches!(s.tone, Tone::Slider(_)))?;
    let (width, height) = size(panel, &look);
    let client = |v: u32, extent: u32, pixels: i32, total: u32| {
        let start = total.saturating_sub(look.px(extent)) / 2;
        ((start + look.px(v)) as f32 * pixels as f32 / total as f32).round() as i32
    };
    let x = |v| client(v, width, w, ow);
    let y = |v| client(v, height, h, oh);
    let left = look.margin + u32::from(column) * CELL_W;
    let right = left + jaxe_core::i18n::display_width(&track.text) as u32 * CELL_W;
    let start = top(panel, &look)
        + panel.rows[..row]
            .iter()
            .map(|r| row_height(&r.band, &look))
            .sum::<u32>();
    Some([
        x(left),
        y(start),
        x(right),
        y(start + row_height(&line.band, &look)),
    ])
}

/// A panel drawn: `width` x `height` pixels, rows top to bottom, each its colour premultiplied by its cover
/// (display values) and the cover. An opaque picture's pixels are all covered; a glass one's are laid over
/// the frame blurred behind it.
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[u8; 4]>,
    pub(crate) glass: bool,
}

/// How much of the pixel at (`px`, `py`) (its centre) a box from (`x0`, `y0`) to (`x1`, `y1`) with corners of
/// radius `r` covers, 0 to 1: the box's distance field, a pixel wide at its edge.
fn round_cover(px: f32, py: f32, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32) -> f32 {
    let (hx, hy) = ((x1 - x0) / 2.0, (y1 - y0) / 2.0);
    if hx <= 0.0 || hy <= 0.0 {
        return 0.0;
    }
    let r = r.min(hx).min(hy).max(0.0);
    let qx = (px - (x0 + hx)).abs() - (hx - r);
    let qy = (py - (y0 + hy)).abs() - (hy - r);
    let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
    (0.5 - d).clamp(0.0, 1.0)
}

/// The picture being drawn: premultiplied colours (display values) with their cover.
struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<[u8; 4]>,
}

impl Canvas {
    /// Lays `colour` over the pixel at `at`, covering `a` of it.
    fn over(&mut self, at: usize, colour: [u8; 3], a: f32) {
        if a <= 0.0 {
            return;
        }
        let p = &mut self.pixels[at];
        if a >= 1.0 {
            *p = [colour[0], colour[1], colour[2], 255];
            return;
        }
        let k = 1.0 - a;
        for n in 0..3 {
            p[n] = (f32::from(colour[n]) * a + f32::from(p[n]) * k).round() as u8;
        }
        p[3] = (255.0 * a + f32::from(p[3]) * k).round() as u8;
    }

    /// A box of whole pixels, `x1` and `y1` past its last.
    fn rect(&mut self, x0: u32, y0: u32, x1: u32, y1: u32, colour: [u8; 3], a: f32) {
        let (x1, y1) = (x1.min(self.width), y1.min(self.height));
        for y in y0..y1 {
            for x in x0..x1 {
                self.over((y * self.width + x) as usize, colour, a);
            }
        }
    }

    /// A box with round corners, laid over the pixels of rows `clip` (from, past last) only.
    fn round(&mut self, b: (f32, f32, f32, f32), r: f32, colour: [u8; 3], a: f32, clip: (u32, u32)) {
        let x0 = b.0.floor().max(0.0) as u32;
        let x1 = (b.2.ceil().max(0.0) as u32).min(self.width);
        let y0 = (b.1.floor().max(0.0) as u32).max(clip.0);
        let y1 = (b.3.ceil().max(0.0) as u32).min(self.height).min(clip.1);
        // Pixels a whole pixel inside the box and clear of its corners are covered wholly.
        let r = r.min((b.2 - b.0) / 2.0).min((b.3 - b.1) / 2.0).max(0.0);
        let inside = |v: f32, lo: f32, hi: f32| v - 0.5 >= lo + 1.0 && v + 0.5 <= hi - 1.0;
        for y in y0..y1 {
            let cy = y as f32 + 0.5;
            let straight = inside(cy, b.1 + r, b.3 - r);
            let row_in = inside(cy, b.1, b.3);
            for x in x0..x1 {
                let cx = x as f32 + 0.5;
                let c = if row_in && inside(cx, b.0, b.2) && (straight || inside(cx, b.0 + r, b.2 - r)) {
                    1.0
                } else {
                    round_cover(cx, cy, b, r)
                };
                if c > 0.0 {
                    self.over((y * self.width + x) as usize, colour, a * c);
                }
            }
        }
    }

    /// The edge of a box with round corners, `t` pixels wide inside it.
    fn ring(&mut self, b: (f32, f32, f32, f32), r: f32, t: f32, colour: [u8; 3], a: f32) {
        let inner = (b.0 + t, b.1 + t, b.2 - t, b.3 - t);
        let x0 = b.0.floor().max(0.0) as u32;
        let x1 = (b.2.ceil().max(0.0) as u32).min(self.width);
        let y0 = b.1.floor().max(0.0) as u32;
        let y1 = (b.3.ceil().max(0.0) as u32).min(self.height);
        // Only the pixels near the edge or in a corner can be on the ring.
        let near = t + r + 2.0;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let middle_row = py > b.1 + near && py < b.3 - near;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                if middle_row && px > b.0 + near && px < b.2 - near {
                    continue;
                }
                let c = round_cover(px, py, b, r) - round_cover(px, py, inner, (r - t).max(0.0));
                if c > 0.0 {
                    self.over((y * self.width + x) as usize, colour, a * c);
                }
            }
        }
    }
}

/// Glass: how much of the panel's tint lies over the blurred frame, and the faint lines' colour and cover.
const GLASS_TINT: f32 = 0.60;
/// The corner card's: darker, its figures are read at a glance over bright scenery.
const CARD_TINT: f32 = 0.74;
const GLASS_LINE: [u8; 3] = [255, 255, 255];
const WHITE: [u8; 3] = [255, 255, 255];

/// Whether a span's tone is a shape over its columns rather than text.
fn is_shape(tone: Tone) -> bool {
    matches!(
        tone,
        Tone::Field | Tone::Switch(_) | Tone::Slider(_) | Tone::Dots(_) | Tone::Card { .. }
    )
}

/// The interface font's size before scaling: pixels to the em, a head row's first span's.
const TEXT_EM: u32 = 16;
const HEAD_EM: u32 = 34;
/// The blank columns either side of a line's ink ([`font::line`]).
const LINE_PAD: i64 = 2;

/// Sets one row's text in the interface font ([`font::line`]), and lays the pills of those that sit on one (the
/// page's tab, a key's cap, when a change takes effect) to fit the words. A span starts at its column, but: one
/// that ends at the panel's edge ends there; a value in a box sits in its middle; in a row of tabs or keys, and a
/// head row, each follows the one before by the blank columns between them (at most three).
#[allow(clippy::too_many_arguments)]
fn set_row(
    c: &mut Canvas,
    lines: &mut Vec<(f32, f32, std::sync::Arc<font::Line>, [u8; 3])>,
    panel: &Panel,
    row: &Row,
    look: &Look,
    pal: &Palette,
    mid: f32,
    head: bool,
) -> Option<()> {
    let pf = |v: f32| v * look.scale;
    let height = c.height;
    let column_x = |column: u32| (look.margin + column * CELL_W) as f32;
    let cols = |text: &str| jaxe_core::i18n::display_width(text) as u32;
    let pill = |tone: Tone| match tone {
        Tone::Tab => 9.0,
        Tone::Key => 6.0,
        Tone::NowTag | Tone::LaterTag | Tone::FixedTag => 7.0,
        _ => 0.0,
    };
    // A card beside the list: text against the panel's edge ends inside it.
    let edge = row
        .spans
        .iter()
        .find(|s| matches!(s.tone, Tone::Card { .. }) && s.column > 0)
        .map_or(column_x(u32::from(panel.columns)), |s| column_x(u32::from(s.column) + cols(&s.text)) - 10.0);
    let flowing = head || row.band == Band::Strip || row.spans.iter().any(|s| s.tone == Tone::Tab);
    let slider = row.spans.iter().any(|s| matches!(s.tone, Tone::Slider(_)));
    let boxes: Vec<(u32, u32)> = row
        .spans
        .iter()
        .filter(|s| s.tone == Tone::Field)
        .map(|s| (u32::from(s.column), u32::from(s.column) + cols(&s.text)))
        .collect();
    // The end of the span before (before scaling), its last column, its pill, and whether it followed the one
    // before it.
    let mut before: Option<(f32, u32, f32, bool)> = None;
    let chains = |tone: Tone| matches!(tone, Tone::Tab | Tone::Key);
    let mut prev_tone = Tone::Text;
    let mut first = true;
    for span in &row.spans {
        if is_shape(span.tone) || span.text.trim().is_empty() {
            continue;
        }
        let big = head && first;
        first = false;
        let text = span.text.trim_end();
        let lead = (span.text.len() - span.text.trim_start().len()) as u32;
        let text = text.trim_start();
        let bold = big || matches!(span.tone, Tone::Heading | Tone::Tab);
        let em = if big { HEAD_EM } else { TEXT_EM };
        let line = font::line(text, look.px(em), bold)?;
        // The words' width before scaling.
        let w = (line.width as f32 - 2.0 * LINE_PAD as f32) / look.scale;
        let column = u32::from(span.column) + lead;
        let span_cols = cols(&span.text) * if big { 2 } else { 1 };
        let at_edge = !big && u32::from(span.column) + span_cols == u32::from(panel.columns);
        let in_box = boxes.iter().find(|&&(a, b)| (a..b).contains(&column));
        let mut x = column_x(column);
        let mut follows = false;
        if span.tone == Tone::Notice {
            x = (c.width as f32 / look.scale - w) * 0.5;
        } else if at_edge {
            x = edge - w;
        } else if let Some(&(a, b)) = in_box
            && !slider
            && text != "<"
            && text != ">"
        {
            x = (column_x(a) + column_x(b)) / 2.0 - w / 2.0;
        } else if let Some((end, last, pad, followed)) = before
            && (flowing
                || column.saturating_sub(last) <= 3 && (followed || chains(prev_tone) || chains(span.tone)))
        {
            // In a row of tabs or keys, or a head row: after the one before, as many blanks apart (three at most).
            let blank = column.saturating_sub(last).min(3) as f32;
            x = end + pad + blank * 7.0 + pill(span.tone);
            follows = true;
        }
        let em_baseline = if head { HEAD_EM } else { TEXT_EM } as f32 * 0.36;
        let baseline = pf(mid + em_baseline);
        if pill(span.tone) > 0.0 {
            let p = pill(span.tone);
            let (top, bottom, r) = match span.tone {
                Tone::Tab => (mid - 13.0, mid + 13.0, 8.0),
                Tone::Key => (mid - 12.0, mid + 12.0, 5.0),
                _ => (mid - 11.0, mid + 11.0, 6.0),
            };
            let b = (pf(x - p), pf(top), pf(x + w + p), pf(bottom));
            match span.tone {
                Tone::Tab => c.round(b, pf(r), pal.heading, 0.92, (0, height)),
                Tone::Key => {
                    c.round(b, pf(r), WHITE, 0.06, (0, height));
                    c.ring(b, pf(r), look.px(1).max(1) as f32, WHITE, 0.38);
                }
                _ => c.round(b, pf(r), tone(span.tone), 0.24, (0, height)),
            }
        }
        let colour = match span.tone {
            Tone::Tab => mix(pal.background, [0, 0, 0], 0.45),
            Tone::NowTag | Tone::LaterTag | Tone::FixedTag => mix(tone(span.tone), WHITE, 0.30),
            other => tone(other),
        };
        lines.push((pf(x), baseline, line, colour));
        before = Some((x + w, column + cols(text) * if big { 2 } else { 1 }, pill(span.tone), follows));
        prev_tone = span.tone;
    }
    Some(())
}

/// Draws `panel` as `look` has it. An edge is its place before scaling
/// times the look's scale, rounded to a pixel. A glyph's pixels are laid
/// over the picture by how much of each of the picture's they cover, so
/// text keeps its shape at a scale that is not whole; at a whole scale
/// every pixel is covered wholly or not at all.
fn raster(panel: &Panel, look: Look) -> Picture {
    let smooth = look.glass && font::line("A", look.px(TEXT_EM), false).is_some();
    raster_with_font(panel, look, smooth)
}

fn raster_with_font(panel: &Panel, look: Look, smooth: bool) -> Picture {
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let pf = |v: f32| v * look.scale;
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let pal = palette();
    let mut c = Canvas {
        width,
        height,
        pixels: vec![
            if look.bare {
                [0, 0, 0, 255]
            } else if look.glass {
                [0; 4]
            } else {
                [pal.background[0], pal.background[1], pal.background[2], 255]
            };
            (width * height) as usize
        ],
    };
    let whole = (0.0, 0.0, width as f32, height as f32);
    let radius = pf(14.0).min(height as f32 / 2.0);
    // The corner card: the skin's accent along its top.
    let card = !look.border && !look.bare && look.margin > 6;
    if look.glass {
        let tint = if card { CARD_TINT } else { GLASS_TINT };
        c.round(whole, radius, pal.background, tint, (0, height));
    } else if look.border {
        c.rect(0, 0, width, one, pal.border, 1.0);
        c.rect(0, height - one, width, height, pal.border, 1.0);
        c.rect(0, 0, one, height, pal.border, 1.0);
        c.rect(width - one, 0, width, height, pal.border, 1.0);
    }
    if card {
        c.round(whole, if look.glass { radius } else { 0.0 }, pal.heading, 1.0, (0, px(3).max(one)));
    }
    // Each row's top before scaling, and the cards over rows (their first and last rows).
    let first_top = top(panel, &look);
    let mut tops = Vec::with_capacity(panel.rows.len() + 1);
    let mut y = first_top;
    for row in &panel.rows {
        tops.push(y);
        y += row_height(&row.band, &look);
    }
    tops.push(y);
    let column_x = |column: u32| look.margin + column * CELL_W;
    let span_width = |text: &str| jaxe_core::i18n::display_width(text) as u32;
    let mut card_from: Option<(usize, u32, u32)> = None;
    for (n, row) in panel.rows.iter().enumerate() {
        for span in &row.spans {
            if let Tone::Card { first, last } = span.tone {
                if first {
                    card_from = Some((n, u32::from(span.column), span_width(&span.text)));
                }
                if last && let Some((from, column, cols)) = card_from.take() {
                    let b = (
                        pf(column_x(column) as f32 - 4.0),
                        pf(tops[from] as f32 + 3.0),
                        pf((column_x(column + cols)) as f32 + 4.0),
                        pf(tops[n + 1] as f32 - 3.0),
                    );
                    c.round(b, pf(10.0), WHITE, 0.06, (0, height));
                    c.ring(b, pf(10.0), one as f32, WHITE, 0.12);
                }
            }
        }
    }
    // Text, drawn once the bands are down: column, top before scaling, the
    // glyphs' size (1, or 2 for a head row's first span), text, colour.
    let mut texts: Vec<(u32, u32, u32, &str, [u8; 3])> = Vec::new();
    // On glass the text is set in the interface font instead: where (the picture's pixels, its left and its
    // baseline), the line and its colour.
    let mut lines: Vec<(f32, f32, std::sync::Arc<font::Line>, [u8; 3])> = Vec::new();
    for (n, row) in panel.rows.iter().enumerate() {
        let y = tops[n];
        let rh = row_height(&row.band, &look);
        let (y0, y1) = (px(y), px(y + rh));
        match &row.band {
            Band::Title if look.glass => {
                c.round(whole, radius, WHITE, 0.05, (0, y1));
                c.rect(0, y1.saturating_sub(one), width, y1, GLASS_LINE, 0.14);
            }
            Band::Title => c.rect(one, y0, width - one, y1, pal.title_band, 1.0),
            Band::Selected if look.glass => {
                // Up to a card beside the list, if the row has one.
                let end = row
                    .spans
                    .iter()
                    .filter(|s| matches!(s.tone, Tone::Card { .. }) && s.column > 0)
                    .map(|s| pf(column_x(u32::from(s.column)) as f32 - 10.0))
                    .fold(width as f32 - pf(look.margin as f32 / 2.0), f32::min);
                let b = (
                    pf(look.margin as f32 / 2.0),
                    pf(y as f32 + 1.0),
                    end,
                    pf((y + rh) as f32 - 1.0),
                );
                c.round(b, pf(7.0), pal.heading, 0.22, (0, height));
                c.ring(b, pf(7.0), one as f32, pal.heading, 0.55);
                let bar = (b.0, b.1 + pf(4.0), b.0 + pf(3.0), b.3 - pf(4.0));
                c.round(bar, pf(1.5), pal.heading, 1.0, (0, height));
            }
            Band::Selected => c.rect(
                px(look.margin / 2),
                y0,
                width - px(look.margin / 2),
                y1,
                pal.selected_band,
                1.0,
            ),
            Band::Rule => {
                let line = px(y + rh / 2);
                let (colour, a) = if look.glass { (GLASS_LINE, 0.12) } else { (pal.rule, 1.0) };
                c.rect(px(look.margin), line, width - px(look.margin), line + one, colour, a);
            }
            Band::Bars(bars) => {
                // A baseline, and the bars standing on it in slots of three
                // (two of bar, one of gap) before scaling.
                let (left, right) = (look.margin, w - look.margin);
                let base = y + rh - 1;
                let (colour, a) = if look.glass { (GLASS_LINE, 0.18) } else { (pal.rule, 1.0) };
                c.rect(px(left), px(base), px(right), y1, colour, a);
                let shown = bars.len().min(((right - left) / 3) as usize);
                let mut x = right - shown as u32 * 3;
                for &(tall, tone_of) in &bars[bars.len() - shown..] {
                    let bar = (u32::from(tall) * (rh - 2) / 255).max(u32::from(tall > 0));
                    c.rect(px(x), px(base - bar), px(x + 2), px(base), tone(tone_of), 1.0);
                    x += 3;
                }
                continue;
            }
            Band::Curve { points, marks } => {
                const LABELS: u32 = 3 * CELL_W;
                let (left, right) = (px(look.margin + LABELS), px(w - look.margin));
                let (top, base) = (px(y + 4), px(y + rh - 4));
                let at = |tall: f32| base - (tall / 255.0 * (base - top) as f32).round() as u32;
                for &(tall, label) in marks {
                    let line = at(f32::from(tall));
                    c.rect(left, line, right, line + one, if look.glass { GLASS_LINE } else { pal.rule }, if look.glass { 0.14 } else { 1.0 });
                    match smooth.then(|| font::line(label, look.px(13), false)).flatten() {
                        Some(set) => lines.push((pf(look.margin as f32), line as f32 + pf(4.5), set, pal.dim)),
                        None => texts.push((0, y + (255 - u32::from(tall)) * (rh - 8) / 255, 1, label, pal.dim)),
                    }
                }
                if points.len() < 2 || right <= left {
                    continue;
                }
                // A point for each three pixels before scaling, the newest at the right margin.
                let step = pf(3.0);
                let height_at = |x: u32| {
                    let back = (right - 1 - x) as f32 / step;
                    let (n, part) = (back as usize, back.fract());
                    let of = |n: usize| points.len().checked_sub(n + 1).map(|i| f32::from(points[i]));
                    Some(of(n)? + (of(n + 1)? - of(n)?) * part)
                };
                let mut before: Option<u32> = None;
                for x in left..right {
                    let Some(edge) = height_at(x).map(at) else { continue };
                    c.rect(x, edge, x + 1, base, pal.heading, 0.26);
                    let last = before.replace(edge).unwrap_or(edge);
                    let line = 2 * one;
                    c.rect(x, edge.min(last), x + 1, edge.max(last).max(edge.min(last) + line), pal.heading, 1.0);
                }
                continue;
            }
            Band::Meter { parts, mark, thick } => {
                let (left, right) = (px(look.margin), px(w - look.margin));
                let (top, bottom) = (px(y + 1), px(y + 1 + u32::from(*thick)));
                let bottom = bottom.max(top + 1);
                let (colour, a) = if look.glass { (GLASS_LINE, 0.16) } else { (pal.rule, 1.0) };
                c.rect(left, top, right, bottom, colour, a);
                let along =
                    |at: u64| left + (at * u64::from(right - left) / u64::from(u16::MAX)) as u32;
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    c.rect(along(at), top, along(next), bottom, colour, 1.0);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - one);
                    c.rect(x, y0, x + one, y1, MARK, 1.0);
                }
                continue;
            }
            Band::Gap(_) => continue,
            Band::Plain | Band::Head | Band::Counter | Band::Strip => {}
        }
        // Shapes under the text: a span's columns, the row's middle.
        let mid = y as f32 + rh as f32 / 2.0;
        for span in &row.spans {
            let cols = span_width(&span.text);
            let (left, right) = (
                column_x(u32::from(span.column)) as f32,
                column_x(u32::from(span.column) + cols) as f32,
            );
            match span.tone {
                Tone::Field => {
                    let b = (pf(left), pf(mid - 14.0), pf(right), pf(mid + 13.0));
                    c.round(b, pf(6.0), WHITE, 0.08, (0, height));
                }
                Tone::Switch(on) => {
                    let b = (pf(right - 34.0), pf(mid - 9.0), pf(right), pf(mid + 9.0));
                    let (colour, a) = if on { (pal.heading, 0.95) } else { (WHITE, 0.20) };
                    c.round(b, pf(9.0), colour, a, (0, height));
                    let knob = if on { right - 17.0 } else { right - 34.0 };
                    let k = (pf(knob + 2.0), pf(mid - 7.0), pf(knob + 16.0), pf(mid + 7.0));
                    c.round(k, pf(7.0), WHITE, 1.0, (0, height));
                }
                Tone::Slider(at) => {
                    let track = (pf(left), pf(mid - 2.0), pf(right), pf(mid + 2.0));
                    c.round(track, pf(2.0), WHITE, 0.16, (0, height));
                    let end = left + (right - left) * f32::from(at) / f32::from(u16::MAX);
                    let fill = (pf(left), pf(mid - 2.0), pf(end), pf(mid + 2.0));
                    c.round(fill, pf(2.0), pal.heading, 1.0, (0, height));
                }
                Tone::Dots(of) => {
                    let (at, n) = (f32::from(of >> 8), f32::from(of & 0xFF));
                    let (dash, gap) = (8.0, 4.0);
                    let x0 = (left + right) / 2.0 - (n * dash + (n - 1.0) * gap) / 2.0;
                    for i in 0..(of & 0xFF) {
                        let x = x0 + f32::from(i) * (dash + gap);
                        let b = (pf(x), pf(mid + 10.0), pf(x + dash), pf(mid + 11.5));
                        let (colour, a) = if f32::from(i) == at { (pal.heading, 1.0) } else { (WHITE, 0.22) };
                        c.round(b, pf(1.0), colour, a, (0, height));
                    }
                }
                Tone::Tab | Tone::Key | Tone::NowTag | Tone::LaterTag | Tone::FixedTag if smooth => {}
                Tone::Tab => {
                    let b = (pf(left - 7.0), pf(mid - 13.0), pf(right + 7.0), pf(mid + 13.0));
                    c.round(b, pf(8.0), pal.heading, 0.92, (0, height));
                }
                Tone::Key => {
                    let b = (pf(left - 5.0), pf(mid - 12.0), pf(right + 5.0), pf(mid + 12.0));
                    c.round(b, pf(5.0), WHITE, 0.06, (0, height));
                    c.ring(b, pf(5.0), one as f32, WHITE, 0.38);
                }
                Tone::NowTag | Tone::LaterTag | Tone::FixedTag => {
                    let b = (pf(left - 6.0), pf(mid - 11.0), pf(right + 6.0), pf(mid + 11.0));
                    c.round(b, pf(5.0), tone(span.tone), 0.24, (0, height));
                }
                _ => {}
            }
        }
        let head = matches!(row.band, Band::Head | Band::Counter);
        if smooth {
            if set_row(&mut c, &mut lines, panel, row, &look, &pal, mid, head).is_none() {
                // A single font or bitmap allocation can fail after the first line.
                // Keep all labels readable using the built-in font for this picture.
                drop(c);
                return raster_with_font(panel, look, false);
            }
            continue;
        }
        // Glyphs sit in the middle of their row. In a head row the first
        // span's are twice the size and the others stand on its baseline (a
        // glyph's is 14 of its 18 rows down).
        let first = y + rh.saturating_sub(GLYPH_H * if head { 2 } else { 1 }) / 2;
        for (n, span) in row.spans.iter().enumerate() {
            if is_shape(span.tone) {
                continue;
            }
            let (big, at) = match (head, n) {
                (true, 0) => (2, first),
                (true, _) => (1, first + 14),
                (false, _) => (1, first),
            };
            let colour = match span.tone {
                // Dark text on the accent's pill.
                Tone::Tab => mix(pal.background, [0, 0, 0], 0.45),
                Tone::NowTag | Tone::LaterTag | Tone::FixedTag => mix(tone(span.tone), WHITE, 0.30),
                other => tone(other),
            };
            texts.push((u32::from(span.column), at, big, span.text.as_str(), colour));
        }
    }
    if look.glass {
        let edge = mix(pal.heading, WHITE, 0.55);
        c.ring(whole, radius, one as f32, edge, 0.30);
    }
    for (x, baseline, line, colour) in lines {
        let (x0, y0) = (x.round() as i64 - LINE_PAD, (baseline - line.ascent as f32).round() as i64);
        let right = i64::from(width) - i64::from(px(look.margin / 2));
        for ly in 0..line.height {
            let y = y0 + ly as i64;
            if y < 0 || y >= i64::from(height) {
                continue;
            }
            for lx in 0..line.width {
                let x = x0 + lx as i64;
                let a = line.cover[ly * line.width + lx];
                if a == 0 || x < 0 || x >= right {
                    continue;
                }
                c.over((y as u32 * width + x as u32) as usize, colour, f32::from(a) / 255.0);
            }
        }
    }
    let is_zh_tw = jaxe_core::i18n::language() == "zh-TW";
    let system_font = look.bare || panel.rows.first().is_some_and(|r| r.band == Band::Strip);
    for (column, top, big, text, colour) in texts {
        let mut col = column;
        for ch in text.chars() {
            let cw = jaxe_core::i18n::char_width(ch) as u32 * big;
            if col + cw > u32::from(panel.columns) {
                break;
            }
            if ch == ' ' {
                col += cw;
                continue;
            }
            if ch.is_ascii() {
                let left = look.margin + col * CELL_W + big;
                // The picture's pixels for one of the glyph's: the glyph's coverage depends on the character
                // and this alone (its corner is a whole pixel), so it is worked out once and kept.
                let k = look.scale * big as f32;
                let (x0, y0) = (px(left), px(top));
                let x1 = px(left + 2 * font::WIDTH as u32 * big).min(width);
                let y1 = px(top + GLYPH_H * big).min(height);
                let shape = glyph_cover(ch, k, system_font);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let cover = shape.at((x - x0) as usize, (y - y0) as usize);
                        if cover > 0.0 {
                            c.over((y * width + x) as usize, colour, cover);
                        }
                    }
                }
            } else {
                let left = look.margin + col * CELL_W;
                let (x0, y0) = (px(left), px(top));
                let cell_w_px = px(cw * CELL_W).max(1);
                let cell_h_px = px(GLYPH_H * big).max(1);
                if let Some(mask) = font::rasterize_unicode(ch, cell_w_px, cell_h_px, is_zh_tw) {
                    let x1 = (x0 + cell_w_px).min(width);
                    let y1 = (y0 + cell_h_px).min(height);
                    for y in y0..y1 {
                        let my = (y - y0) as usize;
                        for x in x0..x1 {
                            let mx = (x - x0) as usize;
                            let alpha = mask[my * cell_w_px as usize + mx];
                            if alpha > 0 {
                                c.over((y * width + x) as usize, colour, f32::from(alpha) / 255.0);
                            }
                        }
                    }
                }
            }
            col += cw;
        }
    }
    if look.bare {
        // Black pixels are skipped by the copy. A one-pixel near-black edge
        // keeps the counter readable over bright scenery.
        let stride = width as usize;
        for y in 1..height as usize - 1 {
            for x in 1..stride - 1 {
                let i = y * stride + x;
                if c.pixels[i][..3].iter().any(|&v| v >= 64) {
                    for j in [i - 1, i + 1, i - stride, i + stride] {
                        if c.pixels[j][..3] == [0; 3] {
                            c.pixels[j] = [1, 1, 1, 255];
                        }
                    }
                }
            }
        }
    }
    Picture {
        width,
        height,
        pixels: c.pixels,
        glass: look.glass,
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

/// Cache both fonts by character and scale. The built-in glyph is also the fallback
/// when Windows cannot supply a usable mask.
fn glyph_cover(c: char, k: f32, system: bool) -> std::sync::Arc<Cover> {
    use std::collections::HashMap;
    use std::sync::{Arc, OnceLock};
    static SHAPES: OnceLock<Mutex<HashMap<(char, u32, bool), Arc<Cover>>>> = OnceLock::new();
    let shapes = SHAPES.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (c, k.to_bits(), system);
    if let Some(hit) = shapes.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return hit.clone();
    }
    let width = (2.0 * font::WIDTH as f32 * k).round() as u32;
    let height = (GLYPH_H as f32 * k).round() as u32;
    let shape = if system
        && let Some(mask) = font::rasterize_unicode(c, width, height, false)
        && mask.iter().any(|&v| v != 0)
    {
        Cover {
            width: width as usize,
            cells: mask.into_iter().map(|v| f32::from(v) / 255.0).collect(),
        }
    } else {
        bitmap_cover(c, k)
    };
    let shape = Arc::new(shape);
    shapes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, shape.clone());
    shape
}

fn bitmap_cover(c: char, k: f32) -> Cover {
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
    Cover { width, cells }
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
    let under = palette().background;
    for y in 0..picture.height as usize {
        let row = &picture.pixels[y * picture.width as usize..(y + 1) * picture.width as usize];
        // SAFETY: inside the caller's rows.
        let out = unsafe { to.add(y * pitch) };
        for (x, &[r, g, b, a]) in row.iter().enumerate() {
            // A pixel not wholly covered lies over the panel's background.
            let [r, g, b] = if a == 255 {
                [r, g, b]
            } else {
                let k = f32::from(255 - a) / 255.0;
                let o = |c: u8, u: u8| (f32::from(c) + f32::from(u) * k).round().min(255.0) as u8;
                [o(r, under[0]), o(g, under[1]), o(b, under[2])]
            };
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

fn clear_parts(keep: u32) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    for (i, slot) in SLOTS[3..Place::Radio as usize].iter().enumerate() {
        if keep & perf::ITEMS[i].1 == 0 {
            slot.shown.store(false, Ordering::Release)
        }
    }
    SHOWN.store(
        SLOTS.iter().any(|s| s.shown.load(Ordering::Acquire)),
        Ordering::Release,
    );
}

/// The panel to draw at `index`: its number, its picture and the look it
/// was drawn with (`look_of` gives it, or none if the panel does not fit),
/// unless it is the one numbered `drawn`. Drawn outside the place's lock,
/// which [`show`] takes.
fn picture(
    index: usize,
    drawn: u64,
    look_of: impl FnOnce(&Panel) -> Option<Look>,
) -> Option<(u64, Picture, Look)> {
    let (number, panel) = {
        let panel = SLOTS[index]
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
    // Drawn on a thread of its own, so the present does not wait on it (the menu takes tens of milliseconds at
    // 4K): until it is done the picture drawn before stays. One at a time per place; a panel newer than the one
    // being drawn waits for it.
    let mut baking = BAKING[index].lock().unwrap_or_else(|e| e.into_inner());
    let mut ready = None;
    if let Some(b) = baking.as_ref() {
        // Still being drawn: the picture drawn before stays.
        let picture = b.done.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        if b.number == number && b.look == look {
            *baking = None;
            return Some((number, picture, look));
        }
        // An older panel's: shown while this one is drawn, if drawn alike.
        if b.number != drawn && b.look == look {
            ready = Some((b.number, picture, look));
        }
    }
    let draw = if index == Place::Radio as usize { radio::raster } else { raster };
    let done = std::sync::Arc::new(Mutex::new(None));
    let out = done.clone();
    let job = std::sync::Arc::new(panel);
    let drawing = job.clone();
    let started = std::thread::Builder::new()
        .name("jaxe overlay draw".into())
        .spawn(move || {
            let picture = draw(&drawing, look);
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(picture);
        });
    if started.is_err() {
        *baking = None;
        return Some((number, draw(&job, look), look));
    }
    *baking = Some(Baking { number, look, done });
    ready
}

/// A picture being drawn for a place ([`picture`]): its panel's number, its look, and the picture once drawn.
struct Baking {
    number: u64,
    look: Look,
    done: std::sync::Arc<Mutex<Option<Picture>>>,
}

static BAKING: [Mutex<Option<Baking>>; SLOT_COUNT] = [const { Mutex::new(None) }; SLOT_COUNT];

pub(crate) use copy::{prepare, record};

/// The copy of the drawn panel into the back buffer (D3D12).
mod copy {
    use std::sync::Mutex;

    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    use super::{Look, PLACES, Panel, Place, SLOTS, Texel, encode, glass, menu_look, picture, size};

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
        /// Whether glass could be drawn when the picture was drawn, whether the picture is glass (its
        /// buffer then holds its premultiplied colours, eight bits a channel), the scale it was drawn at,
        /// and its textures under the glass.
        asked_glass: bool,
        glass: bool,
        scale: f32,
        under: Option<glass::Under>,
    }

    /// Between the corner's panel and the output's edges, before scaling.
    const CORNER_INSET: u32 = 16;
    const MIN_CORNER_SCALE: f32 = 0.5;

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
        ((dpi as f32 / 96.0 * AT_96_DPI * stretch * 8.0).round() / 8.0).clamp(MIN_CORNER_SCALE, 4.0)
    }

    // The full F1 panel grows as pools cross the reporting threshold. Use
    // the largest scale that fits, in the same eighths as corner_scale.
    fn fit_corner(
        place: Place,
        panel: &Panel,
        mut look: Look,
        width: u32,
        height: u32,
    ) -> Option<Look> {
        let (w, h) = size(panel, &look);
        while look.px(w + 2 * CORNER_INSET) > width || look.px(h + 2 * CORNER_INSET) > height {
            if place != Place::Corner || look.scale <= MIN_CORNER_SCALE {
                return None;
            }
            look.scale -= 0.125;
        }
        Some(look)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::overlay::{Band, Row, corner_at};

        fn full_panel(pools: usize) -> Panel {
            let row = |band| Row {
                band,
                spans: Vec::new(),
            };
            let mut rows = vec![row(Band::Plain); 34];
            for _ in 0..pools {
                rows.push(row(Band::Plain));
                rows.push(row(Band::Meter {
                    parts: Vec::new(),
                    mark: None,
                    thick: 2,
                }));
            }
            Panel { columns: 38, rows }
        }

        #[test]
        fn adding_pool_rows_keeps_the_full_panel_inside_every_corner() {
            let panel = full_panel(12);
            for (width, height, scale, expected) in [
                (1920, 1080, 1.125, 0.875),
                (3440, 1440, 1.5, 1.25),
                (1280, 720, 0.75, 0.625),
                (384, 1080, 1.0, 0.75),
            ] {
                let look = fit_corner(Place::Corner, &panel, Look::corner(scale), width, height)
                    .expect("full F1 with VRAM by pool");
                assert_eq!(look.scale, expected);
                let (w, h) = size(&panel, &look);
                let (w, h) = (look.px(w), look.px(h));
                let inset = look.px(CORNER_INSET);
                for right in [false, true] {
                    for bottom in [false, true] {
                        let (x, y) = corner_at((right, bottom), [width, height], [w, h], inset);
                        assert!(x >= inset && x + w + inset <= width);
                        assert!(y >= inset && y + h + inset <= height);
                    }
                }
            }
        }

        #[test]
        fn fitting_panels_keep_their_scale_and_notices_keep_their_limit() {
            let preferred = Look::corner(1.125);
            assert_eq!(
                fit_corner(Place::Corner, &full_panel(0), preferred, 1920, 1080),
                Some(preferred)
            );
            let panel = full_panel(12);
            assert!(fit_corner(Place::Top, &panel, preferred, 1920, 1080).is_none());
            assert!(fit_corner(Place::Corner, &panel, preferred, 160, 90).is_none());
        }
    }

    static DRAWN: [Mutex<Option<Drawn>>; super::SLOT_COUNT] =
        [const { Mutex::new(None) }; super::SLOT_COUNT];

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
        panels(host, Some(list), back, format, width, height)
    }

    // Only the upload preparation runs on this worker. In particular it
    // never records, submits or writes to the back buffer. Dropping the
    // ticket also joins the job on early return before a resize or Present.
    pub(crate) struct Preparation(std::sync::MutexGuard<'static, std::sync::mpsc::Receiver<()>>);
    impl Drop for Preparation {
        fn drop(&mut self) {
            let _ = self.0.recv();
        }
    }

    struct Work {
        back: ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    }

    struct Worker {
        send: std::sync::mpsc::SyncSender<Work>,
        done: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    pub(crate) fn prepare(
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<Preparation> {
        // The presenter still checks output, glass and generation on record.
        // Skip the round trip for panels already uploaded at this size.
        if !SLOTS.iter().enumerate().any(|(index, slot)| {
            if !slot.shown.load(std::sync::atomic::Ordering::Acquire) {
                return false;
            }
            let Ok(drawn) = DRAWN[index].try_lock() else {
                return false;
            };
            let Ok(panel) = slot.panel.try_lock() else {
                return false;
            };
            panel.as_ref().is_some_and(|(number, _)| {
                !drawn
                    .as_ref()
                    .is_some_and(|d| d.number == *number && d.output == (width, height, format.0))
            })
        }) {
            return None;
        }
        static WORKER: std::sync::OnceLock<Option<Worker>> = std::sync::OnceLock::new();
        let host = crate::host::host()?;
        let worker = WORKER
            .get_or_init(|| {
                let (send, rx) = std::sync::mpsc::sync_channel::<Work>(1);
                let (tx, done) = std::sync::mpsc::sync_channel(1);
                std::thread::Builder::new()
                    .name("overlay-upload".into())
                    .spawn(move || {
                        while let Ok(job) = rx.recv() {
                            let _ =
                                panels(host, None, &job.back, job.format, job.width, job.height);
                            drop(job);
                            if tx.send(()).is_err() {
                                break;
                            }
                        }
                    })
                    .ok()?;
                Some(Worker {
                    send,
                    done: Mutex::new(done),
                })
            })
            .as_ref()?;
        // Reserve the matching acknowledgement until this presenter joins.
        // A concurrent presenter or disconnected worker falls back inline.
        let ready = worker.done.try_lock().ok()?;
        worker
            .send
            .try_send(Work {
                back: back.clone(),
                format,
                width,
                height,
            })
            .ok()?;
        Some(Preparation(ready))
    }

    #[test]
    #[ignore = "isolated D3D12 host, JAXE_OVERLAP_OVERLAY=1"]
    fn overlay_worker_prepares_the_current_visible_panel_and_joins() {
        use super::{Band, Row, Span, Tone};
        let _top = super::TOP_PANEL_TEST.lock().unwrap_or_else(|e| e.into_inner());
        assert!(crate::stream_work::overlay());
        let key = [3, 0, 0, 0, 1280, 0, 720, 1 | (1 << 16), 28, 1, 0, 0, 0, 0];
        let id = crate::resource::texture_at(0x10000, &key).unwrap();
        let image = crate::resource::host_copy(id).unwrap();
        let prepare_one =
            || drop(prepare(&image.texture, DXGI_FORMAT_R8G8B8A8_UNORM, 1280, 720).unwrap());
        for text in ["first panel", "updated panel"] {
            let number = super::show_at_top_numbered(Panel {
                columns: 20,
                rows: vec![Row {
                    band: Band::Plain,
                    spans: vec![Span {
                        column: 0,
                        text: text.into(),
                        tone: Tone::Text,
                    }],
                }],
            });
            let start = std::time::Instant::now();
            loop {
                prepare_one();
                if DRAWN[Place::Top as usize]
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|d| d.number == number && d.buffer.is_some())
                {
                    break;
                }
                assert!(start.elapsed() < std::time::Duration::from_secs(5));
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        assert!(prepare(&image.texture, DXGI_FORMAT_R8G8B8A8_UNORM, 1280, 720).is_none());
        let next = prepare(&image.texture, DXGI_FORMAT_R8G8B8A8_UNORM, 1024, 720).unwrap();
        assert!(prepare(&image.texture, DXGI_FORMAT_R8G8B8A8_UNORM, 800, 600).is_none());
        drop(next);
        super::hide_top();
        assert!(!super::shown());
    }

    fn panels(
        host: &crate::host::Host,
        list: Option<&ID3D12GraphicsCommandList>,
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
        let mut buffers: Vec<ID3D12Resource> = PLACES
            .iter()
            .filter(|&&place| {
                SLOTS[place as usize]
                    .shown
                    .load(std::sync::atomic::Ordering::Acquire)
            })
            .filter_map(|&place| {
                record_one(
                    host,
                    list,
                    back,
                    format,
                    texel,
                    width,
                    height,
                    place,
                    place as usize,
                    None,
                )
            })
            .flatten()
            .collect();
        for (i, slot) in SLOTS[3..Place::Radio as usize].iter().enumerate() {
            if slot.shown.load(std::sync::atomic::Ordering::Acquire)
                && let Some(layout) = super::perf::placement(i)
                && let Some(kept) = record_one(
                    host,
                    list,
                    back,
                    format,
                    texel,
                    width,
                    height,
                    Place::Corner,
                    i + 3,
                    Some(layout),
                )
            {
                buffers.extend(kept);
            }
        }
        (!buffers.is_empty()).then_some(buffers)
    }

    /// [`record`] for the panel at `place`.
    #[allow(clippy::too_many_arguments)]
    fn record_one(
        host: &crate::host::Host,
        list: Option<&ID3D12GraphicsCommandList>,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        texel: Texel,
        width: u32,
        height: u32,
        place: Place,
        index: usize,
        layout: Option<[u32; 3]>,
    ) -> Option<Vec<ID3D12Resource>> {
        let mut drawn = DRAWN[index]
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
            asked_glass: false,
            glass: false,
            scale: 1.0,
            under: None,
        });
        // Glass, if it can be drawn into this back buffer; the picture is drawn again when that changes.
        let glass_ok = glass::usable(&host.device, back, format);
        if d.asked_glass != glass_ok {
            d.asked_glass = glass_ok;
            d.number = 0;
            // A previous glass upload is invalid for a solid copy. Never ask for
            // an RTV on an unsupported buffer while its replacement is rasterized.
            d.buffer = None;
            d.under = None;
            d.glass = false;
        }
        let look_of = |panel: &Panel| match place {
            Place::Middle => {
                super::MENU_OUTPUT.store((u64::from(width) << 32) | u64::from(height), std::sync::atomic::Ordering::Relaxed);
                menu_look(panel, width, height)
            }
            Place::Radio => {
                let mut look = Look::corner(height as f32 / 1440.);
                look.bare = !glass_ok;
                Some(look)
            }
            Place::Corner | Place::Top => {
                let scale = corner_scale(height) * layout.map_or(1.0, |p| p[2] as f32 / 100.0);
                let look = if place == Place::Corner {
                    Look::performance(scale, panel)
                } else {
                    Look::corner(scale)
                };
                let fit = fit_corner(place, panel, look, width, height);
                if fit.is_none() && place == Place::Corner {
                    // This is a new panel. Never replay a smaller, stale F1 reading.
                    d.buffer = None;
                }
                fit
            }
        }
        .map(|mut look| {
            look.glass = glass_ok && !look.bare;
            look
        });
        if let Some((number, picture, look)) = picture(index, d.number, look_of) {
            let bytes = if picture.glass { 4 } else { texel.bytes() };
            let pitch = (picture.width as u64 * bytes as u64)
                .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
            let (resource, data) = host.upload_buffer(
                crate::hostmem::Pool::Upload,
                pitch * u64::from(picture.height),
            )?;
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: if picture.glass { DXGI_FORMAT_R8G8B8A8_UNORM } else { format },
                    Width: picture.width,
                    Height: picture.height,
                    Depth: 1,
                    RowPitch: pitch as u32,
                },
            };
            if picture.glass {
                for (y, row) in picture.pixels.chunks_exact(picture.width as usize).enumerate() {
                    // SAFETY: the new buffer, mapped, is `pitch` bytes a row for the picture's rows, at
                    // least four bytes a pixel, and nothing reads it yet.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            row.as_ptr().cast::<u8>(),
                            data.add(y * pitch as usize),
                            row.len() * 4,
                        );
                    }
                }
            } else {
                // SAFETY: the new buffer, mapped, is `pitch` bytes a row for the
                // picture's rows, and nothing reads it yet.
                unsafe { encode(&picture, texel, data, pitch as usize) };
            }
            d.glass = picture.glass;
            // Zero radius blends only the lettering over the native wheel.
            d.scale = if place == Place::Radio { 0. } else { look.scale };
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
                        if row[x as usize][..3] == [0; 3] {
                            x += 1;
                            continue;
                        }
                        let start = x;
                        while x < picture.width && row[x as usize][..3] != [0; 3] {
                            x += 1;
                        }
                        d.runs.push((y, start, x));
                    }
                }
            }
        }
        // A preparation fills the cache only. On the recording thread
        // picture() rechecks the generation and handles a changed panel.
        let list = list?;
        if place == Place::Radio {
            let slot = SLOTS[index].panel.lock().unwrap_or_else(|e| e.into_inner());
            if !slot.as_ref().is_some_and(|(n, _)| *n == d.number) {
                return None; // Never show the previous track while the new one rasterizes.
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
            Place::Corner if layout.is_some() => {
                let [x, y, _] = layout?;
                ((width - f.Width) * x / 100, (height - f.Height) * y / 100)
            }
            Place::Corner => super::corner_at(super::perf_corner(), [width, height], [f.Width, f.Height], inset),
            Place::Top => ((width - f.Width) / 2, inset),
            Place::Radio => super::radio::position(width, height, f.Width, f.Height)?,
        };
        if d.glass {
            let drawn = glass::record(
                &host.device,
                host.rtv(0, Some(back), None),
                list,
                back,
                format,
                texel,
                &mut d.under,
                buffer,
                d.number,
                f.RowPitch,
                (x, y, f.Width, f.Height),
                d.scale,
            );
            if !drawn {
                // Glass was given up: the picture is drawn opaque at the next present.
                return None;
            }
            let mut kept = vec![buffer.clone()];
            kept.extend(d.under.as_ref().map(|u| u.resources()).into_iter().flatten());
            return Some(kept);
        }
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
        Some(vec![buffer.clone()])
    }
}

#[cfg(test)]
#[test]
fn wide_menu_fits_small_outputs_and_keeps_whole_scales_on_large_outputs() {
    let panel = Panel {
        columns: 104,
        rows: vec![Row {
            band: Band::Gap(723),
            spans: Vec::new(),
        }],
    };
    for (width, height) in [(1280, 720), (1280, 800), (1920, 1080), (3840, 2160)] {
        let look = menu_look(&panel, width, height).unwrap();
        let (w, h) = size(&panel, &look);
        assert!(look.px(w) <= width && look.px(h) <= height);
        if height >= 1080 {
            assert_eq!(look.scale, (height / 1080) as f32);
        }
    }
}

#[cfg(test)]
#[test]
fn a_picture_is_drawn_off_the_present_and_the_one_before_stays_meanwhile() {
    let _top = TOP_PANEL_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let panel = Panel {
        columns: 20,
        rows: vec![Row {
            band: Band::Plain,
            spans: vec![Span {
                column: 0,
                text: "drawn elsewhere".into(),
                tone: Tone::Text,
            }],
        }],
    };
    let index = Place::Top as usize;
    let number = put(Place::Top, panel);
    let look = Look::corner(1.0);
    // The first asking only starts the drawing: the present goes on with what it had.
    assert!(picture(index, 0, |_| Some(look)).is_none());
    let since = std::time::Instant::now();
    let (drawn, pic, with) = loop {
        if let Some(done) = picture(index, 0, |_| Some(look)) {
            break done;
        }
        assert!(since.elapsed() < std::time::Duration::from_secs(10), "never drawn");
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    assert_eq!((drawn, with), (number, look));
    assert!(pic.width > 0 && pic.pixels.iter().any(|p| p[3] > 0));
    // Once drawn, nothing more is drawn for it.
    assert!(picture(index, number, |_| Some(look)).is_none());
    take_away(Place::Top);
}
