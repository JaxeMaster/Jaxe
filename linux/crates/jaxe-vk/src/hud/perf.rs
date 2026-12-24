//! What the performance panel says at each level: Mini the frame rate alone, FPS one strip, Frame the compact card,
//! Full the whole card with the memory by use and the busiest threads.

use jaxe_core::hud::Level;

use super::font::Atlas;
use super::glass;
use super::layout::{Layout, Stats, Upscaler, thread_row};
use super::model::{Frames, Times};
use super::paint::Canvas;
use super::panel::{self, CYAN, DIM, GREEN, HEADING, ORANGE, PINK, Rgb, Row, Span, Style, TEXT, VALUE, WHITE};

/// The card's width in characters, whatever its figures, so it does not jump as they change.
const COLUMNS: usize = 38;
/// A bar takes three of a character's twelve pixels.
pub(super) const BARS: usize = COLUMNS * 4;
/// Images, title, host; then acceleration structures, textures, render targets, buffers, other.
pub(super) const ORIGINS: [(&str, Rgb); 3] = [("Images", [255, 146, 72]), ("Title", [86, 156, 255]), ("Host", [184, 124, 255])];
pub(super) const USES: [(&str, Rgb); 5] = [
    ("Ray tracing", [255, 98, 124]),
    ("Textures", [255, 146, 72]),
    ("Render targets", [96, 206, 124]),
    ("Buffers", [184, 124, 255]),
    ("Other", [136, 140, 150]),
];
const UNNAMED: Rgb = [84, 92, 110];

/// The panel for `level` (never `Off`).
pub(super) fn lay_out(level: Level, output_rows: u32, atlas: &'static Atlas, frames: &Frames, times: &Times, stats: &Stats) -> Layout {
    let (columns, rows, style) = content(level, frames, times, stats);
    let mut scale = first_scale(output_rows);
    let mut picture = panel::draw(columns, &rows, style, scale);
    while picture.height + 2 * (24.0 * scale) as usize > output_rows as usize && scale > 0.5 {
        scale -= 0.125;
        picture = panel::draw(columns, &rows, style, scale);
    }
    Layout {
        canvas: Canvas {
            width: picture.width,
            height: picture.height,
            pixels: picture.pixels,
            atlas,
            surface: (style != Style::Bare).then_some(picture.surface),
        },
        scale,
        alpha: Some(picture.alpha),
    }
}

fn content(level: Level, frames: &Frames, times: &Times, stats: &Stats) -> (usize, Vec<Row>, Style) {
    let (rows, style) = match level {
        Level::Mini => (vec![Row::Head(rate(times))], Style::Bare),
        Level::Fps => (vec![Row::Text(strip(times, stats))], Style::Strip),
        _ => (card(level, frames, times, stats), Style::Card),
    };
    let (columns, rows) = fit(rows, style);
    (columns, rows, style)
}

/// 3/4 up to 1440 rows, where the font's 18-pixel lines are a little above usual text; in eighths.
fn first_scale(output_rows: u32) -> f32 {
    ((output_rows as f32 / 1440.0).max(1.0) * 6.0).round() / 8.0
}

/// The panel for `level` painted for glass, and its scale; `None` for Mini, which is text without a panel.
pub(super) fn glass(
    level: Level,
    output_rows: u32,
    frames: &Frames,
    times: &Times,
    stats: &Stats,
    opacity: u8,
    background: u8,
) -> Option<(glass::Picture, f32)> {
    let (columns, rows, style) = content(level, frames, times, stats);
    let kind = match style {
        Style::Bare => return None,
        Style::Strip => glass::Kind::Strip,
        Style::Card => glass::Kind::Card,
    };
    let (_, height) = glass::size(columns, &rows, kind);
    let mut scale = first_scale(output_rows);
    while (height as f32 + 48.0) * scale > output_rows as f32 && scale > 0.5 {
        scale -= 0.125;
    }
    Some((glass::draw(columns, &rows, kind, scale, opacity, background), scale))
}

/// Where a span that ends at the right edge starts, until `fit` places it.
const RIGHT: usize = usize::MAX;

fn span(column: usize, text: impl Into<String>, colour: Rgb) -> Span {
    Span { column, text: text.into(), colour }
}

fn line(label: &str, value: impl Into<String>, colour: Rgb) -> Row {
    Row::Text(vec![span(0, label, DIM), span(RIGHT, value, colour)])
}

/// The grid's width, a card's or what one line needs, and the rows with their right-hand spans against its edge.
fn fit(mut rows: Vec<Row>, style: Style) -> (usize, Vec<Row>) {
    let columns = match rows.first() {
        Some(row @ (Row::Text(spans) | Row::Head(spans))) if style != Style::Card => {
            let wide = |n: usize| if n == 0 && matches!(row, Row::Head(_)) { 2 } else { 1 };
            spans.iter().enumerate().map(|(n, s)| s.column + s.text.chars().count() * wide(n)).max().unwrap_or(1)
        }
        _ => COLUMNS,
    };
    for row in &mut rows {
        if let Row::Text(spans) | Row::Head(spans) = row {
            for s in spans.iter_mut().filter(|s| s.column == RIGHT) {
                s.column = columns.saturating_sub(s.text.chars().count());
            }
        }
    }
    (columns, rows)
}

/// The frame rate large, the rate shown with frame generation in brackets, and "FPS".
fn rate(times: &Times) -> Vec<Span> {
    if times.fps <= 0.0 {
        return vec![span(0, "-", DIM), span(3, "FPS", HEADING)];
    }
    let rate = format!("{:.0}", times.fps);
    let mut after = rate.len() * 2 + 1;
    let mut out = vec![span(0, rate, WHITE)];
    if let Some(shown) = times.shown_fps {
        let shown = format!("({shown:.0})");
        let width = shown.len();
        out.push(span(after, shown, GREEN));
        after += width + 1;
    }
    out.push(span(after, "FPS", HEADING));
    out
}

fn strip(times: &Times, stats: &Stats) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let mut column = 0;
    let mut push = |text: String, colour, gap| {
        let width = text.chars().count();
        spans.push(span(column, text, colour));
        column += width + gap;
    };
    if times.shown_fps.is_some() {
        push("GAME".into(), VALUE, 1);
    }
    if times.fps > 0.0 {
        push(format!("{:>3.0} FPS", times.fps), WHITE, 1);
        push(format!("{:>5.1} ms", times.frame_ms), VALUE, 2);
    } else {
        push(" -- FPS    -- ms".into(), DIM, 2);
    }
    if let Some(shown) = times.shown_fps {
        push(format!("OUT {shown:>3.0} FPS"), GREEN, 2);
    }
    for (label, load) in [("CPU", stats.cpu_percent), ("GPU", stats.card_busy_percent.map(|busy| busy as f32))] {
        push(label.into(), VALUE, 1);
        match load {
            Some(load) => push(format!("{load:>3.0}%"), WHITE, 2),
            None => push(" --%".into(), DIM, 2),
        }
    }
    spans
}

fn card(level: Level, frames: &Frames, times: &Times, stats: &Stats) -> Vec<Row> {
    let full = level == Level::Full;
    let mut rows = Vec::new();
    if full {
        system(&mut rows, stats);
    }
    let mut head = rate(times);
    if times.fps > 0.0 {
        head.push(span(RIGHT, format!("{:.1} MS", times.frame_ms), WHITE));
    }
    rows.push(Row::Head(head));
    // The graph's top is the longest frame, at least one at 30 a second; one more than half again the median is a hitch.
    let top = times.max_ms.max(1000.0 / 30.0);
    let bars = frames.columns(BARS).into_iter().map(|ns| {
        let ms = ns as f32 / 1e6;
        ((ms / top * 255.0).clamp(0.0, 255.0) as u8, if ms > 1.5 * times.p50_ms { PINK } else { WHITE })
    });
    rows.push(Row::Bars(bars.collect()));

    let low = |fps: f32| if fps > 0.0 { format!("{fps:.0}") } else { "-".into() };
    if full {
        for (name, fps) in [("1% low", times.low_fps), ("0.1% low", times.low_01_fps)] {
            if fps > 0.0 {
                rows.push(line(name, rate_and_time(1000.0 / fps), VALUE));
            } else {
                rows.push(line(name, "-", DIM));
            }
        }
        rows.push(line("longest", rate_and_time(times.max_ms), DIM));
    } else {
        rows.push(line("LOWS 1% / 0.1%", format!("{} / {} fps", low(times.low_fps), low(times.low_01_fps)), VALUE));
    }
    rows.push(match times.stutters {
        Some((count, share)) => line("STUTTER", format!("{share:.1} %  ({count})"), if share >= 1.0 { PINK } else { VALUE }),
        None => line("STUTTER", "-", DIM),
    });

    rows.push(line("CPU", stats.cpu_percent.map_or("-".into(), |p| format!("{p:.0}%")), VALUE));
    if let Some(cpu) = &stats.cpu {
        for thread in &cpu.threads {
            let name: String = thread_row(thread).chars().take(26).collect();
            let colour = if thread.percent >= 90.0 { PINK } else { VALUE };
            rows.push(Row::Text(vec![span(1, name, DIM), span(RIGHT, format!("{:.0}%", thread.percent), colour)]));
        }
    }
    let mut gpu = Vec::new();
    gpu.extend(stats.card_busy_percent.map(|busy| format!("{busy}%")));
    gpu.extend(stats.card_mhz.map(|mhz| format!("{:.2} GHz", f64::from(mhz) / 1000.0)));
    gpu.extend(stats.card_power_w.filter(|_| full).map(|w| format!("{w:.0} W")));
    if !gpu.is_empty() {
        rows.push(line("GPU", gpu.join("  "), VALUE));
    }
    if full && let Some(celsius) = stats.card_celsius {
        rows.push(line("GPU TEMP", format!("{celsius} C"), if celsius >= 85 { PINK } else { VALUE }));
    }
    memory(&mut rows, level, stats);
    if full {
        render(&mut rows, times, stats);
    }
    let (errors, warnings) = stats.logged;
    rows.push(line("ERRORS", format!("{errors}  WARN {warnings}"), if errors > 0 { PINK } else { VALUE }));
    if full && !stats.build.is_empty() {
        rows.push(Row::Text(vec![span(0, format!("jaxe {}", stats.build), DIM)]));
    }
    rows
}

fn system(rows: &mut Vec<Row>, stats: &Stats) {
    let mut row = |name: String, value: String| rows.push(Row::Text(vec![span(0, name, CYAN), span(RIGHT, value, ORANGE)]));
    let short = |name: &str| name.replace("AMD ", "").replace("NVIDIA ", "").chars().take(24).collect::<String>();
    row(short(cpu_name()), String::new());
    if stats.ram_total > 0 {
        let used = stats.ram_total.saturating_sub(stats.ram_available);
        let percent = used as f64 * 100.0 / stats.ram_total as f64;
        row(format!("{:.0} GB RAM", gb(stats.ram_total)), format!("{percent:.0} %  {:.1} GB", gb(used)));
    }
    row(short(&stats.adapter), String::new());
    let s = stats.session_s;
    row("SESSION".into(), format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60));
}

/// The CPU's brand name, without its core count.
fn cpu_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let name = info.lines().find_map(|l| l.strip_prefix("model name")).and_then(|l| l.split_once(':')).map_or("CPU", |(_, n)| n);
        name.split_whitespace().filter(|w| !w.ends_with("-Core") && *w != "Processor").collect::<Vec<_>>().join(" ")
    })
}

fn memory(rows: &mut Vec<Row>, level: Level, stats: &Stats) {
    if level != Level::Full {
        let ram = (stats.ram_used > 0).then(|| format!("RAM {:.1}", gb(stats.ram_used)));
        let free = (ram.is_some() && stats.ram_available > 0).then(|| format!("{:.1} FREE", gb(stats.ram_available)));
        let card = (stats.vram_total > 0).then(|| format!("VRAM {:.1}/{:.0}", gb(stats.vram_used), gb(stats.vram_total)));
        let joined = |parts: [&Option<String>; 3]| parts.into_iter().flatten().cloned().collect::<Vec<_>>().join("  ") + " GB";
        if ram.is_some() || card.is_some() {
            // The free memory goes where three-digit sizes leave no room for it.
            let all = joined([&ram, &free, &card]);
            let text = if all.len() <= COLUMNS { all } else { joined([&ram, &None, &card]) };
            rows.push(Row::Text(vec![span(0, text, VALUE)]));
        }
    } else {
        if stats.ram_used > 0 {
            rows.push(line("RAM", format!("{:.1} GB  {:.1} GB FREE", gb(stats.ram_used), gb(stats.ram_available)), VALUE));
        }
        if stats.vram_total > 0 {
            let value = format!("{:.1} / {:.1} GB", gb(stats.vram_used), gb(stats.vram_total));
            rows.push(line("VRAM", value, if stats.evicted >= 16 << 20 { ORANGE } else { VALUE }));
        }
        if stats.evicted >= 16 << 20 {
            rows.push(line("EVICTED", size(stats.evicted), ORANGE));
        }
    }
    if stats.vram_total == 0 {
        return;
    }
    let mut parts: Vec<(&str, u64, Rgb)> = match stats.allocated {
        Some((_, by_use)) => USES.iter().zip(by_use).map(|(&(name, colour), bytes)| (name, bytes, colour)).collect(),
        None => ORIGINS.iter().zip(stats.vram_parts).map(|(&(name, colour), bytes)| (name, bytes, colour)).collect(),
    };
    parts.retain(|part| part.1 > 0);
    parts.sort_by_key(|part| std::cmp::Reverse(part.1));
    let named: u64 = parts.iter().map(|part| part.1).sum();
    let scale = stats.vram_total.max(stats.vram_used).max(named);
    let share = |bytes: u64| (u128::from(bytes) * u128::from(u16::MAX) / u128::from(scale)) as u16;
    let mut stacked: Vec<_> = parts.iter().map(|&(_, bytes, colour)| (share(bytes), colour)).collect();
    stacked.push((share(stats.vram_used.saturating_sub(named)), UNNAMED));
    rows.push(Row::Meter { parts: stacked, mark: Some(share(stats.vram_total)), thick: 4 });
    if level == Level::Full {
        for (name, bytes, colour) in parts {
            rows.push(Row::Text(vec![span(0, name, colour), span(RIGHT, size(bytes), TEXT)]));
            rows.push(Row::Meter { parts: vec![(share(bytes), colour)], mark: None, thick: 2 });
        }
        rows.push(Row::Rule);
    }
}

fn render(rows: &mut Vec<Row>, times: &Times, stats: &Stats) {
    let on = |value: &str| if value.is_empty() || value == "Off" { DIM } else { GREEN };
    let (rt, parts) = stats.ray_tracing;
    if !rt.is_empty() {
        rows.push(line("RT", format!("{rt} {}", ascii(parts)).trim().to_uppercase(), on(rt)));
    }
    rows.push(line("PRESET", stats.upscaler_configured.to_uppercase(), VALUE));
    if let Some(Upscaler { name, note, render: (rw, rh), output: (ow, oh) }) = &stats.upscaler {
        rows.push(line("UPSCALER", name.to_uppercase(), GREEN));
        rows.push(line("MODE", ascii(note).to_uppercase(), VALUE));
        if *rw > 0 && *ow > 0 {
            rows.push(line("RESOLUTION", format!("{rw}x{rh} > {ow}x{oh}"), VALUE));
        }
    }
    let (value, colour) = match &stats.frame_generation {
        Some((name, method)) if times.shown_fps.is_some() => (format!("{name} {method}").to_uppercase(), GREEN),
        _ => ("OFF".into(), DIM),
    };
    rows.push(line("FRAME GEN", value, colour));
    let (value, colour) = match stats.anti_lag {
        Some(true) => ("ON", GREEN),
        Some(false) => ("OFF", DIM),
        None => ("NOT IN DRIVER", DIM),
    };
    rows.push(line("ANTI-LAG 2", value, colour));
    rows.push(line("OUTPUT", format!("{}x{} {}", stats.output.0, stats.output.1, if stats.hdr { "HDR" } else { "SDR" }), VALUE));
}

/// The font has ASCII alone; notes join their parts with a middle dot.
fn ascii(text: &str) -> String {
    text.replace(" \u{b7} ", " ")
}

fn rate_and_time(ms: f32) -> String {
    let time = if ms < 99.95 { format!("{ms:.1}") } else { format!("{ms:.0}") };
    format!("{:>3.0} fps {time:>6} ms", 1000.0 / ms.max(0.001))
}

fn gb(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1u32 << 30)
}

fn size(bytes: u64) -> String {
    if bytes >= 1 << 30 { format!("{:.1} GB", gb(bytes)) } else { format!("{} MB", bytes >> 20) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_compact_memory_row_drops_the_free_memory_when_it_does_not_fit() {
        let row = |used: u64, free: u64, vram: (u64, u64)| {
            let mut rows = Vec::new();
            let stats = Stats { ram_used: used, ram_available: free, vram_used: vram.0, vram_total: vram.1, ..Stats::default() };
            memory(&mut rows, Level::Frame, &stats);
            match rows.first() {
                Some(Row::Text(spans)) => spans[0].text.clone(),
                _ => String::new(),
            }
        };
        const GB: u64 = 1 << 30;
        assert_eq!(row(12 * GB, 5 * GB, (9 * GB, 12 * GB)), "RAM 12.0  5.0 FREE  VRAM 9.0/12 GB");
        assert_eq!(row(12 * GB, 0, (0, 0)), "RAM 12.0 GB");
        assert_eq!(row(0, 5 * GB, (9 * GB, 12 * GB)), "VRAM 9.0/12 GB");
        assert_eq!(row(127 * GB, 1024 * GB, (127 * GB, 128 * GB)), "RAM 127.0  VRAM 127.0/128 GB");
        assert_eq!(row(0, 5 * GB, (0, 0)), "");
    }
}
