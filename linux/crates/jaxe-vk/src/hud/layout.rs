//! Where everything of the HUD goes. Lengths are in HUD units (a pixel at 1080 rows).

use super::font::Font;
use super::paint::{Align, Canvas, Colour};
use super::theme::{PAGE, TEXT};
use crate::d3d12x::{
    accounts::{Cpu, CpuThread},
    usage::SLICES,
};

/// What the host measured, read a few times a second. Zero or empty is not known and is left out.
#[derive(Clone, Default)]
pub(crate) struct Stats {
    pub output: (u32, u32),
    pub hdr: bool,
    pub card_busy_percent: Option<u32>,
    pub card_power_w: Option<f32>,
    pub card_mhz: Option<u32>,
    pub card_celsius: Option<u32>,
    pub vram_used: u64,
    pub vram_total: u64,
    /// The title's images, its other memory, and the host's own.
    pub vram_parts: [u64; 3],
    pub evicted: u64,
    /// VmRSS: the resident anon, file-backed and shared pages of this process.
    pub ram_used: u64,
    pub ram_total: u64,
    pub ram_available: u64,
    /// How long the game has run.
    pub session_s: u64,
    pub adapter: String,
    pub allocated: Option<(u64, [u64; SLICES])>,
    /// This process's share of all processors.
    pub cpu_percent: Option<f32>,
    pub cpu: Option<Cpu>,
    pub upscaler_configured: &'static str,
    pub upscaler: Option<Upscaler>,
    /// The frame generation AMD's DLL runs: "FSR 4.0.1" and its method, "ML".
    pub frame_generation: Option<(String, String)>,
    /// `display.ray_tracing` as it is now, "On", "Off" or "Custom", and Custom's traced parts.
    pub ray_tracing: (&'static str, &'static str),
    /// Whether Anti-Lag 2 holds the title's frames; `None` where the driver does not offer it.
    pub anti_lag: Option<bool>,
    /// Errors and warnings logged since the start.
    pub logged: (u64, u64),
    /// The build's short revision.
    pub build: &'static str,
}

/// The upscaler the title's upscaling runs on, and the sizes of its last upscaling (zero before the first).
#[derive(Clone, Default)]
pub(crate) struct Upscaler {
    /// "FSR 4.1.2".
    pub name: String,
    /// "Quality · FP8".
    pub note: String,
    pub render: (u32, u32),
    pub output: (u32, u32),
}

pub(crate) struct Layout {
    pub canvas: Canvas,
    pub scale: f32,
    /// How much of each canvas pixel is drawn; `None` draws all of it.
    pub alpha: Option<Vec<u8>>,
}

/// The typing test's dark edge around its letters.
const EDGE: Colour = Colour(0, 0, 0, 255);

/// The name a thread was given and its role, or its role and tid when the title named it nothing.
pub(super) fn thread_row(thread: &CpuThread) -> String {
    if thread.name.is_empty() {
        format!("{} {}", thread.class, thread.tid)
    } else {
        format!("{} [{}]", thread.name, thread.class)
    }
}

/// Chooses one overlay for the whole present, including its backdrop.
#[derive(Clone, Default)]
pub enum BenchmarkLayer {
    #[default]
    None,
    Curtain,
    /// The gym screens' typing test (`keyboard_events::typing`): the word to type, large.
    Typing(super::TypingView),
}

/// What covers the picture while a flight's first shot is made ready.
pub(super) fn curtain(output: (u32, u32)) -> Canvas {
    let (width, height) = (output.0 as usize, output.1 as usize);
    let mut canvas = Canvas::new(width, height, PAGE, super::font::atlas_for_rows(output.1));
    canvas.heading(width as i32 / 2, height as i32 / 2, "Loading benchmark...", TEXT, Align::Center);
    canvas
}

/// The typing test's letters to come, and its typed ones.
const TYPING_LIGHT: Colour = Colour(255, 255, 255, 255);
const TYPING_DIM: Colour = Colour(150, 150, 150, 255);

/// The typing test's word over the picture, with no panel behind it, in the manner of the title's
/// own prompts: light capitals with a dark edge, the typed ones dim, the next one in a key cap's
/// ring, and a small word above for what typing does now. While no letter is taken (`waiting`: the
/// hold at full, the rest) the whole word is dim and no letter is ringed. Returns
/// the canvas and how much of each of its pixels is drawn, as `Layout::alpha` does.
///
/// The word is the HUD's largest type drawn larger still: smoothed between its texels, then made
/// sharp again around half coverage. A word too wide for the picture is drawn smaller.
pub(super) fn typing_panel(output: (u32, u32), view: super::TypingView) -> (Canvas, Vec<u8>) {
    let atlas = super::font::atlas_for_rows(output.1);
    let big = super::font::atlases().last().unwrap_or(atlas);
    // Sizes are given as they are on 1440 rows.
    let rows = |n: i32| (output.1 as i32 * n / 1440).max(1);
    let font = Font::Value;
    let source_cap = (-i32::from(big.glyph(font, 'H').top)).max(1);
    let probe = Canvas::new(1, 1, EDGE, big);
    let advance = |ch: char| probe.text_width(font, ch.encode_utf8(&mut [0; 4]), 0);
    let waiting = view.waiting;
    let typed = view.typed.min(view.word.len());
    let next = |at: usize| !waiting && at == typed;
    let edge = rows(3);
    // The word's width with capitals `cap` pixels tall: a key cap is two capitals across.
    let measure = |cap: i32| -> i32 {
        let scale = cap as f32 / source_cap as f32;
        let letters: i32 = view
            .word
            .chars()
            .enumerate()
            .map(|(at, ch)| if next(at) { cap * 2 } else { (advance(ch) as f32 * scale).ceil() as i32 })
            .sum();
        letters + cap / 4 * (view.word.chars().count() as i32 - 1).max(0)
    };
    let room = (output.0 as i32 - 2 * edge).max(1);
    // As tall as the title's own "REPS" beside it.
    let mut cap = rows(38);
    if measure(cap) > room {
        cap = (cap * room / measure(cap) - 1).max(1);
    }
    let (word_w, ring, gap) = (measure(cap).min(room), cap * 2, cap / 4);
    let scale = cap as f32 / source_cap as f32;

    let caption = match (waiting, view.lowering) {
        (true, true) => "HOLD",
        (true, false) => "REST",
        (false, true) => "LOWER",
        (false, false) => "LIFT",
    };
    let caption_base = edge + rows(22);
    let ring_top = caption_base + rows(10);
    let baseline = ring_top + ring / 2 + cap / 2;
    let width = word_w.max(probe.text_width(Font::Caps, caption, 64 * 2)) + 2 * edge;
    let height = ring_top + ring + edge;
    let (w, h) = (width as usize, height as usize);
    let mut canvas = Canvas::new(w, h, EDGE, atlas);
    // What is drawn, light on dark, for the edge.
    let mut ink = Canvas::new(w, h, EDGE, atlas);
    let mut put = |x: i32, y: i32, colour: Colour, cover: u8, drawn: u8| {
        if x < 0 || y < 0 || x >= width || y >= height {
            return;
        }
        let at = y as usize * w + x as usize;
        let lit = |c: u8| ((u16::from(c) * u16::from(cover) + 127) / 255) as u8;
        let pixel = &mut canvas.pixels[at];
        *pixel = [pixel[0].max(lit(colour.0)), pixel[1].max(lit(colour.1)), pixel[2].max(lit(colour.2))];
        ink.pixels[at] = [ink.pixels[at][0].max(drawn); 3];
    };

    let mut pen = (width - word_w) / 2;
    for (at, ch) in view.word.chars().enumerate() {
        let letter_w = (advance(ch) as f32 * scale).ceil() as i32;
        let (left, colour) = if next(at) {
            // The key cap: a dark disc in a light ring, the letter in its middle.
            let (cx, cy, r) = (pen as f32 + ring as f32 / 2.0, (ring_top + ring / 2) as f32, ring as f32 / 2.0 - 1.0);
            let thick = (ring as f32 / 22.0).max(2.0);
            for y in ring_top..ring_top + ring {
                for x in pen..pen + ring {
                    let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                    let disc = (r - d + 0.5).clamp(0.0, 1.0);
                    let band = ((r - d).min(d - (r - thick)) + 0.5).clamp(0.0, 1.0);
                    put(x, y, TYPING_LIGHT, (band * 255.0) as u8, (disc * 255.0) as u8);
                }
            }
            (pen + (ring - letter_w) / 2, TYPING_LIGHT)
        } else {
            (pen, if waiting || at < typed { TYPING_DIM } else { TYPING_LIGHT })
        };
        // The letter at its own size, then each pixel of it here from the four texels around its place there.
        let pad = 2;
        let (small_w, small_h) = (advance(ch) + 2 * pad, source_cap + source_cap / 3 + 2 * pad);
        let mut small = Canvas::new(small_w as usize, small_h as usize, EDGE, big);
        small.text(pad, pad + source_cap, font, ch.encode_utf8(&mut [0; 4]), TYPING_LIGHT, Align::Left, 0);
        let texel = |x: i32, y: i32| f32::from(small.pixels[(y.clamp(0, small_h - 1) * small_w + x.clamp(0, small_w - 1)) as usize][0]);
        let (from_x, from_y) = (left - (pad as f32 * scale) as i32, baseline - ((pad + source_cap) as f32 * scale) as i32);
        for row in 0..(small_h as f32 * scale).ceil() as i32 {
            for col in 0..(small_w as f32 * scale).ceil() as i32 {
                let (u, v) = ((col as f32 + 0.5) / scale - 0.5, (row as f32 + 0.5) / scale - 0.5);
                let (x0, y0) = (u.floor(), v.floor());
                let (fx, fy) = (u - x0, v - y0);
                let (x0, y0) = (x0 as i32, y0 as i32);
                let cover = (texel(x0, y0) * (1.0 - fx) + texel(x0 + 1, y0) * fx) * (1.0 - fy)
                    + (texel(x0, y0 + 1) * (1.0 - fx) + texel(x0 + 1, y0 + 1) * fx) * fy;
                let cover = if scale > 1.0 { ((cover - 88.0) * 255.0 / 80.0).clamp(0.0, 255.0) } else { cover } as u8;
                if cover > 0 {
                    put(from_x + col, from_y + row, colour, cover, cover);
                }
            }
        }
        pen += if next(at) { ring } else { letter_w } + gap;
    }
    canvas.text(width / 2, caption_base, Font::Caps, caption, TYPING_LIGHT, Align::Center, 64 * 2);
    ink.text(width / 2, caption_base, Font::Caps, caption, TYPING_LIGHT, Align::Center, 64 * 2);
    let alpha = edged(&ink, edge.min(4));
    (canvas, alpha)
}

/// Each pixel's alpha: the most coverage within `radius` of it, doubled, a row pass then a column pass: this picture is larger and is made again at each letter typed.
fn edged(ink: &Canvas, radius: i32) -> Vec<u8> {
    let (w, h) = (ink.width as i32, ink.height as i32);
    let mut across = vec![0u8; ink.pixels.len()];
    for y in 0..h {
        for x in 0..w {
            let most = (x - radius).max(0)..=(x + radius).min(w - 1);
            across[(y * w + x) as usize] = most.map(|sx| ink.pixels[(y * w + sx) as usize][0]).max().unwrap_or(0);
        }
    }
    let mut alpha = vec![0u8; ink.pixels.len()];
    for y in 0..h {
        for x in 0..w {
            let most = (y - radius).max(0)..=(y + radius).min(h - 1);
            alpha[(y * w + x) as usize] = most.map(|sy| across[(sy * w + x) as usize]).max().unwrap_or(0).saturating_mul(2);
        }
    }
    alpha
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::PathBuf;

    use super::*;
    use jaxe_core::hud::Level;

    use crate::hud::font::atlas_for_rows;
    use crate::hud::model::{Frames, Times};
    use crate::hud::perf::lay_out;

    #[test]
    fn the_curtain_fills_the_output_and_says_what_it_waits_for() {
        let image = curtain((400, 200));
        assert_eq!((image.width, image.height), (400, 200));
        assert_eq!(image.pixels[0], [PAGE.0, PAGE.1, PAGE.2]);
        assert!(image.pixels.iter().any(|pixel| pixel[0] > 160), "a legible label");
    }

    pub(in crate::hud) fn full_stats() -> Stats {
        Stats {
            output: (3840, 2160),
            card_busy_percent: Some(97),
            card_power_w: Some(220.0),
            card_mhz: Some(2790),
            card_celsius: Some(61),
            cpu_percent: Some(38.0),
            ram_total: 64 << 30,
            ram_available: 40 << 30,
            session_s: 3725,
            vram_used: 9 << 30,
            vram_total: 12 << 30,
            vram_parts: [3 << 30, 2 << 30, 1 << 30],
            ram_used: 13 << 30,
            adapter: "AMD Radeon RX 9070 GRE".into(),
            allocated: Some((8 << 30, [1 << 30, 3 << 30, 1 << 30, 1 << 30, 2 << 30])),
            cpu: Some(Cpu {
                process_percent: 241.0,
                threads: vec![
                    CpuThread { tid: 101, name: "Frame submit".into(), class: "title", percent: 85.0 },
                    CpuThread { tid: 202, name: "present (clock)".into(), class: "present", percent: 51.0 },
                    CpuThread { tid: 303, name: String::new(), class: "title", percent: 42.0 },
                ],
            }),
            upscaler_configured: "quality",
            upscaler: Some(Upscaler {
                name: "FSR 4.1.2".into(),
                note: "Quality \u{b7} FP8".into(),
                render: (2560, 1440),
                output: (3840, 2160),
            }),
            frame_generation: Some(("FSR 4.0.1".into(), "ML".into())),
            ray_tracing: ("Custom", "Refl \u{b7} Shadow"),
            anti_lag: Some(true),
            logged: (0, 4),
            build: "4d35ecd0",
            ..Stats::default()
        }
    }

    #[test]
    fn a_named_thread_shows_its_name_and_role_and_an_unnamed_one_its_role_and_tid() {
        let named = CpuThread { tid: 41, name: "Frame submit".into(), class: "title", percent: 0.0 };
        let unnamed = CpuThread { tid: 4242, name: String::new(), class: "title", percent: 0.0 };
        assert_eq!(thread_row(&named), "Frame submit [title]");
        assert_eq!(thread_row(&unnamed), "title 4242");
    }

    #[test]
    fn every_level_fits_its_picture_and_leaves_its_corners_to_the_game() {
        let times = Times { fps: 60.0, frame_ms: 16.7, low_fps: 50.0, max_ms: 21.0, ..Times::default() };
        for rows in [720, 1080, 1440, 2160] {
            let heights = [Level::Mini, Level::Fps, Level::Frame, Level::Full].map(|level| {
                let l = lay_out(level, rows, atlas_for_rows(rows), &Frames::default(), &times, &full_stats());
                let (w, h) = (l.canvas.width, l.canvas.height);
                let alpha = l.alpha.expect("no alpha");
                assert_eq!((l.canvas.pixels.len(), alpha.len()), (w * h, w * h));
                assert!([0, w - 1, (h - 1) * w, w * h - 1].iter().all(|&at| alpha[at] == 0), "{level:?}: a corner is covered");
                assert!(alpha.contains(&255), "{level:?}: nothing drawn");
                assert!(h < rows as usize, "{level:?}: {h} of {rows} rows");
                h
            });
            assert!(heights[1] < heights[2] && heights[2] < heights[3], "{heights:?}");
        }
    }

    #[test]
    fn a_panel_without_readings_still_draws() {
        for level in [Level::Mini, Level::Fps, Level::Frame, Level::Full] {
            let l = lay_out(level, 1080, atlas_for_rows(1080), &Frames::default(), &Times::default(), &Stats::default());
            assert!(l.canvas.width > 0, "{level:?}");
        }
    }

    fn level_name(level: Level) -> &'static str {
        match level {
            Level::Off => "off",
            Level::Mini => "mini",
            Level::Fps => "fps",
            Level::Frame => "frame",
            Level::Full => "full",
        }
    }

    /// `TYPING_PANEL_PICTURE=/file.png` also writes the panel for a look.
    #[test]
    fn the_typing_word_has_no_panel_dims_typed_letters_and_rings_the_next() {
        use crate::hud::TypingView;
        let count = |canvas: &Canvas, colour: [u8; 3]| canvas.pixels.iter().filter(|&&p| p == colour).count();
        let (light, dim) = ([255; 3], [150; 3]);
        let view = |typed| TypingView { word: "QUADS", typed, lowering: false, waiting: false };
        let (start, alpha) = typing_panel((2560, 1440), view(0));
        assert_eq!(alpha.len(), start.width * start.height);
        assert!(start.width <= 2560 / 2 && start.height <= 1440 / 4, "a word, not the screen");
        // No panel: the corners and most of the canvas leave the picture as it is, and what is lit is drawn.
        let last = alpha.len() - 1;
        assert!([0, start.width - 1, last + 1 - start.width, last].iter().all(|&at| alpha[at] == 0));
        assert!(alpha.iter().filter(|&&a| a >= 128).count() < alpha.len() / 2);
        assert!((0..alpha.len()).filter(|&at| start.pixels[at] == light).all(|at| alpha[at] == 255));
        // (A few pixels on a light letter's rim are as dark as a dim letter's middle.)
        assert!(count(&start, dim) < 50, "nothing typed");
        assert!(count(&start, light) > 150);

        // Typed letters are dim, and the key cap's ring has moved to the third letter.
        let (two, two_alpha) = typing_panel((2560, 1440), view(2));
        assert!(count(&two, dim) > 150, "Q and U typed");
        let ring_left = |canvas: &Canvas| {
            let row = canvas.height / 2;
            (0..canvas.width).find(|&x| canvas.pixels[row * canvas.width + x] == light).unwrap()
        };
        assert!(ring_left(&two) > ring_left(&start) + 40, "two letters to the right");

        // The hold at full: the whole word dim and no letter ringed; only the small word above is light.
        let waiting = TypingView { word: "QUADS", typed: 0, lowering: true, waiting: true };
        let (hold, _) = typing_panel((2560, 1440), waiting);
        assert!(count(&hold, dim) > count(&two, dim));
        assert!(count(&hold, light) < count(&start, light) / 4);

        // A word too wide for the picture is drawn smaller, inside it.
        let long = TypingView { word: "HYPERTROPHYWWWWWWWWWWWW", typed: 0, lowering: false, waiting: false };
        let (narrow, _) = typing_panel((640, 1440), long);
        assert!(narrow.width <= 640 && narrow.height < start.height);
        if let Some(file) = std::env::var_os("TYPING_PANEL_PICTURE") {
            std::fs::write(file, crate::hud::paint::png_with_alpha(&two, Some(&two_alpha))).unwrap();
        }
    }

    /// Compares each panel with the checksum of its picture. `HUD_PANEL_PICTURES=/dir` writes the pictures there instead,
    /// for a look before a new checksum goes in.
    #[test]
    fn the_panels_match_their_pictures() {
        /// FNV-1a of each PNG file.
        const PICTURES: [(&str, u64); 6] = [
            ("panel-mini-1080.png", 0x69ff_209a_2504_9756),
            ("panel-fps-1080.png", 0x9195_e970_662c_224c),
            ("panel-frame-1080.png", 0x3566_2329_cb31_d749),
            ("panel-full-1080.png", 0xb1a9_afc2_872b_15cd),
            ("panel-full-bg50-1080.png", 0x75c8_02a9_f0fe_bdc1),
            ("panel-mini-fg-1080.png", 0x6a0b_bb79_3d47_a182),
        ];
        let regenerate = std::env::var_os("HUD_PANEL_PICTURES").map(PathBuf::from);
        let run = |generated: bool| {
            let mut frames = crate::hud::model::Frames::default();
            let mut now = 1u64;
            for i in 0..360u64 {
                frames.frame(now, generated.then_some(2 * i), None);
                now += 16_000_000 + i * 7919 % 1_500_000;
            }
            frames
        };
        let levels = [Level::Mini, Level::Fps, Level::Frame, Level::Full].map(|level| (level, ""));
        // Mini with frame generation: the frames shown in brackets.
        for (level, note) in levels.into_iter().chain([(Level::Mini, "-fg")]) {
            let mut frames = run(!note.is_empty());
            let times = frames.times();
            let layout = lay_out(level, 1080, atlas_for_rows(1080), &frames, &times, &full_stats());
            let mut pictures = vec![(
                format!("panel-{}{note}-1080.png", level_name(level)),
                crate::hud::paint::png_with_alpha(&layout.canvas, layout.alpha.as_deref()),
            )];
            // The Full panel at `display.perf_hud_background = 0.5`: its background half see-through, what is
            // drawn on it solid.
            if level == Level::Full {
                let alpha: Vec<u8> = crate::hud::encode::plane_pixels(&layout.canvas, 255, 128, layout.alpha.as_deref())
                    .iter()
                    .map(|pixel| pixel[3])
                    .collect();
                pictures.push(("panel-full-bg50-1080.png".into(), crate::hud::paint::png_with_alpha(&layout.canvas, Some(&alpha))));
            }
            for (name, bytes) in pictures {
                if let Some(directory) = &regenerate {
                    std::fs::write(directory.join(&name), bytes).unwrap();
                } else {
                    let sum = bytes
                        .iter()
                        .fold(0xcbf2_9ce4_8422_2325_u64, |sum, &byte| (sum ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
                    let expected = PICTURES.iter().find(|(known, _)| *known == name).map(|&(_, sum)| sum);
                    assert_eq!(Some(sum), expected, "{name} looks different, its checksum is now {sum:#018x}");
                }
            }
        }
    }
}
