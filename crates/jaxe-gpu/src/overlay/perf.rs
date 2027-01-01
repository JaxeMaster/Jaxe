//! The performance panel, in the output's top left corner
//! ([`super::show_in_corner`]): the title's frame rate and frame time over
//! the last second (with the rate frame generation presents at, while it
//! runs, in brackets after the title's) and a graph of the last frames'
//! times, the same pair
//! for the slowest hundredth and thousandth of the last minute's frames and
//! for its longest frame, how busy the card is and what a frame copies, the
//! process's and the card's memory (the card's as use / the limit of the
//! kept textures / budget), what of the card's memory each of the layer's
//! pools holds (`crate::hostmem`), and the host pipelines made and being
//! made. Toggled with F1 (`jaxe_hle`'s
//! gameinput), shown from the start with `JAXE_PERF_OVERLAY=1`. The
//! settings menu, in the middle, shows beside it.
//!
//! Hidden, a present reads one atomic here. Shown, each of the title's
//! frames at the host's present notes its time ([`frame`]), and twice a
//! second the panel is made anew from counts kept elsewhere: atomics, the
//! frame line's per-second figures ([`second`]) and the system's memory
//! queries; no lock of the submission path is taken.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// A mode change advances this counter so the sampler can discard stale panels.
static TOGGLES: AtomicU32 = AtomicU32::new(UNREAD);
const UNREAD: u32 = u32::MAX;

/// [`TOGGLES`], read from the environment the first time.
fn toggles() -> u32 {
    let t = TOGGLES.load(Ordering::Acquire);
    if t != UNREAD {
        return t;
    }
    let on = std::env::var("JAXE_PERF_OVERLAY").is_ok_and(|v| !matches!(v.trim(), "" | "0"));
    let _ = TOGGLES.compare_exchange(UNREAD, u32::from(on), Ordering::AcqRel, Ordering::Acquire);
    TOGGLES.load(Ordering::Acquire)
}

/// Keep the public HUD identifiers independent of the order of the F1 cycle.
const STATES: u32 = 5;
pub const COMPACT: u32 = 1;
pub const FULL: u32 = 2;
pub const FPS_ONLY: u32 = 3;
pub const STRIP: u32 = 4;

/// F1 cycles from the largest panel down to the transparent FPS counter, then hides it.
pub fn toggle() {
    change_mode(|mode| match mode {
        0 => FULL,
        FULL => COMPACT,
        COMPACT => STRIP,
        STRIP => FPS_ONLY,
        _ => 0,
    });
}

/// The panel goes off: nothing of it is drawn, and what only it kept is let go (the last frames' and minute's
/// times). [`sampler::frame`] does nothing but read [`TOGGLES`]
/// until it shows again, when a new sampler starts fresh. By DexterZoo.
fn off(sampler: &mut Option<sampler::Sampler>) {
    *sampler = None;
    super::hide_corner();
}

pub(super) fn with_cpu() -> bool {
    matches!(state(), COMPACT | FULL) && on(CPU)
}

/// The strip can request a process sample without enabling the thread list or sensors.
pub(super) fn needs_samples() -> bool {
    match state() {
        COMPACT | FULL => true,
        STRIP => on(CPU),
        _ => false,
    }
}

/// F10 HUD mode: 0 hidden, 1 compact, 2 full, 3 frame rate only, 4 strip.
pub fn state() -> u32 {
    toggles() % STATES
}

/// Select a HUD mode directly, independently of the F1 cycle.
pub fn set_state(n: u32) {
    change_mode(|_| n % STATES);
}

fn change_mode(select: impl FnOnce(u32) -> u32) {
    toggles();
    // Select and publish under the sampler lock so a stale frame cannot reappear.
    let mut sampler = sampler::lock();
    let current = TOGGLES.load(Ordering::Acquire) % STATES;
    let next = select(current);
    if current == next {
        return;
    }
    TOGGLES.fetch_add((next + STATES - current) % STATES, Ordering::AcqRel);
    if next == 0 {
        off(&mut sampler);
    }
}

/// The parts of the panel the F10 menu's HUD tab turns on and off, each a bit of [`items`].
pub const FPS: u32 = 1 << 0;
pub const FRAME_GRAPH: u32 = 1 << 1;
pub const LOWS: u32 = 1 << 2;
pub const STUTTER: u32 = 1 << 3;
pub const CPU: u32 = 1 << 4;
pub const GPU: u32 = 1 << 5;
pub const GPU_TEMP: u32 = 1 << 6;
pub const RAM: u32 = 1 << 7;
pub const VRAM: u32 = 1 << 8;
pub const POOLS: u32 = 1 << 9;
pub const ERRORS: u32 = 1 << 10;
pub const SYSTEM: u32 = 1 << 11;
pub const RENDER: u32 = 1 << 12;
pub const FRAME_GEN: u32 = 1 << 13;
pub const PIPELINES: u32 = 1 << 14;
pub const VERSION: u32 = 1 << 15;
pub const VRAM_BAR: u32 = 1 << 16;
pub const PAD: u32 = 1 << 17;
pub const CPU_TEMP: u32 = 1 << 18;
pub const CLOCKS: u32 = 1 << 19;
pub const PRESSURE_HISTORY: u32 = 1 << 20;
pub const DRIVES: u32 = 1 << 21;
pub const ALL_ITEMS: u32 = (1 << 22) - 1;

/// Each part: its key (in hud.ini and the translations' `menu.hud.item.<key>`), its bit, and whether only the
/// full panel has it. In the HUD tab's order.
pub const ITEMS: &[(&str, u32, bool)] = &[
    ("fps", FPS, false),
    ("graph", FRAME_GRAPH, false),
    ("lows", LOWS, false),
    ("stutter", STUTTER, false),
    ("cpu", CPU, false),
    ("cpu_temp", CPU_TEMP, false),
    ("clocks", CLOCKS, false),
    ("gpu", GPU, false),
    ("gpu_temp", GPU_TEMP, false),
    ("ram", RAM, false),
    ("vram", VRAM, false),
    ("vram_bar", VRAM_BAR, false),
    ("pressure_history", PRESSURE_HISTORY, true),
    ("drives", DRIVES, true),
    ("pools", POOLS, true),
    ("errors", ERRORS, false),
    ("pad", PAD, false),
    ("system", SYSTEM, true),
    ("render", RENDER, true),
    ("frame_gen", FRAME_GEN, true),
    ("pipelines", PIPELINES, true),
    ("version", VERSION, true),
];

/// The parts shown, bits of [`ITEMS`]: all until the HUD tab or hud.ini says otherwise.
static ITEMS_ON: AtomicU32 = AtomicU32::new(ALL_ITEMS);

static LAYOUT: [AtomicU32; ITEMS.len()] = [const { AtomicU32::new(0) }; ITEMS.len()];

pub fn placement(index: usize) -> Option<[u32; 3]> {
    let v = LAYOUT.get(index)?.load(Ordering::Relaxed);
    (v != 0).then_some([v & 255, (v >> 8) & 255, v >> 16])
}

pub fn set_placement(index: usize, pos: Option<[u32; 3]>) {
    if let Some(slot) = LAYOUT.get(index) {
        let v = pos.map_or(0, |[x, y, scale]| {
            x.min(100) | (y.min(100) << 8) | (scale.clamp(50, 200) << 16)
        });
        slot.store(v, Ordering::Relaxed);
    }
}

pub fn items() -> u32 {
    ITEMS_ON.load(Ordering::Relaxed)
}

/// The parts shown from the panel's next refresh.
pub fn set_items(mask: u32) {
    ITEMS_ON.store(mask & ALL_ITEMS, Ordering::Relaxed);
}

/// The pad and its battery for the PAD line (`jaxe_hle`'s F10 > Pad watch, every few seconds): `MAX` for no pad; else
/// the percent in the low byte (255: the pad does not say), the power above it (1 battery, 2 charging, 3 full,
/// 4 wired), the kind above that (1 Xbox, 2 PlayStation, 3 other) and 1 << 16 for a level XInput only guesses.
static PAD_STATE: AtomicU32 = AtomicU32::new(u32::MAX);

pub fn set_pad(value: u32) {
    PAD_STATE.store(value, Ordering::Relaxed);
}

/// The PAD line's text and tone; `None` with no pad.
fn pad_line(v: u32) -> Option<(String, super::Tone)> {
    use super::Tone;
    if v == u32::MAX {
        return None;
    }
    let kind = match (v >> 12) & 0xF {
        1 => "XBOX",
        2 => "PS",
        _ => "PAD",
    };
    let percent = v & 0xFF;
    let power = (v >> 8) & 0xF;
    let mut text = kind.to_owned();
    if percent <= 100 {
        text.push_str(&format!(
            " {}{percent}%",
            if v & 1 << 16 != 0 { "~" } else { "" }
        ));
    }
    match power {
        2 => text.push_str(" CHG"),
        3 => text.push_str(" FULL"),
        4 => text.push_str(" WIRED"),
        _ => {}
    }
    let tone = match (percent, power) {
        (0..=15, 1) => Tone::Rgb([235, 96, 96]),
        (16..=30, 1) => Tone::Later,
        (_, 2 | 3 | 4) => Tone::Rgb([132, 204, 148]),
        _ => Tone::Value,
    };
    Some((text, tone))
}

/// Whether the part `bit` is shown.
fn on(bit: u32) -> bool {
    items() & bit != 0
}

/// The title's frames that reached the host's present so far (the F10 menu's frame rate).
static TITLE_FRAMES: AtomicU64 = AtomicU64::new(0);

/// What the F10 menu shows of the run: the title's frames so far ([`TITLE_FRAMES`]), the card's memory in use and
/// its budget in bytes (none before the host is up), and the pipelines queued and not made yet.
pub fn menu_figures() -> (u64, Option<(u64, u64)>, u64) {
    let vram = crate::host::host()
        .and_then(|h| h.video_memory_groups())
        .map(|g| (g[0][1], g[0][0]));
    (
        TITLE_FRAMES.load(Ordering::Relaxed),
        vram,
        crate::pipeline::making(),
    )
}

/// Swap chain presents so far, on either path (the title's frames, and
/// frame generation's own with them).
static PRESENTS: AtomicU64 = AtomicU64::new(0);

/// A swap chain present was made.
pub(crate) fn presented() {
    PRESENTS.fetch_add(1, Ordering::Relaxed);
}

/// Pictures a present showed besides the title's own: XeSS frame generation's swap chain adds its generated frames
/// itself, behind the one present call ([`crate::xefg`]), so they are counted here.
pub(crate) fn presented_besides(pictures: u32) {
    PRESENTS.fetch_add(u64::from(pictures), Ordering::Relaxed);
}

/// The frame line's figures of its last second, as f32 bits (NaN before
/// the first): the card's busy share and the mean time per title frame.
static BUSY: AtomicU32 = AtomicU32::new(u32::MAX);
static FRAME_MS: AtomicU32 = AtomicU32::new(u32::MAX);

/// The frame line's figures of the second just counted (`host`'s meter).
pub(crate) fn second(busy_percent: f64, frame_ms: f64) {
    BUSY.store((busy_percent as f32).to_bits(), Ordering::Relaxed);
    FRAME_MS.store((frame_ms as f32).to_bits(), Ordering::Relaxed);
}

pub(super) use sampler::cpu_name;
pub(crate) use sampler::frame;

mod sampler {
    use std::collections::VecDeque;
    use std::sync::{Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use super::super::{Band, Panel, Row, Span, Tone};
    use super::super::{sensors::Readings, threads};
    use super::{BUSY, CLOCKS, CPU_TEMP, FRAME_MS, Ordering, PRESENTS, STATES, TOGGLES, toggles};
    use super::{
        CPU, ERRORS, FPS, FRAME_GEN, FRAME_GRAPH, GPU, GPU_TEMP, LOWS, PIPELINES, POOLS, RAM,
        RENDER, STUTTER, SYSTEM,
    };
    use super::{PAD, PAD_STATE, VERSION, VRAM, VRAM_BAR, pad_line};
    use crate::hostmem::{Place, Pool};

    /// The panel's width in characters. The graph has a bar for each three
    /// pixels of it before scaling ([`GRAPH`] frames).
    const COLUMNS: u16 = 38;
    const GRAPH: usize = COLUMNS as usize * 4;
    /// How often the panel is made anew.
    const REFRESH: Duration = Duration::from_millis(500);
    /// The frames the rate and the time are of: the last second's.
    const RATE_OVER_MS: f32 = 1000.0;
    /// The frames the lows and the longest frame are of: the last minute's.
    const LOWS_OVER_MS: f32 = 60_000.0;
    /// The lows have a figure from this many frames on.
    const LOWS_LEAST: usize = 100;
    /// The samples of the presents' count the presented rate is over (the
    /// last second's, at [`REFRESH`]).
    const PRESENT_SAMPLES: usize = 3;

    /// What the panel is made from, kept while it shows.
    pub(super) struct Sampler {
        /// The [`TOGGLES`] it was started at: shown again, it starts anew.
        toggles: u32,
        last: Instant,
        /// The last frames' times, milliseconds, oldest first.
        times: VecDeque<f32>,
        /// The times of the last [`LOWS_OVER_MS`] of frames, oldest first,
        /// and their sum.
        minute: VecDeque<f32>,
        minute_ms: f32,
        refreshed: Option<Instant>,
        /// The presents' count at the last refreshes, oldest first.
        presents: VecDeque<(Instant, u64)>,
        pressure: Pressure,
    }

    static SAMPLER: Mutex<Option<Sampler>> = Mutex::new(None);

    pub(super) fn lock() -> MutexGuard<'static, Option<Sampler>> {
        SAMPLER.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One of the title's frames reached the host's present (on either
    /// path).
    pub(crate) fn frame() {
        super::TITLE_FRAMES.fetch_add(1, Ordering::Relaxed);
        if toggles() % STATES == 0 {
            return;
        }
        let mut held = lock();
        let t = TOGGLES.load(Ordering::Acquire);
        if t % STATES == 0 {
            return;
        }
        let now = Instant::now();
        if held.as_ref().is_none_or(|s| s.toggles != t) {
            *held = Some(Sampler {
                toggles: t,
                last: now,
                times: VecDeque::with_capacity(GRAPH + 1),
                minute: VecDeque::new(),
                minute_ms: 0.0,
                refreshed: None,
                presents: VecDeque::with_capacity(PRESENT_SAMPLES + 1),
                pressure: Pressure::default(),
            });
        }
        let s = held.as_mut().expect("made above");
        if s.refreshed.is_some() {
            let ms = now.duration_since(s.last).as_secs_f32() * 1000.0;
            s.times.push_back(ms);
            if s.times.len() > GRAPH {
                s.times.pop_front();
            }
            s.minute.push_back(ms);
            s.minute_ms += ms;
            while s.minute.len() > 1 && s.minute_ms - s.minute[0] >= LOWS_OVER_MS {
                s.minute_ms -= s.minute.pop_front().unwrap_or(0.0);
            }
        }
        s.last = now;
        if s.refreshed
            .is_some_and(|at| now.duration_since(at) < REFRESH)
        {
            return;
        }
        s.refreshed = Some(now);
        s.presents
            .push_back((now, PRESENTS.load(Ordering::Relaxed)));
        if s.presents.len() > PRESENT_SAMPLES {
            s.presents.pop_front();
        }
        let mask = super::items();
        let mut detached = 0;
        let mut shown = 0;
        if matches!(s.toggles % STATES, super::FULL | super::COMPACT) {
            for (i, &(_, bit, full)) in super::ITEMS.iter().enumerate() {
                if mask & bit == 0
                    || (full && s.toggles % STATES != super::FULL)
                    || super::placement(i).is_none()
                {
                    continue;
                }
                detached |= bit;
                let panel = s.panel(bit);
                if !panel.rows.is_empty() {
                    super::super::put_at(i + 3, panel);
                    shown |= bit;
                }
            }
        }
        super::super::clear_parts(shown);
        let rest = mask & !detached;
        if rest != 0 || detached == 0 {
            let panel = s.panel(rest);
            if !panel.rows.is_empty() {
                super::super::show_in_corner(panel);
                return;
            }
        }
        super::super::take_away(super::super::Place::Corner);
    }

    /// One row from existing frame, CPU and GPU counters. OUT counts all presents,
    /// including generated frames. Milliseconds always refer to game frames.
    fn frame_strip(
        n: u32,
        sum: f32,
        shown: Option<f64>,
        cpu: f32,
        busy: f32,
        mask: u32,
    ) -> Panel {
        let mut spans = Vec::new();
        let mut column = 0;
        let mut push = |text: String, tone, gap| {
            let width = jaxe_core::i18n::display_width(&text) as u16;
            spans.push(span(column, text, tone));
            column += width + gap;
        };
        if mask & FPS != 0 {
            let valid = n > 0 && sum > 0.0 && sum.is_finite();
            let shown = shown.filter(|v| valid && v.is_finite());
            if shown.is_some() {
                push("GAME".into(), VALUE, 1);
            }
            if valid {
                let ms = sum / n as f32;
                push(format!("{:>3.0} FPS", 1000.0 / ms), Tone::Rgb(WHITE), 1);
                push(format!("{ms:>5.1} ms"), VALUE, 2);
            } else {
                push(" -- FPS    -- ms".into(), Tone::Dim, 2);
            }
            if let Some(rate) = shown {
                push(format!("OUT {rate:>3.0} FPS"), Tone::Rgb(GENERATED), 2);
            }
        }
        for (bit, label, load) in [(CPU, "CPU", cpu), (GPU, "GPU", busy)] {
            if mask & bit == 0 {
                continue;
            }
            push(label.into(), VALUE, 1);
            if load.is_finite() {
                push(format!("{load:>3.0}%"), Tone::Rgb(WHITE), 2);
            } else {
                push(" --%".into(), Tone::Dim, 2);
            }
        }
        if spans.is_empty() {
            spans.push(span(0, "F10 > HUD", Tone::Dim));
        }
        let last = spans.last().unwrap();
        Panel {
            columns: last.column + jaxe_core::i18n::display_width(&last.text) as u16,
            rows: vec![Row {
                band: Band::Strip,
                spans,
            }],
        }
    }

    fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
        Span {
            column,
            text: text.into(),
            tone,
        }
    }

    /// A span that ends at the panel's right edge.
    fn right(text: impl Into<String>, tone: Tone) -> Span {
        let text = text.into();
        span(
            COLUMNS.saturating_sub(jaxe_core::i18n::display_width(&text) as u16),
            text,
            tone,
        )
    }

    // Show the runtime in this process, including manual installs and Wine.
    // A Vulkan loader by itself does not mean the game uses RADV.
    fn graphics_driver() -> &'static str {
        if !jaxe_shader::emit::on_vkd3d() {
            return "DX12 (native)";
        }
        // SAFETY: name is NUL terminated. This only inspects an already loaded module.
        let radv = unsafe {
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(c"vulkan_radeon.dll".as_ptr().cast())
        };
        if !radv.is_null() { "RADV (experimental)" } else { "vkd3d-proton" }
    }

    fn module_loaded(key: &str) -> bool {
        std::env::var_os(key).is_some_and(|path| {
            use std::os::windows::ffi::OsStrExt;
            if !std::path::Path::new(&path).is_absolute() {
                return false;
            }
            let wide: Vec<u16> = path.encode_wide().chain([0]).collect();
            // SAFETY: NUL-terminated full path. Only check for an existing module, never load or call it.
            !unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(wide.as_ptr()) }
                .is_null()
        })
    }

    fn major(v: &str) -> &str {
        v.trim().split('.').next().unwrap_or("?")
    }

    // The FFX input can be 3.1 even while DittoSR does the upscale. A loaded
    // proxy alone cannot confirm which shader model it ultimately selected.
    fn upscaler_row(
        kind: u32, fsr: Option<&str>, variant: &str, loaded: bool, anr: crate::anr::Status,
    ) -> Row {
        use crate::anr::Status;
        let active = Tone::Rgb(GENERATED);
        if kind == crate::dlss::FSR {
            match anr {
                Status::Starting(name) => return line("UPSCALER", format!("{name} STARTING"), Tone::Dim),
                Status::Active(name) => return line("UPSCALER", name, active),
                Status::Inactive => {}
            }
        }
        let (name, tone) = match (kind, fsr) {
            (crate::dlss::DLSS, _) => ("DLSS".to_owned(), active),
            (crate::dlss::XESS, _) => (
                format!("XESS {}", crate::xess::version().unwrap_or_default()),
                active,
            ),
            (crate::dlss::FSR, _) if variant == "noexcuse" => {
                if loaded {
                    ("NOEXCUSE-SR LOADED".to_owned(), active)
                } else {
                    ("NOEXCUSE-SR NOT LOADED".to_owned(), Tone::Dim)
                }
            }
            (crate::dlss::FSR, _) if variant == "dittosr" => {
                if loaded {
                    ("DITTOSR 0.7.1 LOADED".to_owned(), active)
                } else {
                    ("DITTOSR NOT LOADED".to_owned(), Tone::Dim)
                }
            }
            (crate::dlss::FSR, Some(v)) => {
                let name = match (variant, loaded, major(v)) {
                    ("fp8-exact", true, "4") => "FSR 4 FP8 EXACT LOADED".to_owned(),
                    ("exact", true, "4") => format!("FSR 4 EXACT ({v})"),
                    ("lite", true, _) => "FSR 4.1.2 LITE REQUESTED".to_owned(),
                    ("nr-exact", true, "4") => "FSR 4 EXACT AMD-NR SET".to_owned(),
                    ("nr-lossy", true, "4") => "FSR 4 LOSSY AMD-NR SET".to_owned(),
                    ("nr-exact-experimental", true, "4") => "FSR 4 EXACT EXP AMD-NR SET".to_owned(),
                    ("nr-lossy-experimental", true, "4") => "FSR 4 LOSSY EXP AMD-NR SET".to_owned(),
                    (_, _, n) => format!("FSR {n} ({v})"),
                };
                (name, active)
            }
            (_, Some(v)) => (format!("FSR {} ({v}) GAME", major(v)), VALUE),
            _ => ("GAME OWN".to_owned(), Tone::Dim),
        };
        line("UPSCALER", name, tone)
    }

    // Only the live generator supplies the multiplier. A launcher choice can
    // add the route to that generator, never turn an idle one into an active one.
    fn frame_gen_row(
        xe_active: bool,
        xe_status: Option<(String, u32)>,
        running: Option<crate::dlssfg::Generator>,
        each: u32,
        route: &str,
        loaded: bool,
    ) -> Row {
        use crate::dlssfg::Generator;
        let active = Tone::Rgb(GENERATED);
        let (name, tone) = match running {
            _ if xe_active => {
                let via = match route {
                    "xefg-opti" if loaded => " OPTISCALER",
                    "xefg-nr" if loaded => " AMD-NR",
                    _ => "",
                };
                match xe_status {
                    Some((v, shown)) => (format!("XESS FG {v} {shown}X{via}"), active),
                    None => (format!("XESS FG WAITING{via}"), Tone::Dim),
                }
            }
            Some(Generator::Anr) if each > 0 => (format!("ANR {}X", each + 1), active),
            Some(Generator::Dlss) if each > 0 => {
                let label = match route {
                    "anr" if loaded => "ANR OPTISCALER".to_owned(),
                    "anr" => "DLSS (ANR NOT LOADED)".to_owned(),
                    _ => std::env::var("JAXE_FG_LABEL")
                        .unwrap_or_else(|_| "DLSS".to_owned())
                        .to_uppercase(),
                };
                (format!("{label} {}X", each + 1), active)
            }
            // Jaxe supplies the 2x input. The external swap chain controls the output count.
            Some(Generator::Fsr) if each > 0 && route == "noexcuse-fg" => {
                if loaded {
                    ("NOEXCUSE-FG LOADED".to_owned(), active)
                } else {
                    ("NOEXCUSE-FG NOT LOADED".to_owned(), Tone::Dim)
                }
            }
            Some(Generator::Fsr) if each > 0 => {
                let v = crate::dlssfg::fsr_version();
                let via = if route == "fsr-nr" && loaded { " AMD-NR" } else { "" };
                (format!("FSR {} ({v}) {}X{via}", major(&v), each + 1), active)
            }
            _ if route == "manual" => ("MANUAL OPTISCALER UNKNOWN".to_owned(), Tone::Dim),
            _ => ("OFF".to_owned(), Tone::Dim),
        };
        line("FRAME GEN", name, tone)
    }

    fn neural_row(shown: &str, loaded: bool, native: Option<(String, bool)>) -> Row {
        // The proxy DLL can load without a usable runtime or model.
        match native {
            Some((value, active)) => {
                let tone = if active { Tone::Rgb(GENERATED) } else { Tone::Dim };
                line("NEURAL RENDERING", value, tone)
            }
            None if shown.is_empty() => line("NEURAL RENDERING", "OFF", Tone::Dim),
            None if !loaded => line("NEURAL RENDERING", "NOT LOADED", Tone::Dim),
            None => {
                let label = "AMD-NR REQUESTED";
                if label.len() + 1 + shown.len() > COLUMNS as usize {
                    line("NEURAL RENDERING", "REQUESTED", Tone::Dim)
                } else {
                    line(label, shown, Tone::Dim)
                }
            }
        }
    }

    /// A row of a label at the left and its value at the right.
    fn line(label: &str, value: impl Into<String>, tone: Tone) -> Row {
        Row {
            band: Band::Plain,
            spans: vec![span(0, label, Tone::Dim), right(value, tone)],
        }
    }

    /// The panel as narrow as its rows let it be, at least [`NARROWEST`] columns: what the HUD tab turned off takes
    /// its room with it, the rows' height and the width the longest left needs. The width only grows while the same
    /// parts show in the same state (a figure a character shorter at the next refresh does not make it jump), and
    /// starts again from what is needed when they change. Spans that end at the right edge move with it.
    fn fit(mut panel: Panel, mask: u32) -> Panel {
        const NARROWEST: u16 = 16;
        static WIDEST: Mutex<(u32, u16)> = Mutex::new((u32::MAX, 0));
        if panel.rows.is_empty() && mask != super::items() {
            return panel;
        }
        if panel.rows.is_empty() {
            panel.rows.push(line("F10 > HUD", "", Tone::Dim));
        }
        let width = |s: &Span| jaxe_core::i18n::display_width(&s.text) as u16;
        // A head row's first span is drawn twice as wide; it never stands at the right edge.
        let at_right =
            |head: bool, n: usize, s: &Span| !(head && n == 0) && s.column + width(s) == COLUMNS;
        let mut need = NARROWEST;
        for row in &panel.rows {
            let head = row.band == Band::Head;
            let (mut left, mut right) = (0u16, 0u16);
            for (n, s) in row.spans.iter().enumerate() {
                let w = if head && n == 0 {
                    width(s) * 2
                } else {
                    width(s)
                };
                if at_right(head, n, s) {
                    right = right.max(w);
                } else {
                    left = left.max(s.column + w);
                }
            }
            let gap = if left > 0 && right > 0 { 2 } else { 0 };
            need = need.max(left + gap + right);
        }
        let need = need.min(COLUMNS);
        let key = mask | (TOGGLES.load(Ordering::Acquire) % STATES) << 24;
        let columns = {
            let mut widest = WIDEST.lock().unwrap_or_else(|e| e.into_inner());
            if widest.0 == key {
                widest.1 = widest.1.max(need);
            } else {
                *widest = (key, need);
            }
            widest.1
        };
        let shift = COLUMNS - columns;
        if shift > 0 {
            for row in &mut panel.rows {
                let head = row.band == Band::Head;
                for (n, s) in row.spans.iter_mut().enumerate() {
                    if at_right(head, n, s) {
                        s.column -= shift;
                    }
                }
            }
        }
        panel.columns = columns;
        panel
    }

    fn gb(bytes: u64) -> f64 {
        bytes as f64 / f64::from(1u32 << 30)
    }

    /// Full F1 uses total usable RAM as the fixed scale. The remainder includes
    /// the OS and shared pages as well as other processes.
    fn ram_rows(rows: &mut Vec<Row>, s: &Readings, compact: bool) {
        use jaxe_core::i18n::text;
        const GAME: [u8; 3] = [121, 218, 234];
        const OTHER_RAM: [u8; 3] = [189, 163, 247];
        // Keep the figures within five cells even on machines with over a TB.
        let amount = |gb: f64| {
            if gb >= 999.95 {
                format!("{gb:.0}")
            } else {
                format!("{gb:.1}")
            }
        };
        if let Some(available) = s.available.filter(|&n| s.total > 0 && n <= s.total) {
            let used = s.total - available;
            let game = s.resident.filter(|&n| n <= used);
            let summary = match (compact, game) {
                (true, Some(n)) => format!("RAM  Jaxe {} GB", amount(gb(n))),
                _ => format!("RAM {}/{} GB", amount(gb(used)), amount(gb(s.total))),
            };
            let left = format!("{} GB {}", amount(gb(available)), text("perf.ram_avail"));
            rows.push(line(&summary, left, VALUE));
            if !compact && let Some(game) = game {
                let share = |n: u64| {
                    (u128::from(n) * u128::from(u16::MAX) / u128::from(s.total)) as u16
                };
                let first = share(game);
                rows.push(Row {
                    band: Band::Meter {
                        parts: vec![(first, GAME), (share(used) - first, OTHER_RAM)],
                        mark: None,
                        thick: 4,
                    },
                    spans: Vec::new(),
                });
                rows.push(Row {
                    band: Band::Plain,
                    spans: vec![
                        span(0, format!("Jaxe {} GB", amount(gb(game))), Tone::Rgb(GAME)),
                        right(
                            format!("{} {} GB", text("perf.ram_other"), amount(gb(used - game))),
                            Tone::Rgb(OTHER_RAM),
                        ),
                    ],
                });
            }
        } else if let Some(game) = s.resident {
            rows.push(line("RAM  Jaxe", format!("{:.1} GB", gb(game)), VALUE));
        }
        if !compact && let Some((used, limit)) = s.commit_mib.filter(|&(_, limit)| limit > 0) {
            let value = |mib: usize| amount(mib as f64 / 1024.0);
            let left = limit.saturating_sub(used);
            rows.push(line(
                &format!("{} {}/{} GB", text("perf.commit"), value(used), value(limit)),
                format!("{} GB {}", value(left), text("perf.commit_left")),
                VALUE,
            ));
        }
    }

    /// A pool's colour, distinct from the others' on the panel's dark
    /// ground.
    fn colour(pool: Pool) -> [u8; 3] {
        match pool {
            Pool::Streamed => [86, 156, 255],
            Pool::Textures => [255, 146, 72],
            Pool::Copies => [96, 206, 124],
            Pool::FedHeap => [236, 206, 76],
            Pool::Geometry => [184, 124, 255],
            Pool::RayTracing => [255, 98, 124],
            Pool::Bind => [80, 214, 214],
            Pool::FrameGen => [244, 124, 206],
            Pool::Sharpen => [140, 232, 176],
            Pool::Upload => [168, 196, 92],
            Pool::ReadBack => [204, 164, 126],
            Pool::Diagnostics => [164, 164, 196],
            Pool::AliasPool => [226, 232, 120],
        }
    }

    /// The F1 panel's colours: names quiet, figures white, amber for what needs a look. The skin's accent marks
    /// the graph, the bars and the card's top.
    const NAME: [u8; 3] = [180, 171, 174];
    const WARN: [u8; 3] = [245, 166, 60];
    const WHITE: [u8; 3] = [245, 242, 242];
    const VALUE: Tone = Tone::Rgb(WHITE);

    /// A bar for a share of the whole, the figure after it at the right.
    fn bar(label: &str, share: f32, figure: String, tone: Tone) -> Row {
        const BAR: u16 = 15;
        let level = (share.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
        Row {
            band: Band::Plain,
            spans: vec![
                span(0, cut(label, 11), Tone::Dim),
                span(12, " ".repeat(usize::from(BAR)), Tone::Slider(level)),
                right(figure, tone),
            ],
        }
    }

    fn drive_rows(rows: &mut Vec<Row>, readings: &Readings, shared: bool) {
        let keys = if shared {
            &["perf.disk_shared"][..]
        } else {
            &["perf.disk_game", "perf.disk_cache"][..]
        };
        for (&key, disk) in keys.iter().zip(readings.drives) {
            let label = jaxe_core::i18n::text(key);
            rows.push(match disk.busy_pct {
                Some(busy) => bar(label, busy as f32 / 100.0, format!("{busy:.0}%"), VALUE),
                None => line(label, "-", Tone::Dim),
            });
        }
    }

    /// The frames' times as a filled graph with lines at 30 and 60 frames a second.
    fn graph(times: &VecDeque<f32>) -> Row {
        let longest = times.iter().copied().fold(0.0f32, f32::max);
        // One long hitch must not flatten the rest.
        let top = longest.clamp(40.0, 80.0);
        let tall = |ms: f32| (ms / top * 255.0).clamp(0.0, 255.0) as u8;
        Row {
            band: Band::Curve {
                points: times.iter().map(|&ms| tall(ms)).collect(),
                marks: vec![(tall(1000.0 / 30.0), "33"), (tall(1000.0 / 60.0), "17")],
            },
            spans: Vec::new(),
        }
    }

    /// Only show a hint when the load points one way. Allow 3% for pacing
    /// jitter. The meter counts base frames even with frame generation on.
    fn limit(busy: f32, busiest: f32, frame_ms: f32, interval: Duration) -> Option<&'static str> {
        let cap_ms = interval.as_secs_f32() * 1000.0;
        if !(0.0..=100.0).contains(&busy)
            || !(0.0..=100.0).contains(&busiest)
            || !frame_ms.is_finite()
            || frame_ms <= cap_ms * 1.03
        {
            return None;
        }
        if busy >= 95.0 && busiest < 90.0 {
            Some(jaxe_core::i18n::text("perf.likely_gpu"))
        } else if busy < 90.0 && busiest >= 90.0 {
            Some(jaxe_core::i18n::text("perf.likely_cpu"))
        } else {
            None
        }
    }

    /// The "FPS" mark in the launcher's skin's accent (`super::super::accent`), as the F10 menu's headings.
    fn fps_mark() -> Tone {
        Tone::Rgb(super::super::accent())
    }

    /// The CPU's brand name (CPUID), trimmed of core counts.
    pub(crate) fn cpu_name() -> &'static str {
        static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        NAME.get_or_init(|| {
            let mut raw = [0u8; 48];
            for (i, leaf) in (0x8000_0002u32..=0x8000_0004).enumerate() {
                // CPUID leaves of the brand string exist on every x86-64 CPU this runs on.
                let r = std::arch::x86_64::__cpuid(leaf);
                raw[i * 16..i * 16 + 4].copy_from_slice(&r.eax.to_le_bytes());
                raw[i * 16 + 4..i * 16 + 8].copy_from_slice(&r.ebx.to_le_bytes());
                raw[i * 16 + 8..i * 16 + 12].copy_from_slice(&r.ecx.to_le_bytes());
                raw[i * 16 + 12..i * 16 + 16].copy_from_slice(&r.edx.to_le_bytes());
            }
            let s = String::from_utf8_lossy(&raw)
                .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                .to_owned();
            let s = s.replace("(R)", "").replace("(TM)", "").replace("CPU", "");
            let s = s
                .split_whitespace()
                .filter(|w| !w.ends_with("-Core") && *w != "Processor")
                .collect::<Vec<_>>();
            s.join(" ")
        })
    }

    /// How long the game has run: since this process was made (its creation time), as h:mm:ss.
    fn session() -> String {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        static STARTED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
        let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        let mut now = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        // SAFETY: fills a FILETIME.
        unsafe { GetSystemTimeAsFileTime(&mut now) };
        let now = ticks(now);
        let started = *STARTED.get_or_init(|| {
            let zero = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
            // SAFETY: our own process's times, into four FILETIMEs.
            let ok = unsafe {
                GetProcessTimes(
                    GetCurrentProcess(),
                    &mut made,
                    &mut ended,
                    &mut kernel,
                    &mut user,
                )
            } != 0;
            if ok && ticks(made) <= now {
                ticks(made)
            } else {
                now
            }
        });
        let secs = now.saturating_sub(started) / 10_000_000;
        format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    }

    /// The PC's memory sticks from the firmware's SMBIOS tables ("4x DDR4 3600 MT/s"), read once, and the
    /// memory's latency once measured on a thread of its own (a pointer chase through 64 MB), None until then.
    fn memory_kind() -> (&'static str, Option<f64>) {
        static KIND: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        static LATENCY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let kind = KIND.get_or_init(|| {
            std::thread::Builder::new()
                .name("jaxe ram latency".to_owned())
                .spawn(|| LATENCY.store(chase_ns().to_bits(), std::sync::atomic::Ordering::Relaxed))
                .ok();
            smbios_sticks().unwrap_or_else(|| "RAM".to_owned())
        });
        let ns = f64::from_bits(LATENCY.load(std::sync::atomic::Ordering::Relaxed));
        (kind, (ns > 0.0).then_some(ns))
    }

    /// SMBIOS type 17 (memory device) records: count of populated sticks, their type and configured speed.
    fn smbios_sticks() -> Option<String> {
        use windows_sys::Win32::System::SystemInformation::GetSystemFirmwareTable;
        const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
        // SAFETY: a size query, then the table into a buffer of that size.
        let len = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
        if len < 8 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        if unsafe { GetSystemFirmwareTable(RSMB, 0, buf.as_mut_ptr().cast(), len) } != len {
            return None;
        }
        parse_sticks(&buf[8..])
    }

    /// [`smbios_sticks`] on the structure table (after the 8-byte RawSMBIOSData header).
    fn parse_sticks(table: &[u8]) -> Option<String> {
        let word =
            |b: &[u8], at: usize| b.get(at..at + 2).map(|w| u16::from_le_bytes([w[0], w[1]]));
        let (mut count, mut kind, mut speed) = (0u32, 0u8, 0u32);
        let mut at = 0;
        while at + 4 <= table.len() {
            let (ty, size) = (table[at], usize::from(table[at + 1]));
            if ty == 127 || size < 4 || at + size > table.len() {
                break;
            }
            let s = &table[at..at + size];
            // Size 0 is an empty slot; 0xFFFF unknown.
            if ty == 17 && word(s, 0x0C).is_some_and(|z| z != 0 && z != 0xFFFF) {
                count += 1;
                kind = s.get(0x12).copied().unwrap_or(kind);
                let configured = word(s, 0x20)
                    .filter(|&v| v != 0 && v != 0xFFFF)
                    .map(u32::from);
                let rated = word(s, 0x15)
                    .filter(|&v| v != 0 && v != 0xFFFF)
                    .map(u32::from);
                speed = speed.max(configured.or(rated).unwrap_or(0));
            }
            // The strings after the formatted part end with two zero bytes.
            let mut end = at + size;
            while end + 1 < table.len() && !(table[end] == 0 && table[end + 1] == 0) {
                end += 1;
            }
            at = end + 2;
        }
        let name = match kind {
            0x12 => "DDR",
            0x13 => "DDR2",
            0x18 => "DDR3",
            0x1A => "DDR4",
            0x1B => "LPDDR",
            0x1C => "LPDDR2",
            0x1D => "LPDDR3",
            0x1E => "LPDDR4",
            0x22 => "DDR5",
            0x23 => "LPDDR5",
            _ => "RAM",
        };
        (count > 0).then(|| {
            if speed > 0 {
                format!("{count}x {name} {speed} MT/s")
            } else {
                format!("{count}x {name}")
            }
        })
    }

    /// Nanoseconds a load takes from main memory: one random cycle through 64 MB (past every cache), the
    /// best of three passes of a million dependent loads.
    fn chase_ns() -> f64 {
        const N: usize = 16 << 20;
        let mut next: Vec<u32> = (0..N as u32).collect();
        // Sattolo's shuffle: one cycle through every slot.
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for i in (1..N).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            next.swap(i, (seed % i as u64) as usize);
        }
        let mut at = 0u32;
        let mut best = f64::MAX;
        for _ in 0..3 {
            let t = std::time::Instant::now();
            for _ in 0..1_000_000 {
                at = next[at as usize];
            }
            best = best.min(t.elapsed().as_secs_f64() * 1e9 / 1e6);
        }
        std::hint::black_box(at);
        best
    }

    fn cpu_text(process: Option<f32>, s: Readings, mask: u32) -> String {
        let mut values = Vec::new();
        if mask & CPU != 0
            && let Some(p) = process
        {
            values.push(format!("{p:.0}%"));
        }
        if mask & (CPU | CLOCKS) == (CPU | CLOCKS)
            && let Some(ghz) = s.cpu_ghz
        {
            values.push(format!("{ghz:.2} GHz"));
        }
        if mask & CPU_TEMP != 0
            && let Some(t) = s.cpu_temp
        {
            values.push(format!("{t:.0} °C"));
        }
        values.join("  ")
    }

    fn gpu_text(busy: f32, ms: f32, s: Readings, mask: u32, compact: bool) -> (String, Tone) {
        let mut values = Vec::new();
        if mask & GPU != 0 {
            if busy.is_finite() {
                values.push(format!("{busy:.0}%"));
            }
            if mask & CLOCKS != 0
                && let Some(ghz) = s.gpu.ghz
            {
                values.push(format!("{ghz:.2} GHz"));
            }
            if !compact && ms.is_finite() {
                values.push(format!("~{ms:.1} ms"));
            }
        }
        let mut tone = VALUE;
        if mask & GPU_TEMP != 0
            && let Some(t) = s.gpu.temp
        {
            if t >= 85.0 {
                tone = Tone::Rgb(WARN);
            }
            values.push(format!("{t:.0} °C"));
            if s.gpu.rpm > 0 {
                values.push(format!("{} RPM", s.gpu.rpm));
            }
        }
        (values.join("  "), tone)
    }

    fn hardware_rows(rows: &mut Vec<Row>, readings: Readings, mask: u32, busy: f32) {
        let on = |bit: u32| mask & bit != 0;
        if mask == CLOCKS {
            for (name, reading) in [("CPU", readings.cpu_ghz), ("GPU", readings.gpu.ghz)] {
                if let Some(ghz) = reading {
                    rows.push(line(name, format!("{ghz:.2} GHz"), VALUE))
                }
            }
        }
        let frame_ms = f32::from_bits(FRAME_MS.load(Ordering::Relaxed));
        let figures = on(CPU | GPU).then(threads::figures).flatten();
        // VSync can pace presents independently of the title clock.
        if on(GPU)
            && !crate::host::vsync()
            && let Some(top) = figures.as_ref().and_then(|f| f.top.first())
            && let Some(interval) = crate::frame::pacing_interval()
            && let Some(what) = limit(busy, top.percent, frame_ms, interval)
        {
            rows.push(Row { band: Band::Plain, spans: vec![span(0, what, Tone::Heading)] });
        }
        let ms = frame_ms * busy / 100.0;
        if on(GPU) && busy.is_finite() {
            rows.push(bar("GPU", busy / 100.0, format!("{busy:.0}%"), VALUE));
        }
        let (detail, tone) = gpu_text(f32::NAN, ms, readings, mask, false);
        if !detail.is_empty() {
            rows.push(line(if on(GPU) { "" } else { "GPU" }, detail, if tone == VALUE { Tone::Dim } else { tone }));
        }
        if on(CPU) {
            rows.push(match &figures {
                Some(f) => bar("CPU", f.process / 100.0, format!("{:.0}%", f.process), VALUE),
                None => line("CPU", "-", Tone::Dim),
            });
        }
        let detail = cpu_text(None, readings, mask);
        if !detail.is_empty() {
            rows.push(line(if on(CPU) { "" } else { "CPU" }, detail, Tone::Dim));
        }
        if on(CPU) && let Some(f) = figures {
            cpu_rows(rows, &f);
        }
    }

    /// The errors and warnings logged since the start (`jaxe_core::logging::counts`), as a row: pink once there
    /// is an error.
    fn errors_row() -> Row {
        let (errors, warnings) = jaxe_core::logging::counts();
        let tone = if errors > 0 {
            Tone::Rgb(WARN)
        } else {
            VALUE
        };
        line("ERRORS", format!("{errors}  WARN {warnings}"), tone)
    }

    /// A name cut to `max` characters.
    fn cut(s: &str, max: usize) -> String {
        s.chars().take(max).collect()
    }

    /// The ray-tracing build count at the panel's last refresh ([`crate::rt::activity`]).
    static RT_SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    /// The rate frame generation presents at, in the head.
    const GENERATED: [u8; 3] = [132, 204, 148];

    /// The free space of the layer's heaps, what is under [`ROW_LEAST`]
    /// together, and the card's memory no pool names.
    const FREE: [u8; 3] = [112, 132, 162];
    const OTHER: [u8; 3] = [136, 140, 150];
    const UNNAMED: [u8; 3] = [84, 92, 110];

    /// A pool with less than this on the card has no row of its own.
    const ROW_LEAST: u64 = 64 << 20;

    /// The card's memory by the layer's pools, under the `VRAM` row: a bar
    /// of the pools and the free space of the layer's heaps stacked,
    /// largest first, and the memory no pool names after them, on a scale
    /// whose whole width is the larger of `budget` and `used` (or of what
    /// the pools hold), with a mark at the budget; then, largest first, a
    /// row for each of these of [`ROW_LEAST`] or more, its name in its
    /// colour and its size, with a bar of its share of the same scale
    /// under it; the smaller ones, whatever they are, in one row.
    /// `bar`: the stacked bar of the whole (the HUD tab's VRAM bar, under the VRAM row); `pools`: the rows by pool (its
    /// VRAM by pool), each part shown on its own.
    fn memory(rows: &mut Vec<Row>, budget: u64, used: u64, bar: bool, pools: bool) {
        let a = crate::hostmem::now();
        let mut parts: Vec<(&str, u64, [u8; 3])> = a
            .largest(Place::Card)
            .into_iter()
            .map(|(p, bytes)| (p.name(), bytes, colour(p)))
            .collect();
        if a.free[Place::Card as usize] > 0 {
            parts.push((
                jaxe_core::i18n::text("perf.heaps_free"),
                a.free[Place::Card as usize],
                FREE,
            ));
        }
        parts.sort_by_key(|&(_, bytes, _)| std::cmp::Reverse(bytes));
        let named = a.total(Place::Card);
        let unnamed = used.saturating_sub(named);
        let scale = budget.max(used).max(named).max(1);
        let share =
            |bytes: u64| (u128::from(bytes) * u128::from(u16::MAX) / u128::from(scale)) as u16;
        let meter = |parts: Vec<(u16, [u8; 3])>, mark: Option<u16>, thick: u8| Row {
            band: Band::Meter { parts, mark, thick },
            spans: Vec::new(),
        };
        let stacked = parts
            .iter()
            .map(|&(_, bytes, c)| (share(bytes), c))
            .chain([(share(unnamed), UNNAMED)])
            .collect();
        if bar {
            rows.push(meter(stacked, Some(share(budget)), 6));
        }
        if !pools {
            return;
        }
        if unnamed > 0 {
            let at = parts
                .iter()
                .position(|p| p.1 < unnamed)
                .unwrap_or(parts.len());
            parts.insert(
                at,
                (jaxe_core::i18n::text("perf.unnamed_vram"), unnamed, UNNAMED),
            );
        }
        let small: u64 = parts.iter().filter(|p| p.1 < ROW_LEAST).map(|p| p.1).sum();
        parts.retain(|p| p.1 >= ROW_LEAST);
        if small > 0 {
            parts.push(("Other", small, OTHER));
        }
        const HALF: u16 = COLUMNS / 2;
        for pair in parts.chunks(2) {
            let mut spans = Vec::new();
            for (n, &(name, bytes, c)) in pair.iter().enumerate() {
                let tone = if c == UNNAMED { Tone::Dim } else { Tone::Rgb(c) };
                let size = format!("{:.1}", gb(bytes));
                spans.push(span(n as u16 * (HALF + 1), cut(name, 13), tone));
                if n == 0 {
                    spans.push(span(HALF - 2 - size.len() as u16, size, VALUE));
                } else {
                    spans.push(right(size, VALUE));
                }
            }
            rows.push(Row { band: Band::Plain, spans });
        }
    }

    /// Busiest threads, each as a percentage of one logical core.
    fn cpu_rows(rows: &mut Vec<Row>, f: &threads::Figures) {
        let tone = |percent: f32| {
            if percent >= 90.0 {
                Tone::Rgb(WARN)
            } else {
                VALUE
            }
        };
        let mut row = |b: &threads::Busy| {
            rows.push(Row {
                band: Band::Plain,
                spans: vec![
                    span(1, cut(&b.name, 26), Tone::Dim),
                    right(format!("{:.0}%", b.percent), tone(b.percent)),
                ],
            });
        };
        for b in &f.top {
            row(b);
        }
        if let Some(s) = &f.submitter
            && !f.top.iter().any(|b| b.id == s.id)
        {
            row(s);
        }
        // The performance log's marks (Ctrl+F1), once there is one.
        let marks = crate::perflog::marks();
        if marks > 0 {
            rows.push(line("Mark", format!("{marks}"), VALUE));
        }
    }

    #[derive(Default)]
    struct Pressure {
        previous: Option<(u32, u32)>,
        samples: VecDeque<(u8, u8)>,
    }

    impl Pressure {
        // One sample per full-panel refresh (500 ms), no per-frame queries.
        fn record(&mut self, used: u64, budget: u64, demand: (u32, u32)) -> (u32, u32) {
            let previous = self.previous.replace(demand).unwrap_or(demand);
            let total = demand.0.wrapping_sub(previous.0);
            let pending = demand.1.wrapping_sub(previous.1).min(total);
            let height = |n: u64, d: u64| (n.saturating_mul(255) / d.max(1)).min(255) as u8;
            if self.samples.len() == 120 {
                self.samples.pop_front();
            }
            self.samples
                .push_back((height(used, budget), height(pending.into(), total.into())));
            (pending, total)
        }

        fn rows(&mut self, rows: &mut Vec<Row>, used: u64, budget: u64) {
            let (pending, total) = self.record(used, budget, crate::frame_trace::demand());
            for (vram, label, value) in [
                (
                    true,
                    "VRAM / budget",
                    format!("{:.1}/{:.1} GB", gb(used), gb(budget)),
                ),
                (false, "I/O pending at poll", format!("{pending}/{total}")),
            ] {
                rows.push(line(label, value, VALUE));
                let bars = self
                    .samples
                    .iter()
                    .map(|&(mem, io)| {
                        let h = if vram { mem } else { io };
                        let high = if vram { h >= 230 } else { h > 0 };
                        (h, Tone::Rgb(if high { WARN } else { WHITE }))
                    })
                    .collect();
                rows.push(Row {
                    band: Band::Bars(bars),
                    spans: Vec::new(),
                });
            }
        }
    }

    #[test]
    fn pressure_history_caps_at_one_minute_and_plots_interval_deltas() {
        let mut history = Pressure::default();
        assert_eq!(history.record(4, 8, (100, 10)), (0, 0));
        assert_eq!(history.record(9, 8, (104, 11)), (1, 4));
        assert_eq!(history.samples.back(), Some(&(255, 63)));
        for _ in 0..125 {
            history.record(4, 8, (104, 11));
        }
        assert_eq!(history.samples.len(), 120);
        assert_eq!(history.samples.front(), Some(&(127, 0)));
        let mut rows = Vec::new();
        history.rows(&mut rows, 4, 8);
        assert_eq!(rows.len(), 4);
        assert!(matches!(&rows[1].band,Band::Bars(data) if data.len()==120));
    }

    impl Sampler {
        /// The last minute's stutters: frames longer than twice the minute's median frame and at least 4 ms over
        /// it (a hitch a player sees, not the spread of a steady rate); their count and their share of the
        /// minute's frames in percent. None before [`LOWS_LEAST`] frames.
        fn stutters(&self) -> Option<(usize, f32)> {
            if self.minute.len() < LOWS_LEAST {
                return None;
            }
            let mut sorted: Vec<f32> = self.minute.iter().copied().collect();
            sorted.sort_by(f32::total_cmp);
            let median = sorted[sorted.len() / 2];
            let over = (2.0 * median).max(median + 4.0);
            let count = self.minute.iter().filter(|&&ms| ms > over).count();
            Some((count, count as f32 * 100.0 / self.minute.len() as f32))
        }

        /// The stutters as a row: "1.2 %  (14)", pink from 1 % of the frames.
        fn stutter_row(&self) -> Row {
            match self.stutters() {
                Some((count, share)) => {
                    let tone = if share >= 1.0 {
                        Tone::Rgb(WARN)
                    } else {
                        VALUE
                    };
                    line("STUTTER", format!("{share:.1} %  ({count})"), tone)
                }
                None => line("STUTTER", "-", Tone::Dim),
            }
        }

        /// The compact panel: the frame rate and time, the frames' graph, then a row each for the lows, the
        /// stutters, the CPU, the GPU (busy share, temperature, fan), the memory and the errors.
        fn compact_panel(&self, n: u32, sum: f32, shown: Option<f64>, mask: u32) -> Panel {
            let on = |bit: u32| mask & bit != 0;
            let mut rows = Vec::new();
            let mean_ms = if n > 0 { sum / n as f32 } else { 0.0 };
            let mut head = Vec::new();
            if n > 0 {
                let rate = format!("{:.0}", n as f32 * 1000.0 / sum);
                let mut after = rate.chars().count() as u16 * 2 + 1;
                head.push(span(0, rate, Tone::Rgb(WHITE)));
                if let Some(shown) = shown {
                    let shown = format!("({shown:.0})");
                    let width = shown.chars().count() as u16;
                    head.push(span(after, shown, Tone::Rgb(GENERATED)));
                    after += width + 1;
                }
                head.push(span(after, "FPS", fps_mark()));
                head.push(right(format!("{mean_ms:.1} ms"), Tone::Rgb(WHITE)));
            } else {
                head.push(span(0, "-", Tone::Dim));
                head.push(span(3, "FPS", fps_mark()));
            }
            if on(FPS) {
                rows.push(Row {
                    band: Band::Head,
                    spans: head,
                });
            }
            if on(FRAME_GRAPH) {
                rows.push(graph(&self.times));
            }
            // The lows of the last minute (the slowest hundredth's and thousandth's mean, as frame rates) and its
            // stutters, on one line.
            let mut slowest: Vec<f32> = self.minute.iter().copied().collect();
            slowest.sort_by(|a, b| b.total_cmp(a));
            let mut figures = Vec::new();
            if on(LOWS) {
                let (one, tenth) = if slowest.len() >= LOWS_LEAST {
                    let low = |share: f32| {
                        let k = ((slowest.len() as f32 * share).ceil() as usize).max(1);
                        1000.0 / (slowest[..k].iter().sum::<f32>() / k as f32).max(0.001)
                    };
                    (format!("{:.0}", low(0.01)), format!("{:.0}", low(0.001)))
                } else {
                    ("-".to_owned(), "-".to_owned())
                };
                figures.push(span(0, "1% low", Tone::Dim));
                figures.push(span(7, one, Tone::Rgb(WHITE)));
                figures.push(span(12, "0.1%", Tone::Dim));
                figures.push(span(17, tenth, Tone::Rgb(WHITE)));
            }
            if on(STUTTER) {
                let (text, tone) = match self.stutters() {
                    Some((_, share)) if share >= 1.0 => (format!("{share:.1}%"), Tone::Rgb(WARN)),
                    Some((_, share)) => (format!("{share:.1}%"), Tone::Rgb(WHITE)),
                    None => ("-".to_owned(), Tone::Dim),
                };
                let at = if figures.is_empty() { 0 } else { 21 };
                figures.push(span(at, "stutter", Tone::Dim));
                figures.push(span(at + 8, text, tone));
            }
            if !figures.is_empty() {
                rows.push(Row {
                    band: Band::Plain,
                    spans: figures,
                });
            }
            // A bar each for the GPU's and the CPU's load and the memories in use, the figure after it.
            let readings = threads::readings();
            let busy = f32::from_bits(BUSY.load(Ordering::Relaxed));
            if on(GPU) && busy.is_finite() {
                rows.push(bar(
                    "GPU",
                    busy / 100.0,
                    format!("{busy:.0}%"),
                    Tone::Rgb(WHITE),
                ));
            }
            if on(CPU)
                && let Some(load) = threads::process_load()
            {
                rows.push(bar(
                    "CPU",
                    load / 100.0,
                    format!("{load:.0}%"),
                    Tone::Rgb(WHITE),
                ));
            }
            if on(VRAM)
                && let Some(g) = readings.vram
            {
                let (budget, used) = (g[0][0], g[0][1]);
                let tone = if used > budget {
                    Tone::Rgb(WARN)
                } else {
                    Tone::Rgb(WHITE)
                };
                rows.push(bar(
                    "VRAM",
                    used as f32 / budget.max(1) as f32,
                    format!("{:.1}/{:.0} GB", gb(used), gb(budget)),
                    tone,
                ));
            }
            if on(VRAM_BAR)
                && let Some(g) = readings.vram
            {
                memory(&mut rows, g[0][0], g[0][1], true, false);
            }
            if on(RAM) {
                ram_rows(&mut rows, &readings, true);
            }
            // Detached HUD items also arrive here with just their own bit set.
            let cpu = cpu_text(None, readings, mask | CPU);
            if !cpu.is_empty() {
                rows.push(line("CPU", cpu, Tone::Dim));
            }
            let mut notes = Vec::new();
            if on(CLOCKS)
                && let Some(ghz) = readings.gpu.ghz
            {
                notes.push(format!("{ghz:.1} GHz"));
            }
            if on(GPU_TEMP)
                && let Some(t) = readings.gpu.temp
            {
                notes.push(format!("{t:.0}°C"));
                if readings.gpu.rpm > 0 {
                    notes.push(format!("{} rpm", readings.gpu.rpm));
                }
            }
            if !notes.is_empty() {
                rows.push(Row {
                    band: Band::Plain,
                    spans: vec![span(0, format!("GPU  {}", notes.join(" · ")), Tone::Dim)],
                });
            }
            if on(PAD)
                && let Some((text, tone)) = pad_line(PAD_STATE.load(Ordering::Relaxed))
            {
                rows.push(line("PAD", text, tone));
            }
            if on(ERRORS) {
                rows.push(errors_row());
            }
            fit(Panel { columns: COLUMNS, rows }, mask)
        }

        fn panel(&mut self, mask: u32) -> Panel {
            let on = |bit: u32| mask & bit != 0;
            // The title's frames: the last second's rate, large, and its
            // frame time; after the rate, in brackets, what the swap chain
            // was given while frame generation runs.
            // DLSS or FSR frame generation (`dlssfg`), or XeSS's while it generates.
            let each = crate::dlssfg::generated_each()
                .max(crate::xefg::status().map_or(0, |(_, n)| n.saturating_sub(1)));
            let shown = match (self.presents.front(), self.presents.back()) {
                (Some(&(t0, c0)), Some(&(t1, c1))) if each > 0 && t1 > t0 => {
                    Some((c1 - c0) as f64 / t1.duration_since(t0).as_secs_f64())
                }
                _ => None,
            };
            let (mut n, mut sum) = (0u32, 0.0f32);
            for &ms in self.times.iter().rev() {
                if sum >= RATE_OVER_MS {
                    break;
                }
                (n, sum) = (n + 1, sum + ms);
            }
            let mode = self.toggles % STATES;
            if mode == super::STRIP {
                let busy = f32::from_bits(BUSY.load(Ordering::Relaxed));
                let mask = super::items();
                let cpu = if mask & CPU != 0 {
                    threads::process_load().unwrap_or(f32::NAN)
                } else {
                    f32::NAN
                };
                return frame_strip(n, sum, shown, cpu, busy, mask);
            }
            if mode == super::COMPACT {
                return self.compact_panel(n, sum, shown, mask);
            }
            let mut head = Vec::new();
            if n > 0 {
                let rate = format!("{:.0}", n as f32 * 1000.0 / sum);
                let mut after = rate.chars().count() as u16 * 2 + 1;
                head.push(span(0, rate, Tone::Heading));
                if let Some(shown) = shown {
                    let shown = format!("({shown:.0})");
                    let width = shown.chars().count() as u16;
                    head.push(span(after, shown, Tone::Rgb(GENERATED)));
                    after += width + 1;
                }
                head.push(span(after, "fps", Tone::Dim));
                head.push(right(format!("{:.1} ms", sum / n as f32), VALUE));
            } else {
                head.push(span(0, "-", Tone::Dim));
                head.push(span(3, "fps", Tone::Dim));
            }
            if mode == super::FPS_ONLY {
                // The number and "fps" only: no frame time, sized to the text (drawn with nothing behind it).
                head.retain(|s| !s.text.ends_with(" ms"));
                let columns = head
                    .iter()
                    .map(|s| s.column + s.text.chars().count() as u16 * 2)
                    .max()
                    .unwrap_or(8);
                return Panel {
                    columns,
                    rows: vec![Row {
                        band: Band::Counter,
                        spans: head,
                    }],
                };
            }
            let mut rows = Vec::new();
            let host = crate::host::host();
            let readings = threads::readings();
            let groups = readings.vram;
            let gpu_name = host.as_ref().map(|h| h.adapter_name()).unwrap_or_default();
            let busy = f32::from_bits(BUSY.load(Ordering::Relaxed));
            let mean_ms = if n > 0 { sum / n as f32 } else { 0.0 };
            // The release (the launcher passes version.txt): testers asked which build a screenshot shows.
            if on(VERSION) {
                let release = std::env::var("JAXE_RELEASE").unwrap_or_default();
                rows.push(Row {
                    band: Band::Plain,
                    spans: vec![span(0, "JAXE", Tone::Heading), right(release.trim(), Tone::Dim)],
                });
            }
            // The rate, large, the sizes it is drawn at, and the frame time over its graph.
            head.clear();
            if n > 0 {
                let rate = format!("{:.0}", n as f32 * 1000.0 / sum);
                let mut after = rate.chars().count() as u16 * 2 + 1;
                head.push(span(0, rate, Tone::Rgb(WHITE)));
                if let Some(shown) = shown {
                    let shown = format!("({shown:.0})");
                    let width = shown.chars().count() as u16;
                    head.push(span(after, shown, Tone::Rgb(GENERATED)));
                    after += width + 1;
                }
                head.push(span(after, "FPS", fps_mark()));
            } else {
                head.push(span(0, "-", Tone::Dim));
                head.push(span(3, "FPS", fps_mark()));
            }
            if on(FPS) {
                rows.push(Row {
                    band: Band::Head,
                    spans: head,
                });
            }
            if on(FPS) {
                let [rw, rh, ow, oh] = crate::dlss::sizes();
                if rw > 0 && ow > 0 {
                    let from = format!("{rw}x{rh}");
                    let to = from.len() as u16 + 1;
                    rows.push(Row {
                        band: Band::Plain,
                        spans: vec![span(0, from, VALUE), span(to, format!("to {ow}x{oh}"), Tone::Dim)],
                    });
                }
                rows.push(line("Frame time", format!("{mean_ms:.1} ms"), VALUE));
            }
            if on(FRAME_GRAPH) {
                rows.push(graph(&self.times));
            }
            // The last minute's frames: the slowest hundredth and the
            // slowest thousandth of them, each as the mean of those
            // frames' times (at least one frame), and the longest.
            let mut slowest: Vec<f32> = self.minute.iter().copied().collect();
            slowest.sort_by(|a, b| b.total_cmp(a));
            let low = |share: f32| {
                let k = ((slowest.len() as f32 * share).ceil() as usize).max(1);
                slowest[..k].iter().sum::<f32>() / k as f32
            };
            if on(LOWS) {
                let known = slowest.len() >= LOWS_LEAST;
                let rate = |ms: f32| if known { format!("{:.0}", 1000.0 / ms.max(0.001)) } else { "-".to_owned() };
                let (one, tenth) = if known { (low(0.01), low(0.001)) } else { (0.0, 0.0) };
                let long = if known { format!("{:.1} ms", slowest[0]) } else { "-".to_owned() };
                let name = |key| cut(jaxe_core::i18n::text(key), 12);
                rows.push(Row {
                    band: Band::Plain,
                    spans: vec![
                        span(0, name("perf.1pct_low"), Tone::Dim),
                        span(13, name("perf.01pct_low"), Tone::Dim),
                        right(name("perf.longest"), Tone::Dim),
                    ],
                });
                rows.push(Row {
                    band: Band::Plain,
                    spans: vec![span(0, rate(one), VALUE), span(13, rate(tenth), VALUE), right(long, VALUE)],
                });
            }
            if on(STUTTER) {
                rows.push(self.stutter_row());
            }
            hardware_rows(&mut rows, readings, mask, busy);
            if on(super::DRIVES) {
                let shared = super::super::drives::DISKS
                    .get()
                    .is_some_and(|[game, cache]| game.is_some() && game == cache);
                drive_rows(&mut rows, &readings, shared);
            }
            if on(RAM) {
                ram_rows(&mut rows, &readings, false);
            }
            // The card's memory as asked once above for this refresh.
            if let Some(g) = groups {
                let over = |group: [u64; 4]| {
                    if group[1] > group[0] {
                        Tone::Fixed
                    } else {
                        VALUE
                    }
                };
                let target = crate::cardmem::figures().map_or(g[0][0], |f| f.target());
                if on(VRAM) {
                    rows.push(line(
                        "VRAM",
                        format!(
                            "{:.1} / {:.1} / {:.1} GB",
                            gb(g[0][1]),
                            gb(target),
                            gb(g[0][0])
                        ),
                        over(g[0]),
                    ));
                }
                if on(VRAM) && let Some(status) = crate::cardmem::auto::status() {
                    rows.push(line("Memory auto", status, VALUE));
                }
                if on(super::PRESSURE_HISTORY) {
                    self.pressure.rows(&mut rows, g[0][1], g[0][0]);
                } else if !super::on(super::PRESSURE_HISTORY) {
                    self.pressure = Pressure::default();
                }
                if on(VRAM_BAR) || on(POOLS) {
                    memory(&mut rows, g[0][0], g[0][1], on(VRAM_BAR), on(POOLS));
                }
                if on(POOLS) && g[1][1] >= 1 << 29 {
                    rows.push(line(
                        jaxe_core::i18n::text("perf.shared"),
                        format!("{:.1} / {:.1} GB", gb(g[1][1]), gb(g[1][0])),
                        over(g[1]),
                    ));
                }
                // A line between the card's memory by pool and the general details under it.
                if on(POOLS) {
                    rows.push(Row {
                        band: Band::Rule,
                        spans: Vec::new(),
                    });
                }
            }
            if on(SYSTEM) {
                // Reuse two duplicate readouts for the RAM split and commit.
                // A separate Hardware & session panel keeps its own summary.
                let detail = if on(RAM) {
                    right(format!("SESSION {}", session()), VALUE)
                } else {
                    let ram = readings
                        .resident
                        .map_or_else(String::new, |n| format!("{:.1} GB  ", gb(n)));
                    right(format!("{ram}{mean_ms:.1} MS"), VALUE)
                };
                let room = detail.column.saturating_sub(2).min(22) as usize;
                rows.push(Row {
                    band: Band::Plain,
                    spans: vec![span(0, cut(cpu_name(), room), Tone::Rgb(NAME)), detail],
                });
                if !on(RAM) && let Some(available) = readings.available {
                    let total = readings.total;
                    let used = total.saturating_sub(available);
                    let percent = used as f64 * 100.0 / total.max(1) as f64;
                    rows.push(Row {
                        band: Band::Plain,
                        spans: vec![
                            span(0, format!("{:.0} GB RAM", gb(total)), Tone::Rgb(NAME)),
                            right(
                                format!("{percent:.0} %  {:.1} GB", gb(used)),
                                Tone::Rgb(WHITE),
                            ),
                        ],
                    });
                }
                rows.push(Row {
                    band: Band::Plain,
                    spans: {
                        let (sticks, latency) = memory_kind();
                        let mut v = vec![span(0, sticks.to_owned(), Tone::Rgb(NAME))];
                        if let Some(ns) = latency {
                            v.push(right(format!("{ns:.0} ns"), Tone::Rgb(WHITE)));
                        }
                        v
                    },
                });
                rows.push(Row {
                    band: Band::Plain,
                    spans: {
                        let mut v = vec![span(
                            0,
                            cut(&gpu_name.replace("AMD ", "").replace("NVIDIA ", ""), 18),
                            Tone::Rgb(NAME),
                        )];
                        let vram =
                            groups.map_or(String::new(), |g| format!("  {:.1} GB", gb(g[0][1])));
                        let busy = if busy.is_nan() {
                            String::new()
                        } else {
                            format!("{busy:.0} %")
                        };
                        v.push(right(format!("{busy}{vram}"), Tone::Rgb(WHITE)));
                        v
                    },
                });
                if !on(RAM) {
                    rows.push(Row {
                        band: Band::Plain,
                        spans: vec![
                            span(0, "SESSION", Tone::Rgb(NAME)),
                            right(session(), VALUE),
                        ],
                    });
                }
            }
            // Host pipelines made and loaded so far; and, while any is being
            // made, those being made now and those queued behind them (the
            // queue's count holds both).
            // Ray tracing: on while the title built structures in the last second (the counter moved since the
            // panel's last refresh a second ago or less); frame generation: the generator presenting now.
            let (builds, host_rt) = crate::rt::activity();
            let rt_on = on(RENDER) && builds != RT_SEEN.swap(builds, Ordering::Relaxed);
            let rt_line = match (rt_on, host_rt) {
                (true, _) => ("ON", Tone::Rgb(GENERATED)),
                (false, true) => ("IDLE", Tone::Dim),
                (false, false) => ("OFF", Tone::Dim),
            };
            if on(RENDER) {
                if let Ok(console) = std::env::var("JAXE_CONSOLE_SHOWN") {
                    rows.push(line("PROFILE", console, VALUE));
                }
                let profile = std::env::var("JAXE_GPU_PROFILE_SHOWN").unwrap_or_default();
                let profile = [
                    "RX 9000",
                    "RX 7000",
                    "RX 6000",
                    "RX 5000",
                    "Legacy",
                    "Vega",
                    "GTX 9xx",
                    "GTX 10xx",
                    "GTX 16xx",
                    "RTX 20xx",
                    "RTX 30xx",
                    "RTX 40xx",
                    "RTX 50xx",
                    "NVIDIA",
                    "Intel Arc",
                ]
                .into_iter()
                .find(|name| name.eq_ignore_ascii_case(profile.trim()))
                .unwrap_or("Other");
                rows.push(line(jaxe_core::i18n::text("perf.gpu_profile"), profile, VALUE));
                rows.push(line(jaxe_core::i18n::text("perf.gpu_driver"), graphics_driver(), VALUE));
                rows.push(line("RT", rt_line.0, rt_line.1));
                let nr_shown = std::env::var("JAXE_NR_SHOWN").unwrap_or_default();
                let nr_loaded = !nr_shown.is_empty() && module_loaded("JAXE_NR_PROXY");
                rows.push(neural_row(&nr_shown, nr_loaded, crate::nr::status()));
                let pt = std::env::var("JAXE_PT_SHOWN").unwrap_or_default();
                let pt = match pt.as_str() {
                    "ON" | "AUTO" if nr_loaded => (format!("REQUESTED {pt}"), Tone::Dim),
                    _ => ("OFF".to_owned(), Tone::Dim),
                };
                rows.push(line("PATH TRACING", pt.0, pt.1));
                rows.push(upscaler_row(
                    crate::dlss::upscaler(),
                    crate::fsr::version().as_deref(),
                    &std::env::var("JAXE_UPSCALER_VARIANT").unwrap_or_default(),
                    module_loaded("JAXE_UPSCALER_MODULE"),
                    crate::anr::status(),
                ));
                // Its mode (XeSS: the one it was made with; others: by the render size's part of the output's) at the
                // last upscale (the sizes stand under the rate).
                let [rw, _, ow, _] = crate::dlss::sizes();
                if rw > 0 && ow > 0 {
                    let ratio = f64::from(ow) / f64::from(rw);
                    let mode = match crate::dlss::upscaler() {
                        crate::dlss::XESS => {
                            crate::xess::mode().unwrap_or("?").to_ascii_uppercase()
                        }
                        _ => match ratio {
                            r if r >= 2.8 => "ULTRA PERFORMANCE",
                            r if r >= 1.9 => "PERFORMANCE",
                            r if r >= 1.62 => "BALANCED",
                            r if r >= 1.42 => "QUALITY",
                            r if r >= 1.15 => "ULTRA QUALITY",
                            _ => "NATIVE AA",
                        }
                        .to_owned(),
                    };
                    rows.push(line("MODE", format!("{mode} {ratio:.2}x"), VALUE));
                }
            }
            if on(FRAME_GEN) {
                rows.push(frame_gen_row(
                    crate::xefg::active(),
                    crate::xefg::status(),
                    crate::dlssfg::running(),
                    crate::dlssfg::generated_each(),
                    &std::env::var("JAXE_FG_ROUTE").unwrap_or_default(),
                    module_loaded("JAXE_FG_MODULE"),
                ));
                // Anti-Lag 2: on, with the driver's per-frame updates (they grow while it works, in the world only: the
                // update runs at the start of each simulation tick).
                let al = match crate::antilag::status() {
                    _ if crate::antilag::driver_disable_failed() => ("OFF FAILED".to_owned(), Tone::Dim),
                    _ if crate::antilag::guard_tripped() => ("OFF (GUARD)".to_owned(), Tone::Dim),
                    (true, true, n) => (format!("ON ({n})"), Tone::Rgb(GENERATED)),
                    (true, false, _) => ("NOT IN DRIVER".to_owned(), Tone::Dim),
                    _ => ("OFF".to_owned(), Tone::Dim),
                };
                rows.push(line("ANTI-LAG 2", al.0, al.1));
                // TURN measures the input sample to the real frame's Present call only.
                if let Some(status) = crate::framewarp::status() {
                    use crate::framewarp::Status;
                    let text = match status {
                        Status::Paused => "ON, PAUSED (FRAME GEN)".to_owned(),
                        Status::NoInput => "ON, NO INPUT SOURCE".to_owned(),
                        Status::Idle => "ON, IDLE".to_owned(),
                        Status::Turn { degrees, ms } => {
                            format!("TURN {ms:.1} MS  ({degrees:.2} DEG)")
                        }
                    };
                    rows.push(line("FRAME WARP", text, Tone::Rgb(GENERATED)));
                }
            }
            if on(PAD)
                && let Some((text, tone)) = pad_line(PAD_STATE.load(Ordering::Relaxed))
            {
                rows.push(line("PAD", text, tone));
            }
            if on(ERRORS) {
                rows.push(errors_row());
            }
            let [made, loaded, making, waiting] = crate::pipeline::host_counts();
            if on(PIPELINES) {
                rows.push(line(
                    jaxe_core::i18n::text("perf.pipelines"),
                    format!("{}", made + loaded),
                    VALUE,
                ));
            }
            if on(PIPELINES) && waiting > 0 {
                let queued = waiting.saturating_sub(making);
                rows.push(line(
                    jaxe_core::i18n::text("perf.compiling"),
                    jaxe_core::i18n::format("perf.compiling_detail", &[&making, &queued]),
                    Tone::Fixed,
                ));
            }
            // No line left at the bottom when nothing the HUD tab keeps comes after it.
            while rows.last().is_some_and(|r| r.band == Band::Rule) {
                rows.pop();
            }
            fit(Panel { columns: COLUMNS, rows }, mask)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::{ALL_ITEMS, ITEMS};
        use super::*;

        fn check_label(row: Row, label: &str, value: &str) {
            assert_eq!(row.spans[0].text, label);
            assert_eq!(row.spans[1].text, value);
            assert!(usize::from(row.spans[1].column) > label.len(), "{row:?}");
        }

        #[test]
        fn upscaler_shows_provider_separately_from_ffx_input_and_fallback() {
            use crate::anr::Status::Inactive;
            use crate::dlss::{DLSS, FSR, OWN};
            for (variant, loaded, v, expected) in [
                ("fp8-exact", true, "4.1.2", "FSR 4 FP8 EXACT LOADED"),
                ("fp8-exact", false, "4.1.2", "FSR 4 (4.1.2)"),
                ("fp8-exact", true, "3.1.6", "FSR 3 (3.1.6)"),
                ("noexcuse", true, "4.1.2", "NOEXCUSE-SR LOADED"),
                ("noexcuse", false, "4.1.2", "NOEXCUSE-SR NOT LOADED"),
                ("dittosr", true, "3.1.6", "DITTOSR 0.7.1 LOADED"),
                ("dittosr", false, "3.1.6", "DITTOSR NOT LOADED"),
                ("", false, "3.1.6", "FSR 3 (3.1.6)"),
                ("exact", true, "4.1.2", "FSR 4 EXACT (4.1.2)"),
                ("exact", true, "3.1.6", "FSR 3 (3.1.6)"),
                ("exact", false, "4.1.2", "FSR 4 (4.1.2)"),
                ("lite", true, "4.1.2", "FSR 4.1.2 LITE REQUESTED"),
                ("lite", false, "4.1.2", "FSR 4 (4.1.2)"),
                ("nr-exact", true, "4.1.2", "FSR 4 EXACT AMD-NR SET"),
                ("nr-lossy-experimental", true, "4.1.2", "FSR 4 LOSSY EXP AMD-NR SET"),
            ] {
                check_label(upscaler_row(FSR, Some(v), variant, loaded, Inactive), "UPSCALER", expected);
            }
            check_label(upscaler_row(DLSS, None, "dittosr", true, Inactive), "UPSCALER", "DLSS");
            check_label(upscaler_row(OWN, None, "lite", true, Inactive), "UPSCALER", "GAME OWN");
        }

        #[test]
        fn upscaler_shows_pending_anr_then_the_actual_provider() {
            use crate::anr::Status::{Active, Inactive, Starting};
            use crate::dlss::{DLSS, FSR};
            for (status, expected) in [
                (Starting("ANR SR"), "ANR SR STARTING"),
                (Starting("ANR RR"), "ANR RR STARTING"),
                (Active("ANR SR"), "ANR SR"),
                (Active("ANR RR"), "ANR RR"),
                (Inactive, "FSR 3 (3.1.6)"),
            ] {
                check_label(upscaler_row(FSR, Some("3.1.6"), "", false, status), "UPSCALER", expected);
            }
            check_label(upscaler_row(FSR, Some("4.1.2"), "", false, Inactive), "UPSCALER", "FSR 4 (4.1.2)");
            check_label(upscaler_row(DLSS, None, "", false, Starting("ANR RR")), "UPSCALER", "DLSS");
        }

        #[test]
        fn frame_gen_shows_only_the_live_generator_and_its_reported_multiplier() {
            use crate::dlssfg::Generator::{Dlss, Fsr};
            let xe = |route, loaded| {
                frame_gen_row(true, Some(("2.1.0".into(), 2)), None, 0, route, loaded)
            };
            check_label(xe("xefg-opti", true), "FRAME GEN", "XESS FG 2.1.0 2X OPTISCALER");
            check_label(xe("xefg-opti", false), "FRAME GEN", "XESS FG 2.1.0 2X");
            check_label(xe("xefg-nr", true), "FRAME GEN", "XESS FG 2.1.0 2X AMD-NR");
            check_label(xe("", false), "FRAME GEN", "XESS FG 2.1.0 2X");
            let waiting = frame_gen_row(true, None, None, 0, "xefg-opti", true);
            check_label(waiting, "FRAME GEN", "XESS FG WAITING OPTISCALER");
            let fg = |g, n, route| frame_gen_row(false, None, g, n, route, true);
            check_label(fg(Some(Dlss), 2, "anr"), "FRAME GEN", "ANR OPTISCALER 3X");
            check_label(fg(Some(Dlss), 0, "anr"), "FRAME GEN", "OFF");
            check_label(fg(None, 0, "xefg-opti"), "FRAME GEN", "OFF");
            check_label(fg(None, 0, "manual"), "FRAME GEN", "MANUAL OPTISCALER UNKNOWN");
            check_label(fg(Some(Fsr), 1, "noexcuse-fg"), "FRAME GEN", "NOEXCUSE-FG LOADED");
            check_label(fg(None, 0, "noexcuse-fg"), "FRAME GEN", "OFF");
            check_label(
                frame_gen_row(false, None, Some(Fsr), 1, "noexcuse-fg", false),
                "FRAME GEN",
                "NOEXCUSE-FG NOT LOADED",
            );
            let fsr = fg(Some(Fsr), 1, "fsr-nr");
            assert!(fsr.spans[1].text.starts_with("FSR "));
            assert!(fsr.spans[1].text.ends_with(" 2X AMD-NR"));
            assert!(!fg(Some(Fsr), 1, "xefg-nr").spans[1].text.contains("AMD-NR"));
        }

        #[test]
        fn f9_proxy_requests_do_not_claim_active_neural_rendering() {
            assert_eq!(neural_row("", false, None), line("NEURAL RENDERING", "OFF", Tone::Dim));
            assert_eq!(neural_row("AUTO X1", false, None), line("NEURAL RENDERING", "NOT LOADED", Tone::Dim));
            assert_eq!(neural_row("AUTO X1", true, None), line("AMD-NR REQUESTED", "AUTO X1", Tone::Dim));
            assert_eq!(
                neural_row("AUTO X1 + RTGI + GI + LOOK", true, None),
                line("NEURAL RENDERING", "REQUESTED", Tone::Dim)
            );
            assert_eq!(
                neural_row("AUTO X1", true, Some(("MOCHI".into(), true))),
                line("NEURAL RENDERING", "MOCHI", Tone::Rgb(GENERATED))
            );
        }

        #[test]
        fn f9_cycles_full_compact_load_strip_transparent_counter_then_hidden() {
            use crate::overlay::{self, Look, Place, perf};

            let original = perf::state();
            perf::set_state(0);
            let slot = &overlay::SLOTS[Place::Corner as usize];
            // A detached FPS line has its own slot. Changing modes hides stale slots.
            perf::set_placement(0, Some([150, 25, 300]));
            assert_eq!(perf::placement(0), Some([100, 25, 200]));
            perf::set_state(perf::FULL);
            frame();
            let part = &overlay::SLOTS[3];
            assert!(part.shown.load(Ordering::Acquire));
            assert!(!part.panel.lock().unwrap().as_ref().unwrap().1.rows.is_empty());
            perf::set_placement(0, None);
            perf::set_state(0);
            frame();
            assert!(!part.shown.load(Ordering::Acquire));
            // Existing F10 IDs stay stable even though the order changes.
            for mode in [2, 1, 4, 3] {
                perf::toggle();
                assert_eq!(perf::state(), mode);
                assert_eq!(perf::needs_samples(), mode != perf::FPS_ONLY);
                if mode <= 2 {
                    continue;
                }
                frame();
                assert!(slot.shown.load(Ordering::Acquire));
                let held = slot.panel.lock().unwrap();
                let (_, panel) = held.as_ref().unwrap();
                assert_eq!(panel.rows.len(), 1);
                let row = &panel.rows[0];
                if mode == 4 {
                    assert_eq!(row.band, Band::Strip);
                    let labels: Vec<_> = row.spans.iter().map(|s| s.text.as_str()).collect();
                    assert!(labels[0].contains("FPS"));
                    assert!(labels[0..2].iter().any(|text| text.contains("ms")));
                    assert_eq!((labels[labels.len() - 4], labels[labels.len() - 2]), ("CPU", "GPU"));
                } else {
                    assert_eq!(row.band, Band::Counter);
                    assert!(Look::performance(1.0, panel).bare);
                    assert!(row.spans.iter().all(|s| !s.text.contains("ms")));
                }
            }
            perf::toggle();
            assert_eq!(perf::state(), 0);
            assert!(!perf::needs_samples());
            assert!(!slot.shown.load(Ordering::Acquire));
            assert!(lock().is_none());
            perf::set_state(original);
        }

        #[test]
        fn frame_strip_separates_game_time_from_output_and_respects_hud_choices() {
            use crate::overlay::{Look, raster};

            let panel = frame_strip(60, 1000.0, Some(120.0), 32.0, 97.0, ALL_ITEMS);
            let row = &panel.rows[0];
            assert_eq!(row.band, Band::Strip);
            let labels: Vec<_> = row.spans.iter().map(|s| s.text.trim()).collect();
            assert_eq!(
                labels,
                ["GAME", "60 FPS", "16.7 ms", "OUT 120 FPS", "CPU", "32%", "GPU", "97%"]
            );
            assert_ne!(row.spans[1].tone, row.spans[3].tone);
            for pair in row.spans.windows(2) {
                assert!(pair[0].column + (pair[0].text.len() as u16) < pair[1].column);
            }
            for scale in [0.75, 1.0] {
                let picture = raster(&panel, Look::performance(scale, &panel));
                assert!(picture.height <= 36);
                assert!(picture.pixels.iter().any(|&p| p != picture.pixels[0]));
            }
            let fps = frame_strip(60, 1000.0, None, 32.0, 97.0, FPS);
            assert_eq!(fps.rows[0].spans.len(), 2);
            assert_eq!(fps.rows[0].spans[0].text.trim(), "60 FPS");
            let gpu = frame_strip(60, 1000.0, Some(120.0), 32.0, 97.0, GPU);
            assert_eq!(gpu.rows[0].spans.len(), 2);
            assert_eq!(gpu.rows[0].spans[0].text, "GPU");
            let cpu = frame_strip(60, 1000.0, None, 32.0, 97.0, CPU);
            assert_eq!(cpu.rows[0].spans.len(), 2);
            assert_eq!(cpu.rows[0].spans[0].text, "CPU");
            assert_eq!(cpu.rows[0].spans[1].text.trim(), "32%");
            let missing = frame_strip(0, 0.0, None, f32::NAN, 97.0, CPU | GPU);
            assert_eq!(missing.rows[0].spans[1].text.trim(), "--%");
            assert_eq!(missing.rows[0].spans[3].text.trim(), "97%");
            let empty = frame_strip(0, 0.0, None, f32::NAN, f32::NAN, 0);
            assert_eq!(empty.rows[0].spans[0].text, "F10 > HUD");
        }

        #[test]
        fn fps_counter_keeps_a_dark_edge_and_a_transparent_background() {
            use crate::overlay::{Look, raster};

            let panel = Panel {
                columns: 4,
                rows: vec![Row {
                    band: Band::Counter,
                    spans: vec![span(0, "60", Tone::Heading)],
                }],
            };
            for scale in [0.75, 1.0] {
                let look = Look::performance(scale, &panel);
                assert!(look.bare);
                let picture = raster(&panel, look);
                assert_eq!(picture.pixels[0], [0, 0, 0, 255]);
                assert!(picture.pixels.contains(&[1, 1, 1, 255]));
                assert!(
                    picture
                        .pixels
                        .iter()
                        .any(|p| p[..3].iter().any(|&v| v > 100))
                );
            }
        }

        #[test]
        fn limit_needs_valid_loads_and_headroom_below_the_cap() {
            let hint = |gpu, cpu, ms| limit(gpu, cpu, ms, Duration::from_millis(20));
            assert_eq!(hint(95.0, 80.0, 25.0), Some("Likely GPU limit"));
            assert_eq!(hint(70.0, 90.0, 25.0), Some("Likely CPU limit"));
            assert_eq!(hint(70.0, 50.0, 25.0), None);
            assert_eq!(hint(94.9, 95.0, 25.0), None);
            assert_eq!(hint(95.0, 90.0, 25.0), None);
            assert_eq!(hint(99.0, 50.0, 20.5), None);
            assert_eq!(hint(70.0, 95.0, 20.0), None);
            for bad in [f32::NAN, f32::INFINITY, -1.0, 101.0] {
                assert_eq!(hint(bad, 95.0, 25.0), None);
                assert_eq!(hint(99.0, bad, 25.0), None);
            }
            assert_eq!(hint(99.0, 50.0, f32::NAN), None);
        }

        #[test]
        fn the_graph_is_filled_in_the_accent_and_keeps_its_card_at_every_scale() {
            use crate::overlay::{Look, accent, raster};
            let times: VecDeque<f32> = (0..GRAPH).map(|n| 16.0 + (n % 7) as f32).collect();
            let panel = Panel {
                columns: COLUMNS,
                rows: vec![bar("GPU", 0.97, "97%".to_owned(), VALUE), graph(&times), graph(&VecDeque::new())],
            };
            for scale in [0.75, 1.0, 1.5, 2.0] {
                let p = raster(&panel, Look::performance(scale, &panel));
                let [r, g, b] = accent();
                assert!(p.pixels.iter().filter(|&&q| q == [r, g, b, 255]).count() > p.width as usize);
            }
        }

        #[test]
        fn ram_without_consistent_residency_never_subtracts_commit() {
            let mut s = Readings {
                total: 32 << 30,
                available: Some(12 << 30),
                private_commit: Some(14 << 30),
                ..Default::default()
            };
            for resident in [None, Some(21 << 30)] {
                s.resident = resident;
                for compact in [false, true] {
                    let mut rows = Vec::new();
                    ram_rows(&mut rows, &s, compact);
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0].spans[0].text, "RAM 20.0/32.0 GB");
                }
            }
            s.resident = None;
            s.available = None;
            s.commit_mib = Some((0, 0));
            let mut rows = Vec::new();
            ram_rows(&mut rows, &s, false);
            assert!(rows.is_empty());
        }

        #[test]
        fn drive_load_separates_disks_and_does_not_invent_idle_readings() {
            use jaxe_core::i18n::text;
            let mut s = Readings {
                disk_read_mbps: Some(50.0), // System total cannot fill a missing disk.
                ..Default::default()
            };
            s.drives[1].busy_pct = Some(75.0);
            let mut rows = Vec::new();
            drive_rows(&mut rows, &s, false);
            assert_eq!(rows[0], line(text("perf.disk_game"), "-", Tone::Dim));
            assert_eq!(
                rows[1],
                bar(text("perf.disk_cache"), 0.75, "75%".into(), VALUE)
            );
            rows.clear();
            s.drives[0].busy_pct = Some(0.0);
            drive_rows(&mut rows, &s, true);
            assert_eq!(
                rows,
                [bar(text("perf.disk_shared"), 0.0, "0%".into(), VALUE)]
            );
        }

        #[test]
        fn hud_choices_have_unique_bits_and_defaults() {
            let mut used = 0;
            for &(name, bit, _) in ITEMS {
                assert!(bit.is_power_of_two());
                assert_eq!(used & bit, 0, "{name}");
                used |= bit;
            }
            assert_eq!(used, ALL_ITEMS);
        }

        #[test]
        fn memory_auto_status_never_covers_its_label() {
            use crate::cardmem::auto::status_text;
            assert_eq!(status_text(0, 0), "Normal, 0 MiB freed");
            assert_eq!(status_text(3, 142 << 20), "Critical, 142 MiB freed");
            assert_eq!(status_text(2, 1536 << 20), "High, 1.5 GiB freed");
            for level in 0..5 {
                for mib in [0, 142, 1023, 1024, 10_239, 10_240, 9_999 << 10] {
                    let row = line("Memory auto", status_text(level, mib << 20), VALUE);
                    let end = |s: &Span| s.column + s.text.chars().count() as u16;
                    let (label, value) = (&row.spans[0], &row.spans[1]);
                    assert!(value.column >= end(label) + 2, "{}", value.text);
                    assert_eq!(end(value), COLUMNS);
                }
            }
        }

        #[test]
        fn optional_sensors_and_toggles_keep_rows_compact() {
            let mut s = Readings::default();
            assert_eq!(cpu_text(Some(32.0), s, ALL_ITEMS), "32%");
            assert_eq!(cpu_text(None, s, CPU_TEMP), "");
            assert_eq!(gpu_text(f32::NAN, f32::NAN, s, ALL_ITEMS, true).0, "");
            s.cpu_temp = Some(72.0);
            s.cpu_ghz = Some(4.85);
            s.gpu.ghz = Some(2.7);
            s.gpu.temp = Some(68.0);
            s.gpu.rpm = 1450;
            assert_eq!(cpu_text(Some(32.0), s, ALL_ITEMS), "32%  4.85 GHz  72 °C");
            assert_eq!(cpu_text(Some(32.0), s, CPU), "32%");
            assert_eq!(cpu_text(None, s, CPU_TEMP), "72 °C");
            let compact = gpu_text(96.0, 14.4, s, ALL_ITEMS, true).0;
            assert_eq!(compact, "96%  2.70 GHz  68 °C  1450 RPM");
            assert_eq!(
                gpu_text(96.0, 14.4, s, GPU | CLOCKS, false).0,
                "96%  2.70 GHz  ~14.4 ms"
            );
            let full = gpu_text(100.0, 16.0, s, ALL_ITEMS, true).0;
            assert!(full.chars().count() + 5 <= COLUMNS as usize);
        }

    }
}
