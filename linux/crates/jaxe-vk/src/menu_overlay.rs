use std::sync::{Arc, Mutex};

use jaxe_core::hud::ToastView;

use crate::hud::encode;
use crate::hud::font::{self, Font};
use crate::hud::paint::{Align, Canvas, Colour};
use crate::hud::theme::{LINE, MUTED, TEXT};
use crate::vk::compose::glass::Glass;
use crate::vk::ffi::VkExtent2D;

/// A control on the launcher's page.
const CONTROL: Colour = Colour(0x27, 0x27, 0x2b, 255);
const PANEL_BG_ALPHA: u8 = 240;

type Painted = ((u32, u32), [f32; 4], Vec<[u8; 4]>, Option<Glass>);

struct Order {
    panel: Arc<jaxe_core::f10::Panel>,
    extent: (u32, u32),
}

impl Order {
    fn is(&self, panel: &Arc<jaxe_core::f10::Panel>, extent: (u32, u32)) -> bool {
        Arc::ptr_eq(&self.panel, panel) && self.extent == extent
    }
}

#[derive(Default)]
struct Easel {
    /// Asked for and not begun.
    next: Option<Order>,
    begun: Option<Order>,
    /// The last picture made; `None` where it could not be.
    done: Option<(Order, Option<Painted>)>,
}

static EASEL: Mutex<Easel> = Mutex::new(Easel { next: None, begun: None, done: None });
static ORDERED: std::sync::Condvar = std::sync::Condvar::new();

fn painter() {
    let lock = || EASEL.lock().unwrap_or_else(|error| error.into_inner());
    let mut easel = lock();
    loop {
        let Some(order) = easel.next.take() else {
            easel = ORDERED.wait(easel).unwrap_or_else(|error| error.into_inner());
            continue;
        };
        let (panel, extent) = (order.panel.clone(), order.extent);
        easel.begun = Some(order);
        drop(easel);
        let painted = std::panic::catch_unwind(|| crate::hud::menu::paint_glass(&panel, extent)).ok();
        easel = lock();
        if let Some(order) = easel.begun.take() {
            easel.done = Some((order, painted));
        }
    }
}

/// The F10 menu's picture for glass, painted on a thread of its own so that no frame waits for it: `None` until it is
/// there, and `Some(None)` where it could not be painted.
pub(crate) fn menu_picture(panel: &Arc<jaxe_core::f10::Panel>, extent: VkExtent2D) -> Option<Option<Painted>> {
    static THREAD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let there = *THREAD.get_or_init(|| std::thread::Builder::new().name("menu painter".into()).spawn(painter).is_ok());
    if !there {
        return Some(None);
    }
    let extent = (extent.width, extent.height);
    let mut easel = EASEL.lock().unwrap_or_else(|error| error.into_inner());
    if easel.done.as_ref().is_some_and(|(order, _)| order.is(panel, extent)) {
        return easel.done.take().map(|(_, painted)| painted);
    }
    if ![&easel.next, &easel.begun].into_iter().flatten().any(|order| order.is(panel, extent)) {
        easel.next = Some(Order { panel: panel.clone(), extent });
        ORDERED.notify_one();
    }
    None
}

pub enum Notice {
    /// The F10 menu.
    Menu(Arc<jaxe_core::f10::Panel>),
    Exit(f32, u32),
    Toast(ToastView),
}

impl Notice {
    pub(crate) fn matches(&self, other: &Self) -> bool {
        let step = |value: f32, steps: f32| (value.clamp(0.0, 1.0) * steps).round() as u8;
        match (self, other) {
            (Self::Menu(a), Self::Menu(b)) => Arc::ptr_eq(a, b),
            (Self::Exit(a, left), Self::Exit(b, right)) => left == right && step(*a, 120.0) == step(*b, 120.0),
            (Self::Toast(a), Self::Toast(b)) => {
                Arc::ptr_eq(&a.content, &b.content)
                    && step(a.alpha, 60.0) == step(b.alpha, 60.0)
                    && step(a.slide, 60.0) == step(b.slide, 60.0)
            }
            _ => false,
        }
    }

    /// Whether the notice has a picture for glass; the others stay solid.
    pub(crate) fn takes_glass(&self) -> bool {
        matches!(self, Self::Menu(_))
    }

    /// The notice's size, place and pixels, and for `glass` what it asks of the blur behind it.
    pub(crate) fn paint(&self, extent: VkExtent2D, glass: bool) -> Option<Painted> {
        let surface = match self {
            Self::Menu(panel) if glass => return Some(crate::hud::menu::paint_glass(panel, (extent.width, extent.height))),
            Self::Menu(panel) => {
                let (size, placement, pixels) = crate::hud::menu::paint(panel, (extent.width, extent.height));
                return Some((size, placement, pixels, None));
            }
            Self::Exit(held, left) => paint_exit_surface(*held, *left, extent),
            Self::Toast(toast) => paint_achievement_toast(toast, extent),
        }?;
        let pixels = encode::plane_pixels(&surface.canvas, 255, PANEL_BG_ALPHA, Some(&surface.alpha));
        let size = (surface.canvas.width as u32, surface.canvas.height as u32);
        Some((size, surface.placement(extent), pixels, None))
    }
}

pub(crate) struct Surface {
    pub(crate) canvas: Canvas,
    pub(crate) alpha: Vec<u8>,
    pub(crate) x: i32,
    pub(crate) y: i32,
}

impl Surface {
    fn placement(&self, extent: VkExtent2D) -> [f32; 4] {
        let w = extent.width.max(1) as f32;
        let h = extent.height.max(1) as f32;
        [
            self.x as f32 / w,
            self.y as f32 / h,
            (self.x + self.canvas.width as i32) as f32 / w,
            (self.y + self.canvas.height as i32) as f32 / h,
        ]
    }
}

/// A card as the launcher's cards are: the page's colour, a hairline around it, and the accent down its left side as
/// on a chosen row. Lengths are in HUD units.
struct Sheet {
    canvas: Canvas,
    alpha: Vec<u8>,
    scale: f32,
    /// The launcher theme's.
    accent: Colour,
}

impl Sheet {
    /// `None` where the output has no room for a card.
    fn new(wide: f32, tall: f32, extent: VkExtent2D) -> Option<Self> {
        let atlas = font::atlas_for_rows(extent.height);
        let scale = atlas.scale_milli as f32 / 1000.0;
        let px = |units: f32| (units * scale).round() as i32;
        let (w, h) = (px(wide), px(tall));
        if w > extent.width as i32 || h > extent.height as i32 {
            return None;
        }
        let (accent, page) = crate::hud::skin();
        let [accent, page] = [accent, page].map(|[r, g, b]| Colour(r, g, b, 255));
        let mut sheet = Sheet {
            canvas: Canvas::panel(w as usize, h as usize, page, atlas),
            alpha: vec![0; (w * h) as usize],
            scale,
            accent,
        };
        sheet.fill([0.0, 0.0, wide, tall], RADIUS, accent);
        // What is right of the bar covers the accent again; its left corners are round too, so the bar thins out in them.
        sheet.fill([3.0, 0.0, wide - 3.0, tall], RADIUS, page);
        stroke_rounded_rect(&mut sheet.canvas, &mut sheet.alpha, [0, 0, w, h], RADIUS * scale, scale.max(1.0), LINE.alpha(200));
        Some(sheet)
    }

    fn px(&self, units: f32) -> i32 {
        (units * self.scale).round() as i32
    }

    fn fill(&mut self, [x, y, w, h]: [f32; 4], radius: f32, colour: Colour) {
        let area = [self.px(x), self.px(y), self.px(x + w) - self.px(x), self.px(y + h) - self.px(y)];
        fill_rounded_rect(&mut self.canvas, &mut self.alpha, area, radius * self.scale, colour);
    }

    /// `share` of a thin track, in the accent.
    fn bar(&mut self, [x, y, w]: [f32; 3], share: f32) {
        self.fill([x, y, w, 4.0], 2.0, CONTROL);
        if share > 0.0 {
            self.fill([x, y, w * share.min(1.0), 4.0], 2.0, self.accent);
        }
    }

    fn text(&mut self, x: f32, baseline: f32, room: f32, font: Font, text: &str, colour: Colour, align: Align) {
        let text = self.canvas.fit_text(font, text, self.px(room));
        self.canvas.text(self.px(x), self.px(baseline), font, &text, colour, align, 0);
    }

    /// `alpha` fades all of it; its left upper corner goes to `x`, `y`.
    fn place(mut self, x: i32, y: i32, alpha: f32) -> Surface {
        if alpha < 1.0 {
            for a in &mut self.alpha {
                *a = (f32::from(*a) * alpha.max(0.0)).round() as u8;
            }
        }
        // The card itself is solid; only its own alpha lets the picture through.
        if let Some(surface) = &mut self.canvas.surface {
            surface.fill(0);
        }
        Surface { canvas: self.canvas, alpha: self.alpha, x, y }
    }
}

const RADIUS: f32 = 10.0;

pub(crate) fn paint_exit_surface(held: f32, left: u32, extent: VkExtent2D) -> Option<Surface> {
    const WIDE: f32 = 300.0;
    let held = held.clamp(0.0, 1.0);
    let mut card = Sheet::new(WIDE, 58.0, extent)?;
    let accent = card.accent;
    let (label, time) = if held >= 1.0 { ("Closing the game", String::new()) } else { ("Keep holding to quit", format!("{left} s")) };
    card.text(18.0, 27.0, WIDE - 70.0, Font::Value, label, TEXT, Align::Left);
    card.text(WIDE - 18.0, 27.0, 50.0, Font::Value, &time, accent, Align::Right);
    card.bar([18.0, 39.0, WIDE - 36.0], held);
    let x = (extent.width as i32 - card.canvas.width as i32) / 2;
    Some(card.place(x, extent.height as i32 / 20, 1.0))
}

/// In the top right corner, or the top left while the performance panel has the right one; it comes in from the side.
pub(crate) fn paint_achievement_toast(toast: &ToastView, extent: VkExtent2D) -> Option<Surface> {
    const WIDE: f32 = 380.0;
    const TALL: f32 = 92.0;
    const ICON: [f32; 4] = [18.0, 16.0, 44.0, 44.0];
    const TEXT_AT: f32 = 76.0;
    if toast.alpha <= 0.01 {
        return None;
    }
    let mut card = Sheet::new(WIDE, TALL, extent)?;
    let (content, accent) = (&toast.content, card.accent);

    card.fill(ICON, 8.0, accent.alpha(38));
    let icon = ICON.map(|units| card.px(units));
    if !content.icon.as_deref().is_some_and(|path| draw_icon(&mut card, icon, path)) {
        draw_medal(&mut card, icon);
    }

    let worth = if content.gamerscore == 0 { "Platinum".to_owned() } else { format!("{} G", content.gamerscore) };
    let tag = card.canvas.text_width(Font::Label, &worth, 0) as f32 / card.scale + 14.0;
    let right = WIDE - 16.0;
    card.fill([right - tag, 13.0, tag, 20.0], 5.0, accent.alpha(56));
    card.text(right - 7.0, 27.0, tag, Font::Label, &worth, accent, Align::Right);
    card.text(TEXT_AT, 27.0, right - tag - 8.0 - TEXT_AT, Font::Label, "Achievement unlocked", accent, Align::Left);

    card.text(TEXT_AT, 46.0, right - TEXT_AT, Font::Value, &content.name, TEXT, Align::Left);
    card.text(TEXT_AT, 63.0, right - TEXT_AT, Font::Label, &content.description, MUTED, Align::Left);
    let (unlocked, total) = content.tally;
    let count = format!("{unlocked} / {total}");
    let wide = card.canvas.text_width(Font::Label, &count, 0) as f32 / card.scale;
    card.text(right, 81.0, wide + 4.0, Font::Label, &count, MUTED, Align::Right);
    card.bar([18.0, 75.0, right - wide - 10.0 - 18.0], unlocked as f32 / total.max(1) as f32);

    let margin = card.px(24.0);
    let (width, screen) = (card.canvas.width as i32, extent.width as i32);
    let hud = crate::hud::look().corner;
    let away = (toast.slide.clamp(0.0, 1.0) * card.px(40.0) as f32).round() as i32;
    let x = if hud == jaxe_core::hud::Corner::TopRight { (margin - away).max(0) } else { (screen - width - margin + away).min(screen - width) };
    let alpha = toast.alpha;
    Some(card.place(x.max(0), margin, alpha))
}

fn paint_over(canvas: &mut Canvas, alpha: &mut [u8], x: i32, y: i32, c: Colour, cov: f32) {
    if x < 0 || y < 0 || x >= canvas.width as i32 || y >= canvas.height as i32 {
        return;
    }
    let coverage = (cov.clamp(0.0, 1.0) * 255.0).round() as u32;
    if coverage == 0 {
        return;
    }
    let at = y as usize * canvas.width + x as usize;
    canvas.blend(at, c, coverage);
    let src_a = (u32::from(c.3) * coverage / 255).min(255);
    alpha[at] = (src_a + u32::from(alpha[at]) * (255 - src_a) / 255).min(255) as u8;
}

fn fill_rounded_rect(
    canvas: &mut Canvas,
    alpha: &mut [u8],
    [x, y, w, h]: [i32; 4],
    radius: f32,
    c: Colour,
) {
    if w <= 0 || h <= 0 {
        return;
    }
    let r = radius.min(w as f32 * 0.5).min(h as f32 * 0.5).max(0.0);
    let cx = x as f32 + w as f32 * 0.5;
    let cy = y as f32 + h as f32 * 0.5;
    let hx = w as f32 * 0.5 - r;
    let hy = h as f32 * 0.5 - r;
    for row in (y - 1).max(0)..(y + h + 1).min(canvas.height as i32) {
        let py = row as f32 + 0.5;
        let dy = (py - cy).abs() - hy;
        for col in (x - 1).max(0)..(x + w + 1).min(canvas.width as i32) {
            let px = col as f32 + 0.5;
            let dx = (px - cx).abs() - hx;
            let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                paint_over(canvas, alpha, col, row, c, cov);
            }
        }
    }
}

fn stroke_rounded_rect(
    canvas: &mut Canvas,
    alpha: &mut [u8],
    [x, y, w, h]: [i32; 4],
    radius: f32,
    thickness: f32,
    c: Colour,
) {
    if w <= 0 || h <= 0 {
        return;
    }
    let r = radius.min(w as f32 * 0.5).min(h as f32 * 0.5).max(0.0);
    let cx = x as f32 + w as f32 * 0.5;
    let cy = y as f32 + h as f32 * 0.5;
    let hx = w as f32 * 0.5 - r;
    let hy = h as f32 * 0.5 - r;
    let half = thickness * 0.5;
    for row in (y - 1).max(0)..(y + h + 1).min(canvas.height as i32) {
        let py = row as f32 + 0.5;
        let dy = (py - cy).abs() - hy;
        for col in (x - 1).max(0)..(x + w + 1).min(canvas.width as i32) {
            let px = col as f32 + 0.5;
            let dx = (px - cx).abs() - hx;
            let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
            let cov = (half + 0.5 - (d + half).abs()).clamp(0.0, 1.0);
            if cov > 0.0 {
                paint_over(canvas, alpha, col, row, c, cov);
            }
        }
    }
}

/// The achievement's own picture with round corners; `false` where it cannot be read.
fn draw_icon(card: &mut Sheet, [x, y, side, _]: [i32; 4], path: &str) -> bool {
    let Some(picture) = load_cached_icon(path, side.max(1) as u32) else { return false };
    let half = side as f32 / 2.0;
    let radius = 8.0 * card.scale;
    for (column, row, pixel) in picture.enumerate_pixels() {
        let past = |at: u32| (at as f32 + 0.5 - half).abs() - (half - radius);
        let (dx, dy) = (past(column), past(row));
        let cover = (radius + 0.5 - dx.max(0.0).hypot(dy.max(0.0))).clamp(0.0, 1.0);
        let [r, g, b, a] = pixel.0;
        paint_over(&mut card.canvas, &mut card.alpha, x + column as i32, y + row as i32, Colour(r, g, b, a), cover);
    }
    true
}

fn load_cached_icon(path: &str, side: u32) -> Option<image::RgbaImage> {
    static CACHE: Mutex<Option<(String, u32, Option<image::RgbaImage>)>> = Mutex::new(None);
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached_path, cached_side, cached_img)) = guard.as_ref()
        && cached_path == path
        && *cached_side == side
    {
        return cached_img.clone();
    }
    let loaded = image::ImageReader::open(path)
        .ok()
        .and_then(|r| r.with_guessed_format().ok())
        .and_then(|r| r.decode().ok())
        .map(|decoded| decoded.resize_to_fill(side, side, image::imageops::FilterType::Triangle).to_rgba8());
    *guard = Some((path.to_owned(), side, loaded.clone()));
    loaded
}

/// The launcher's medal: a ring over two ribbons.
fn draw_medal(card: &mut Sheet, [x, y, side, _]: [i32; 4]) {
    let unit = side as f32 / 44.0;
    let at = |dx: f32, dy: f32| (x as f32 + dx * unit, y as f32 + dy * unit);
    let thick = 2.0 * unit;
    let ring = |n: i32| {
        let angle = n as f32 / 24.0 * std::f32::consts::TAU;
        at(22.0 + 7.0 * angle.cos(), 18.0 + 7.0 * angle.sin())
    };
    let ribbons = [((17.5, 23.5), (16.0, 33.0)), ((16.0, 33.0), (22.0, 29.5)), ((22.0, 29.5), (28.0, 33.0)), ((28.0, 33.0), (26.5, 23.5))];
    let lines = (0..24).map(|n| (ring(n), ring(n + 1))).chain(ribbons.map(|(a, b)| (at(a.0, a.1), at(b.0, b.1))));
    for (from, to) in lines {
        draw_segment(&mut card.canvas, &mut card.alpha, from, to, thick, card.accent);
    }
}

fn draw_segment(
    canvas: &mut Canvas,
    alpha: &mut [u8],
    a: (f32, f32),
    b: (f32, f32),
    thickness: f32,
    c: Colour,
) {
    let half = thickness * 0.5;
    let pad = half + 1.5;
    let x0 = (a.0.min(b.0) - pad).floor() as i32;
    let x1 = (a.0.max(b.0) + pad).ceil() as i32;
    let y0 = (a.1.min(b.1) - pad).floor() as i32;
    let y1 = (a.1.max(b.1) + pad).ceil() as i32;
    for row in y0..=y1 {
        let py = row as f32 + 0.5;
        for col in x0..=x1 {
            let px = col as f32 + 0.5;
            let cov = (half + 0.5 - dist_to_segment((px, py), a, b)).clamp(0.0, 1.0);
            if cov > 0.0 {
                paint_over(canvas, alpha, col, row, c, cov);
            }
        }
    }
}

fn dist_to_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let vx = b.0 - a.0;
    let vy = b.1 - a.1;
    let len2 = vx * vx + vy * vy;
    if len2 <= 1e-6 {
        return (p.0 - a.0).hypot(p.1 - a.1);
    }
    let t = (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / len2).clamp(0.0, 1.0);
    (p.0 - (a.0 + vx * t)).hypot(p.1 - (a.1 + vy * t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_is_painted_beside_the_frames_and_the_newest_panel_wins() {
        let panel = |tab| {
            let mut sheet = crate::hud::sample_sheet();
            sheet.tab = tab;
            Arc::new(jaxe_core::f10::Panel { columns: 76, rows: Vec::new(), sheet: Some(sheet) })
        };
        let extent = VkExtent2D { width: 1280, height: 720 };
        let wait = |panel: &Arc<_>| {
            let from = std::time::Instant::now();
            loop {
                if let Some(painted) = menu_picture(panel, extent) {
                    return painted.expect("it paints");
                }
                assert!(from.elapsed() < std::time::Duration::from_secs(20), "it never came");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let panels = [panel(0), panel(1), panel(2)];
        for panel in &panels {
            assert!(menu_picture(panel, extent).is_none(), "no frame waits");
        }
        let (size, _, pixels, glass) = wait(&panels[2]);
        let straight = crate::hud::menu::paint_glass(&panels[2], (1280, 720));
        assert!(size == straight.0 && pixels == straight.2 && glass.is_some());
        assert!(wait(&panels[0]).2 != pixels);
    }

    #[test]
    fn exit_sign_progress_bar_grows_with_hold_fraction() {
        let extent = VkExtent2D { width: 1920, height: 1080 };
        let (accent, _) = crate::hud::skin();
        let count_accent = |held: f32| {
            let surface = paint_exit_surface(held, 1, extent).unwrap();
            surface.canvas.pixels.iter().filter(|&&p| p == accent).count()
        };
        let empty = count_accent(0.0);
        let quarter = count_accent(0.25) - empty;
        let three_quarters = count_accent(0.75) - empty;
        assert!(
            three_quarters > quarter * 2,
            "empty={empty}, quarter={quarter}, three_quarters={three_quarters}"
        );
    }
    #[test]
    fn achievement_toast_renders_inside_bounds_and_respects_fade() {
        let extent = VkExtent2D { width: 1920, height: 1080 };
        let full = ToastView {
            content: Arc::new(jaxe_core::hud::Toast {
                id: "1".into(),
                name: "Welcome to the Coast".into(),
                description: "Complete the opening prologue.".into(),
                gamerscore: 15,
                icon: None,
                tally: (7, 55),
            }),
            alpha: 1.0,
            slide: 0.0,
        };
        let surface = paint_achievement_toast(&full, extent).expect("toast paints");
        for (width, height) in [(640, 480), (1280, 800), (1920, 1080), (3440, 1440), (3840, 2160)] {
            for (slide, alpha) in [(0.0, 1.0), (1.0, 0.5)] {
                let extent = VkExtent2D { width, height };
                let [l, t, r, b] = paint_achievement_toast(&ToastView { slide, alpha, ..full.clone() }, extent).unwrap().placement(extent);
                assert!(l >= 0.0 && t >= 0.0 && r <= 1.0 && b <= 1.0, "{width}x{height}: {l} {t} {r} {b}");
            }
        }
        // It shows how many are unlocked by now.
        let mut more = full.clone();
        Arc::make_mut(&mut more.content).tally = (40, 55);
        assert_ne!(surface.canvas.pixels, paint_achievement_toast(&more, extent).unwrap().canvas.pixels);
        let faded = paint_achievement_toast(&ToastView { alpha: 0.5, ..full.clone() }, extent).unwrap();
        assert!(faded.alpha.iter().all(|&a| a <= 128) && surface.alpha.contains(&255));

        let dir = tempfile::tempdir().unwrap();
        let icon_path = dir.path().join("badge.png");
        image::RgbaImage::from_pixel(16, 16, image::Rgba([0x22, 0xbb, 0x44, 0xff]))
            .save(&icon_path)
            .unwrap();
        let mut with_icon = full.clone();
        Arc::make_mut(&mut with_icon.content).icon = Some(icon_path.to_string_lossy().into_owned());
        let icon_surface = paint_achievement_toast(&with_icon, extent).expect("icon toast paints");
        assert_ne!(surface.canvas.pixels, icon_surface.canvas.pixels, "cached icon paints");

        // Missing or unreadable icon paths cache the failure and fall back to the medal.
        let broken_path = dir.path().join("corrupt.png");
        std::fs::write(&broken_path, b"not-an-image").unwrap();
        let mut broken_icon = full.clone();
        Arc::make_mut(&mut broken_icon.content).icon = Some(broken_path.to_string_lossy().into_owned());
        let fallback_surface = paint_achievement_toast(&broken_icon, extent).expect("broken icon falls back");
        assert_eq!(fallback_surface.canvas.pixels, surface.canvas.pixels);
        std::fs::write(&broken_path, std::fs::read(&icon_path).unwrap()).unwrap();
        let cached_miss_surface = paint_achievement_toast(&broken_icon, extent).expect("negative cache avoids re-open");
        assert_eq!(cached_miss_surface.canvas.pixels, surface.canvas.pixels);

        let mut no_desc = full.clone();
        Arc::make_mut(&mut no_desc.content).description = String::new();
        assert!(paint_achievement_toast(&no_desc, extent).is_some());

        let mut long_name = full.clone();
        Arc::make_mut(&mut long_name.content).name = "A Very Long Achievement Name That Should Truncate Cleanly".into();
        assert!(paint_achievement_toast(&long_name, extent).is_some());

        let hidden = ToastView { alpha: 0.0, ..full };
        assert!(paint_achievement_toast(&hidden, extent).is_none());
    }
}
