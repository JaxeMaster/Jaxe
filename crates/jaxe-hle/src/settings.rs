//! The layer's settings for the title (`jaxe_game::settings`): the
//! settings file beside the saves, the values it gives put into the
//! title's settings blocks at the title's own points, and the menu over
//! the game that changes them (F10, [`input`]).
//!
//! How a value reaches the title: at the entry of every
//! `frame_settings_mgr_apply` ([`applying`]), the block the title is about
//! to make current gets every value of ours, so the boot apply has them
//! before anything reads them. What this run puts in is fixed at the start
//! for an option that takes effect at the next start. An option that takes
//! effect while the title runs is changed the way the title's menu pages
//! change a setting: at the entry of the condition of the settings
//! manager's update ([`asking`]), which the title asks every frame, a copy
//! of the current block with the new value goes to the manager's set. The set keeps it as
//! pending, which the update then commits through the apply, or, for a
//! field of the title's restart list, as restart-pending with a frame
//! reset asked for, which the render thread commits at its next frame
//! boundary before it makes the renderer's resources again
//! (`jaxe_game::settings::When::Reset`).

pub(crate) mod activity;
mod file;
mod menu;
pub(crate) use menu::quick_open;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use jaxe_game::hooks::SettingsManager;
use jaxe_game::settings::{BLOCK_SIZE, Kind, SETTINGS, Setting, Target, When, size, size_of};

pub(crate) use menu::camera_slider;
pub use menu::native_labels::install as install_save_labels;
pub(crate) use menu::native_labels::story_read;
pub use menu::{
    BACK, CONFIRM, DOWN, FIRST_PERSON, LEFT, NEXT_PAGE, PREV_PAGE, QUICK, RIGHT, TOGGLE, UP,
    ask_quit, input, input_with_keys, is_open, reset_frame, reset_test_thread,
};
pub(crate) use menu::input_with_rebind;
#[cfg(test)]
pub(crate) use menu::listen_for_rebind;

/// An option's value: one of its choices, or `None`, the title's own (the
/// layer's, for one of the layer's options).
type Pick = Option<usize>;

struct Opt {
    def: &'static Setting,
    /// The file's value.
    wanted: Pick,
    /// What this run puts into the title: the file's value at the start for
    /// an option that takes effect at the next start, the last one given to
    /// the title for one that takes effect at once.
    running: Pick,
    /// The full-size preset holds GI at High without replacing the file's choice.
    fixed_by_reflections: bool,
    /// A change of an option that takes effect at once, waiting for the
    /// manager's next update.
    queued: Option<Pick>,
    /// The title's own value as its blocks carry it where ours is not in
    /// them (read at its first apply for every option).
    title: Option<f64>,
    /// The environment's value, when a variable fixes the option: its text,
    /// the number, and whether the variable itself gave it (a default
    /// derived from the monitor does not fix the option).
    env: Option<(String, f64, bool)>,
}

impl Opt {
    /// The number this run writes, if any.
    fn written(&self) -> Option<f64> {
        self.env
            .as_ref()
            .map(|e| e.1)
            .or_else(|| self.running.map(|i| self.def.choices[i].value))
            // Both the title flag and the grid hook must see the same default.
            .or_else(|| {
                (self.def.target == Target::FOG_RESOLUTION)
                    .then(|| f64::from(jaxe_gpu::default_fog_percent()))
            })
    }

    /// When a change takes effect in this run. One of the layer's own
    /// options does not go through the title's settings manager.
    fn when(&self, live: bool) -> When {
        // The title can reset these fields live, but the full-size buffers and
        // shader variants belong to this run. Change them together on restart.
        if (self.def.key == "reflection_quality"
            && [self.running, self.wanted]
                .into_iter()
                .flatten()
                .any(|i| self.def.choices[i].text == "ultra"))
            || self.fixed_by_reflections
        {
            return When::Start("reflection settings are applied at startup");
        }
        // Down from ultra the title keeps parts of its lighting at ultra's size until it starts again:
        // squares on shiny surfaces, dark shade (LarpCity #1146 holds the same step back).
        if self.def.key == "global_illumination_quality" {
            let ultra = self.def.choices.iter().find(|c| c.text == "ultra").map(|c| c.value);
            if ultra.is_some() && self.written().or(self.title) == ultra {
                return When::Start("the title does not leave ultra lighting cleanly while it runs");
            }
        }
        if (self.def.target.is_lens() || self.def.target == Target::VehicleHeight)
            && !crate::fov::available()
        {
            return When::Start("restart to enable camera scaling on supported builds");
        }
        match self.def.when {
            When::Now | When::Reset if !live && self.def.target.in_block() => {
                When::Start("no hook of the condition of the settings manager's update")
            }
            When::Reset
                if matches!(
                    self.def.target,
                    Target::Upscaler | Target::UpscalerScale | Target::FsrVersion
                ) && !jaxe_gpu::dlss::live() =>
            {
                When::Start("neither DLSS nor FSR is there, or no hook of the title's frame reset")
            }
            w => w,
        }
    }

    fn text(&self, pick: Pick) -> String {
        match pick {
            Some(i) => self.def.choices[i].text.to_owned(),
            None if let Some(ours) = self.def.target.layer_default() => format!("default ({ours})"),
            None => match self.title {
                Some(v) => format!("title ({})", self.number(v)),
                None => "title".to_owned(),
            },
        }
    }

    /// Display text for the F10 overlay menu (localised, unlike [`Self::text`]).
    fn display_text(&self, pick: Pick) -> String {
        match pick {
            Some(i) => display_choice(self.def.target, self.def.choices[i].text),
            None if let Some(ours) = self.def.target.layer_default() => {
                let default_word = jaxe_core::i18n::text("menu.value.default");
                let ours_label = match self.def.target {
                    Target::Upscaler | Target::FrameGenerator => {
                        jaxe_core::i18n::text("menu.default.dlss_or_fsr").to_owned()
                    }
                    Target::FrameGen
                    | Target::Ultrawide
                    | Target::Borderless
                    | Target::AntiLag
                    | Target::FsrVersion
                    | Target::RainFix
                    | Target::InterfaceColour => {
                        jaxe_core::i18n::text("menu.default.as_launched").to_owned()
                    }
                    _ => display_choice(self.def.target, ours),
                };
                format!("{default_word} ({ours_label})")
            }
            None => {
                let title_word = jaxe_core::i18n::text("menu.value.title");
                match self.title {
                    Some(v) => format!("{title_word} ({})", self.number(v)),
                    None => title_word.to_owned(),
                }
            }
        }
    }

    /// A number as its choice's text if one has it.
    fn number(&self, v: f64) -> String {
        if let Some(c) = self.def.choices.iter().find(|c| (c.value - v).abs() < 1e-4) {
            return c.text.to_owned();
        }
        if let Target::OutputSize { .. } = self.def.target {
            let (w, h) = size_of(v);
            return format!("{w}x{h}");
        }
        let t = format!("{v:.3}");
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

struct State {
    ultrawide_output: Option<(u32, u32)>,
    path: PathBuf,
    file: file::File,
    opts: Vec<Opt>,
    menu: menu::Menu,
    /// The title's settings manager as the hooks found it, and whether its
    /// update is hooked (changes at once).
    manager: Option<&'static SettingsManager>,
    live: bool,
    /// The title's first apply was seen.
    applied: bool,
    /// Last override written to the block. The menu may have an unapplied edit.
    applied_lod: Option<f32>,
}

/// Object distance to restore if world initialization resets the applied value.
pub fn applied_object_distance() -> Option<f32> {
    state().as_ref()?.applied_lod
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// A change waits for the manager's update: the one thing the update's
/// hook reads while none does.
static QUEUED: AtomicBool = AtomicBool::new(false);
/// Whether the F10 settings menu overlay is currently open.
static MENU_OPEN: AtomicBool = AtomicBool::new(false);

/// Whether the F10 settings menu overlay is open.
pub fn menu_open() -> bool {
    MENU_OPEN.load(Ordering::Relaxed)
}

pub(super) fn set_menu_open(open: bool) {
    MENU_OPEN.store(open, Ordering::Relaxed);
}

// Live F10 override for the free-roam rain fix (ported from skuza-oss/vodka, GPL-3.0-or-later).
// The menu writes only the choice; the title's weather thread owns all game memory writes.
static RAIN_FIX: AtomicU8 = AtomicU8::new(0);
static RAIN_HOOK: AtomicBool = AtomicBool::new(false);

/// `None` follows the launcher's `JAXE_RAIN_FIX`, so the launcher never locks F10.
pub fn rain_fix() -> Option<bool> {
    match RAIN_FIX.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Called once during startup, after the weather update hook for Rain Fix is ready.
pub fn set_rain_hook_available() {
    RAIN_HOOK.store(true, Ordering::Relaxed);
}

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The choice of `s` whose text is `value` (any case) or whose number it
/// is; `Some(None)` for `default`, `None` if it is neither.
fn parse(s: &Setting, value: &str) -> Option<Pick> {
    if value.eq_ignore_ascii_case("default") {
        return Some(None);
    }
    let value = match (s.target, value) {
        (Target::FOG_RESOLUTION, "37.5%" | "37.5") => "off",
        (Target::FOG_RESOLUTION, "50%" | "50") => "on",
        _ => value,
    };
    if let Some(i) = s
        .choices
        .iter()
        .position(|c| c.text.eq_ignore_ascii_case(value))
    {
        return Some(Some(i));
    }
    let n = value.parse::<f64>().ok()?;
    s.choices
        .iter()
        .position(|c| (c.value - n).abs() < 1e-4)
        .map(Some)
}

/// The monitor's own size, when `JAXE_MATCH_MONITOR` asks for it: the display's current
/// mode's pixel size.
fn monitor_size() -> Option<(u32, u32)> {
    static SIZE: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| {
        if !std::env::var("JAXE_MATCH_MONITOR").is_ok_and(|v| !matches!(v.trim(), "" | "0")) {
            return None;
        }
        use windows_sys::Win32::Graphics::Gdi::{
            DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
        };
        // SAFETY: a plain query into a zeroed record of its own size.
        let (w, h) = unsafe {
            let mut mode: DEVMODEW = std::mem::zeroed();
            mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            if EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) == 0 {
                return None;
            }
            (mode.dmPelsWidth, mode.dmPelsHeight)
        };
        let size = (1280..3840).contains(&w).then_some((w, h));
        tracing::info!(
            ?size,
            width = w,
            height = h,
            "settings: JAXE_MATCH_MONITOR asks for the monitor's size"
        );
        size
    })
}

/// The environment's value for `s`, if a variable fixes it.
///
/// The second item is whether the value came out of the variable itself:
/// a render size derived from the monitor is only a default, which a pick
/// in the settings file wins over (see [`load`]).
fn env(s: &Setting) -> Option<(String, f64, bool)> {
    let var = s.env?;
    let mut fixed = true;
    let text = if matches!(s.target, Target::UpscalerScale) {
        // The render size stays what the default makes of a 4K output (1920 wide) while the
        // output is the monitor's: the same picture as the reference build at fewer pixels.
        // Only where the file asks for no render size of its own: fixed here, the derived
        // size won over every `upscaler_mode` line, so the launcher's upscale quality (and
        // F10's render resolution) did nothing -- 0.7500 at a 2560-wide monitor.
        std::env::var(var).ok().or_else(|| {
            fixed = false;
            let explicit = ["JAXE_NATIVE_OUTPUT", "JAXE_NATIVE_SIZE", "JAXE_RESOLUTION"]
                .into_iter()
                .any(|name| std::env::var_os(name).is_some());
            monitor_size()
                .filter(|_| !explicit)
                .map(|(w, _)| format!("{:.4}", 1920.0 / f64::from(w)))
        })?
    } else {
        std::env::var(var).ok()?
    };
    let value = match s.target {
        Target::UpscalerScale => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| (0.33..=1.0).contains(v)),
        Target::Field { .. } => text
            .trim()
            .parse::<u32>()
            .ok()
            // 0 only for the frame-rate cap (no cap).
            .filter(|&r| (1..=1000).contains(&r) || (r == 0 && var == "JAXE_FRAME_RATE"))
            .map(f64::from),
        // One of the option's own values, by its text, or its number; off
        // also leaves the title's upscaler unhooked
        // (`jaxe_gpu::dlss::wanted`).
        Target::Upscaler | Target::FrameGenerator => match text.trim() {
            "0" if s.target == Target::Upscaler => Some(0.0),
            "1" => Some(1.0),
            "2" => Some(2.0),
            t => s
                .choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(t))
                .map(|c| c.value),
        },
        // A strength from 0 to 1, or off.
        Target::LensFlareIntensity | Target::Sharpening => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)),
        },
        Target::Borderless => match text.trim() {
            "0" => Some(0.0),
            "1" => Some(1.0),
            t => s
                .choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(t))
                .map(|c| c.value),
        },
        Target::Exposure => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (-2.0..=2.0).contains(v)),
        },
        Target::FovScale => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| (0.8..=2.0).contains(v)),
        // One of the option's own values, by its text.
        Target::FootFov | Target::VehicleFov | Target::FirstPersonFov
        | Target::VehicleHeight | Target::FollowDelay | Target::Reflex => s
            .choices
            .iter()
            .find(|c| c.text.eq_ignore_ascii_case(text.trim()))
            .map(|c| c.value),
        // The same, or the variable's numbers: 0 none, 1 or 2 one picture
        // to each frame, 3 two, 4 three.
        Target::FrameGeneration => match text.trim() {
            "0" => Some(0.0),
            "1" | "2" => Some(1.0),
            "3" => Some(2.0),
            "4" => Some(3.0),
            t => s
                .choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(t))
                .map(|c| c.value),
        },
        // One of the option's own values, by its text.
        Target::FsrVersion
        | Target::FrameGen
        | Target::Ultrawide
        | Target::AntiLag
        | Target::DualSense
        | Target::ScreenLighting
        | Target::InterfaceColour => s
            .choices
            .iter()
            .find(|c| c.text.eq_ignore_ascii_case(text.trim()))
            .map(|c| c.value),
        // One of the title's sizes, by its text (`2560x1440`).
        Target::OutputSize { .. } => s
            .choices
            .iter()
            .find(|c| c.text.eq_ignore_ascii_case(text.trim()))
            .map(|c| c.value),
        // The levels down, 0 to 2 (0 or 1 for a switch), or one of the
        // option's own values.
        Target::TextureDetail
        | Target::FirstPerson
        | Target::FullSizeReflections
        | Target::FullSizeGlass
        | Target::FullSizeWater => match text.trim() {
            "0" => Some(0.0),
            "1" => Some(1.0),
            "2" if s.target == Target::TextureDetail => Some(2.0),
            t => s
                .choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(t))
                .map(|c| c.value),
        },
        Target::RainFix => None,
        Target::Language => {
            let trimmed = text.trim();
            if trimmed.eq_ignore_ascii_case("auto") || trimmed.eq_ignore_ascii_case("system") {
                Some(-1.0)
            } else {
                jaxe_core::i18n::language_tag(trimmed)
                    .and_then(|tag| s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(tag)))
                    .map(|c| c.value)
            }
        }
    };
    match value {
        Some(v) => Some((text.trim().to_owned(), v, fixed)),
        None => {
            tracing::warn!("settings: {var}={text} is not a value this option takes, not used");
            None
        }
    }
}

/// Gives the layer the value of one of its own options that takes effect
/// while the title runs (`None`: its default); nothing for the others.
fn ours(target: Target, value: Option<f64>) {
    use jaxe_gpu::reflex::{self, Mode};
    match target {
        Target::Reflex => reflex::set(match value {
            Some(0.0) => Mode::Off,
            Some(2.0) => Mode::Boost,
            _ => Mode::On,
        }),
        Target::FrameGeneration => {
            jaxe_gpu::dlssfg::ask(value.unwrap_or(0.0) as u32);
        }
        Target::Upscaler => jaxe_gpu::dlss::ask_upscaler(value.map(|v| v as u32)),
        Target::UpscalerScale => jaxe_gpu::dlss::ask_scale(value.unwrap_or(0.5)),
        Target::LensFlareIntensity => {
            crate::screenfx::set_flare_strength(value.unwrap_or(crate::screenfx::DEFAULT_FLARE));
        }
        Target::Sharpening => jaxe_gpu::sharpen::ask(value.unwrap_or(0.0)),
        Target::Exposure => jaxe_gpu::planes::ask_exposure(value.unwrap_or(0.0)),
        Target::FovScale => crate::fov::ask(value),
        Target::FootFov | Target::VehicleFov | Target::FirstPersonFov | Target::VehicleHeight => {
            crate::fov::set_override(target, value)
        }
        Target::FollowDelay => crate::mousehook::set_follow_delay(value),
        Target::Borderless => jaxe_gpu::ask_borderless(value.map(|v| v >= 0.5)),
        Target::FrameGenerator => jaxe_gpu::dlssfg::ask_generator(value.map(|v| v as u32)),
        // Its digits as the value: 31 asks for 3.1, 41 for 4.1; the default leaves JAXE_FSR_VERSION's or the newest.
        // off: the title's own upscaler; 3.1 or 4.1: FSR at that version; the default: the upscaler the start asked
        // for (the hidden `upscaler` option above, the launcher's), and FSR's version as JAXE_FSR_VERSION says.
        Target::FsrVersion => {
            static STARTED_WITH: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
            let started_with = *STARTED_WITH.get_or_init(jaxe_gpu::dlss::asked_upscaler_now);
            match value.map(|v| v.round() as u32) {
                Some(0) => {
                    jaxe_gpu::fsr::ask_version(None);
                    jaxe_gpu::dlss::ask_upscaler(Some(jaxe_gpu::dlss::OWN));
                }
                Some(v) => {
                    jaxe_gpu::fsr::ask_version(Some(&format!("{}.{}", v / 10, v % 10)));
                    jaxe_gpu::dlss::ask_upscaler(Some(jaxe_gpu::dlss::FSR));
                }
                None => {
                    jaxe_gpu::fsr::ask_version(None);
                    jaxe_gpu::dlss::ask_upscaler(started_with);
                }
            }
        }
        // The default leaves frame generation as the launcher started it (its own switches).
        Target::FrameGen => {
            if let Some(v) = value {
                jaxe_gpu::dlssfg::ask_line(v.round() as u32);
            }
        }
        // The launcher gives the mod its size at the next start (from the file).
        Target::Ultrawide | Target::ScreenLighting => {}
        Target::AntiLag => jaxe_gpu::antilag::ask(value.map(|v| v >= 0.5)),
        Target::InterfaceColour => jaxe_gpu::overlay::ask_colour(value.map(|v| v.round().clamp(0.0, 8.0) as u8)),
        // The frame-rate cap: the title's field, and the layer's own cap beside it (`jaxe_gpu::frame`), which holds the
        // rates the title rounds to a whole fraction of the display (40, 45, 70, 75).
        Target::Field {
            at: FRAME_RATE_AT, ..
        } => jaxe_gpu::frame::ask_cap(value.map(|v| v.round() as u32)),
        Target::TextureDetail => jaxe_gpu::cardmem::ask_texture_drop(value.unwrap_or(0.0) as u32),
        Target::FirstPerson => crate::firstperson::set(value == Some(1.0)),
        Target::FullSizeReflections => crate::reflections::set(value.map(|v| v >= 0.5)),
        Target::FullSizeGlass => crate::reflections::set_glass(value == Some(1.0)),
        Target::FullSizeWater => crate::reflections::set_water(value == Some(1.0)),
        Target::RainFix => {
            RAIN_FIX.store(value.map_or(0, |v| if v == 0.0 { 1 } else { 2 }), Ordering::Relaxed)
        }
        Target::DualSense => {
            crate::modules::gameinput::set_dualsense_effects(value.is_none_or(|v| v >= 0.5))
        }
        Target::Language => {
            const LANG_TAGS: [&str; 7] = ["en", "de", "fr", "pl", "tr", "zh-CN", "zh-TW"];
            let tag = match value {
                Some(v) if v >= 0.0 => LANG_TAGS.get(v as usize).copied(),
                _ => None,
            };
            jaxe_core::i18n::set_language(tag);
        }
        Target::Field { .. } | Target::OutputSize { .. } => {}
    }
}

/// Where the frame-rate cap lies in the title's settings block (`video.frameRateLimit`, the `frame_rate` option).
const FRAME_RATE_AT: usize = 0x660;

fn display_choice(target: Target, text: &str) -> String {
    if target == Target::LensFlareIntensity {
        if let Ok(v) = text.parse::<f64>() {
            return format!("{:.0}%", v * 100.0);
        }
    }
    if target == Target::Language {
        return jaxe_core::i18n::language_name(text)
            .unwrap_or(text)
            .to_owned();
    }
    // The launcher's theme names, as it writes them (Sunset, Purple...).
    if target == Target::InterfaceColour {
        let mut c = text.chars();
        return c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
    }
    // Products' names, as they are written; the frame-rate cap's 0, none.
    match (target, text) {
        (
            Target::Field {
                at: FRAME_RATE_AT, ..
            },
            "0",
        ) => return jaxe_core::i18n::text("menu.choice.uncapped").to_owned(),
        (Target::FOG_RESOLUTION, "off") => return "37.5%".to_owned(),
        (Target::FOG_RESOLUTION, "on") => return "50%".to_owned(),
        (Target::FsrVersion, version @ ("3.1" | "4.1")) => return format!("FSR {version}"),
        (Target::FrameGen, "xess 2x") => return "XeSS 2x".to_owned(),
        (Target::FrameGen, "fsr 3.1 2x") => return "FSR 3.1 2x".to_owned(),
        _ => {}
    }
    let key = match text {
        "off" => Some("menu.choice.off"),
        "on" => Some("menu.choice.on"),
        "low" => Some("menu.choice.low"),
        "medium" => Some("menu.choice.medium"),
        "high" => Some("menu.choice.high"),
        "ultra" => Some("menu.choice.ultra"),
        "quality" => Some("menu.choice.quality"),
        "balanced" => Some("menu.choice.balanced"),
        "performance" => Some("menu.choice.performance"),
        "ultra performance" => Some("menu.choice.ultra_performance"),
        "native" => Some("menu.choice.native"),
        "windowed" => Some("menu.choice.windowed"),
        "borderless" => Some("menu.choice.borderless"),
        "fullscreen" => Some("menu.choice.fullscreen"),
        "ultra quality" => Some("menu.choice.ultra_quality"),
        "boost" => Some("menu.choice.boost"),
        "full" => Some("menu.choice.full"),
        "1 level down" => Some("menu.choice.1_level_down"),
        "2 levels down" => Some("menu.choice.2_levels_down"),
        "auto" => Some("menu.choice.auto"),
        _ => None,
    };
    key.map_or_else(|| text.to_owned(), |k| jaxe_core::i18n::text(k).to_owned())
}

/// How one of the layer's own options stands, where it can say: a line
/// for the menu, empty with nothing to say.
fn ours_status(target: Target) -> String {
    match target {
        Target::Reflex => jaxe_gpu::reflex::status(),
        Target::FrameGeneration => jaxe_gpu::dlssfg::status(),
        Target::Upscaler => jaxe_gpu::dlss::status(),
        // The render size and the output size of the last upscale, then how the upscaler stands.
        Target::UpscalerScale => {
            let [rw, rh, ow, oh] = jaxe_gpu::dlss::sizes();
            let status = jaxe_gpu::dlss::status();
            if rw > 0 && ow > 0 {
                let sizes = jaxe_core::i18n::format("status.render_size", &[&rw, &rh, &ow, &oh]);
                if status.is_empty() {
                    sizes
                } else {
                    format!("{sizes}  {status}")
                }
            } else {
                status
            }
        }
        Target::LensFlareIntensity => crate::screenfx::flare_status(),
        Target::Sharpening => jaxe_gpu::sharpen::status(),
        Target::Exposure => jaxe_gpu::planes::exposure_status(),
        Target::FovScale => crate::fov::status(),
        Target::FootFov | Target::VehicleFov | Target::FirstPersonFov
        | Target::VehicleHeight | Target::FollowDelay => String::new(),
        Target::Borderless => jaxe_gpu::borderless_status(),
        Target::FrameGenerator => jaxe_gpu::dlssfg::status(),
        Target::FsrVersion => jaxe_gpu::dlss::status(),
        Target::FrameGen => jaxe_gpu::dlssfg::line_status(),
        Target::Ultrawide | Target::ScreenLighting | Target::InterfaceColour => String::new(),
        Target::AntiLag if jaxe_gpu::antilag::driver_disable_failed() => {
            jaxe_core::i18n::text("status.antilag_refused").to_owned()
        }
        Target::AntiLag if jaxe_gpu::antilag::guard_tripped() => {
            jaxe_core::i18n::text("status.antilag_guard").to_owned()
        }
        Target::AntiLag => match jaxe_gpu::antilag::state() {
            (true, true, _) => jaxe_core::i18n::text("status.antilag_on").to_owned(),
            (true, false, _) => jaxe_core::i18n::text("status.antilag_missing").to_owned(),
            _ => String::new(),
        },
        Target::TextureDetail => jaxe_gpu::cardmem::texture_drop_status(),
        Target::FullSizeReflections => crate::reflections::status(),
        Target::FullSizeGlass | Target::FullSizeWater => crate::reflections::layer_status(target),
        Target::RainFix if !RAIN_HOOK.load(Ordering::Relaxed) => {
            jaxe_core::i18n::text("status.rain_fix_unavailable").to_owned()
        }
        Target::RainFix => String::new(),
        Target::DualSense => crate::modules::gameinput::dualsense_status(),
        Target::Language
        | Target::FirstPerson
        | Target::Field { .. }
        | Target::OutputSize { .. } => String::new(),
    }
}

/// Writes the file's text, through a new file put in its place.
/// The launcher reads the file while the game runs (when its window comes back): a moment's lock by it, or by an
/// antivirus scan, is waited out (a few tries 50 ms apart) rather than losing the change.
fn save(path: &Path, text: &str) -> std::io::Result<()> {
    let new = path.with_extension("ini.new");
    let mut tries = 0;
    loop {
        let done = std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, path));
        tries += 1;
        match done {
            Ok(()) => return Ok(()),
            Err(e) if tries >= 5 => return Err(e),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
}

/// Reads the settings file at `path`, writing it with its defaults first
/// if there is none, and says in the log what it changes. Call before the
/// title runs.
/// Leaves the output size to the title for this run (the settings file's resolution and `JAXE_RESOLUTION` not put in):
/// under the community ultrawide mod, which sizes the picture and its UI itself. A size other than the title's own
/// 3840x2160 there made the title assert at System Init (measured: 1920x1080 crashed every time, 3840x2160 ran).
pub fn leave_output_size_to_title(why: &str) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    for o in s.opts.iter_mut().filter(|o| matches!(o.def.target, Target::OutputSize { .. })) {
        if o.running.is_some() || o.env.is_some() {
            o.running = None;
            o.env = None;
            println!("resolution     the title's own output size this run ({why})");
            tracing::info!(why, "settings: the output size left to the title");
        }
    }
}

/// Record the successfully patched size separately from the next launch's choices.
pub fn set_ultrawide_output(size: (u32, u32)) {
    if let Some(s) = state().as_mut() {
        s.ultrawide_output = Some(size);
    }
}

// Keep legacy files and the F10 selector in sync. The title accepts only its
// stock size table. A wide choice must never become an ordinary output write,
// even when the native patch is unavailable or the launcher explicitly says off.
fn resolve_output(opts: &mut [Opt]) {
    let Some(wide) = opts.iter().position(|o| o.def.target == Target::Ultrawide) else { return };
    let Some(out) = opts.iter().position(|o| matches!(o.def.target, Target::OutputSize { .. })) else { return };
    let mode = opts[wide].def;
    let size = opts[out].def;
    let wide_pick = |text: &str| mode.choices.iter().position(|c| c.text.eq_ignore_ascii_case(text) && c.text != "off");
    let file = opts[out].wanted.and_then(|i| wide_pick(size.choices[i].text));
    if file.is_some() {
        opts[out].running = None;
    }
    let fixed = opts[out].env.as_ref().and_then(|(text, _, _)| wide_pick(text.trim()));
    if fixed.is_some() {
        opts[out].env = None;
    }
    if let Some(i) = fixed.or(file) {
        opts[wide].running = Some(i);
        opts[wide].wanted = Some(i);
    }
    if let Some(i) = opts[wide].wanted {
        let text = mode.choices[i].text;
        if let Some(j) = size.choices.iter().position(|c| c.text == text) {
            opts[out].wanted = Some(j);
        }
    }
}

/// The ultrawide output this run asks for: `JAXE_ULTRAWIDE` (`off`, `auto` or `WxH`), else the settings file's
/// `ultrawide` line (F10's, or the launcher's). `None`: off; `Some(None)`: the monitor's own size; `Some(Some(size))`.
/// jaxe sizes the output itself with it (`jaxe-ultrawide`, in `apps/jaxe`'s run), or the community mod when the
/// launcher still gives its dll (`JAXE_ULTRAWIDE_DLL`).
pub fn ultrawide_requested() -> Option<Option<(u32, u32)>> {
    let text = match std::env::var("JAXE_ULTRAWIDE") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => {
            let guard = state();
            let o = guard.as_ref()?.opts.iter().find(|o| matches!(o.def.target, Target::Ultrawide))?;
            o.def.choices[o.running.or(o.wanted)?].text.to_owned()
        }
    };
    let text = text.trim().to_ascii_lowercase();
    match text.as_str() {
        "off" | "0" | "default" => None,
        "auto" | "1" | "on" => Some(None),
        _ => {
            let (w, h) = text.split_once('x')?;
            Some(Some((w.trim().parse().ok().filter(|w| (640..=7680).contains(w))?, h.trim().parse().ok().filter(|h| (360..=4320).contains(h))?)))
        }
    }
}

/// Whether this run's output is the ultrawide's: the community mod's dll is given, or [`ultrawide_requested`].
pub fn ultrawide_on() -> bool {
    std::env::var_os("JAXE_ULTRAWIDE_DLL").is_some_and(|p| !p.is_empty()) || ultrawide_requested().is_some()
}

/// Returns the explicitly requested output resolution `(width, height)` from
/// `JAXE_RESOLUTION` or `settings.ini`, or `None` when left at default.
pub fn requested_resolution() -> Option<(u32, u32)> {
    let guard = state();
    let s = guard.as_ref()?;
    for o in &s.opts {
        if matches!(o.def.target, Target::OutputSize { .. }) {
            let val = o
                .env
                .as_ref()
                .map(|(_, v, _)| *v)
                .or_else(|| o.running.map(|i| o.def.choices[i].value));
            if let Some(v) = val {
                return Some(size_of(v));
            }
        }
    }
    None
}

/// Read the same running choice that writes the boolean at 0x5e8. The
/// percentages are layer settings and never go into the title as raw bytes.
pub fn fine_fog_grid() -> Option<u32> {
    let guard = state();
    let pick = guard
        .as_ref()?
        .opts
        .iter()
        .find(|o| o.def.target == Target::FOG_RESOLUTION)?;
    match pick.written()? as u32 {
        percent @ (75 | 100) => Some(percent),
        _ => None,
    }
}

// Direct launches can read an Ultra pick that F10 saved after the launcher
// last wrote the master switch. Resolve the pair before installing any hooks.
fn reflection_startup(opts: &mut [Opt]) {
    if opts.iter().any(|o| {
        o.def.key == "reflection_quality"
            && o.wanted.is_some_and(|i| o.def.choices[i].text == "ultra")
    }) && let Some(master) = opts
        .iter_mut()
        .find(|o| o.def.target == Target::FullSizeReflections)
    {
        master.wanted = parse(master.def, "on").unwrap();
    }
}

// Only the High GI preset has the requested layer sizes. Leave the saved GI
// choice alone so switching reflections back restores it on the next launch.
fn reflection_gi(opts: &mut [Opt], active: bool) {
    if active
        && let Some(gi) = opts
            .iter_mut()
            .find(|o| o.def.key == "global_illumination_quality")
    {
        gi.running = parse(gi.def, "high").unwrap();
        gi.fixed_by_reflections = true;
    }
}

// These fields have no launcher Detail control. Use the enhanced Pro defaults
// only for this session so F10 choices win and other profiles stay unchanged.
fn pro_detail_default(def: &Setting) -> Option<f64> {
    let pick = match def.key {
        "ped_max_texture_quality" | "ped_prop_max_texture_quality" => "ultra",
        "weapon_max_texture_quality" => "high",
        "vrs_enabled" => "off",
        _ => return None,
    };
    let index = parse(def, pick).flatten()?;
    Some(def.choices[index].value)
}

pub fn load(path: PathBuf) {
    let external = std::env::var_os("JAXE_ULTRAWIDE_DLL").is_some_and(|p| !p.is_empty());
    load_for_output(path, external);
}

/// At startup use the actual loader result so a stale DLL path cannot
/// suppress the ordinary display mode when no ultrawide output is active.
pub fn load_for_output(path: PathBuf, external_ultrawide: bool) {
    activity::start(&path);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let text = file::default_text();
            match save(&path, &text) {
                Ok(()) => println!(
                    "settings       {} written with its defaults",
                    path.display()
                ),
                Err(e) => tracing::warn!(
                    "settings: {} not written ({e}), the defaults are used",
                    path.display()
                ),
            }
            text
        }
        Err(e) => {
            tracing::warn!(
                "settings: {} not read ({e}), the defaults are used",
                path.display()
            );
            String::new()
        }
    };
    let mut file = file::File::parse(&text);
    let mut opts: Vec<Opt> = SETTINGS
        .iter()
        .map(|def| Opt {
            def,
            wanted: None,
            running: None,
            fixed_by_reflections: false,
            queued: None,
            title: None,
            env: env(def),
        })
        .collect();
    for line in file.strays() {
        tracing::warn!(
            "settings: {} line {line}: not a `key = value` line, ignored",
            path.display()
        );
    }
    for e in file.entries() {
        let Some(o) = opts.iter_mut().find(|o| o.def.key == e.key) else {
            tracing::warn!(
                "settings: {} line {}: unknown key `{}`, ignored",
                path.display(),
                e.line,
                e.key
            );
            continue;
        };
        match parse(o.def, e.value) {
            Some(pick) => o.wanted = pick,
            None => tracing::warn!(
                "settings: {} line {}: `{}` is not a value of {} ({}), ignored",
                path.display(),
                e.line,
                e.value,
                e.key,
                file::values(o.def)
            ),
        }
    }
    // Resolve the restart-only choice before applying options that may open the GPU.
    if let Some(o) = opts.iter().find(|o| o.def.target == Target::ScreenLighting)
        && let Some(i) = o.wanted
    {
        jaxe_gpu::frame_work::select_screen_lighting(o.def.choices[i].text);
    }
    reflection_startup(&mut opts);
    launcher_colour::settle(&path, &mut file, &mut opts);
    // F10 > Pad keeps its choices in pad.ini beside this file; nothing read it back, so vibration, layout, dead zone
    // and binds were back at the defaults every start (Fluxer 12-18).
    crate::modules::gameinput::padcfg::load(&path);
    for o in &mut opts {
        // A value the environment only suggests (the monitor's render size)
        // gives way to the file's pick; one a variable fixes stays.
        if o.wanted.is_some() && o.env.as_ref().is_some_and(|e| !e.2) {
            o.env = None;
        }
        o.running = o.wanted;
        if o.def.target == Target::FirstPerson {
            crate::firstperson::start(o.written() == Some(1.0));
        } else if o.def.target != Target::Language || o.written().is_some() {
            ours(o.def.target, o.written());
        }
    }
    resolve_output(&mut opts);
    let set: Vec<String> = opts
        .iter()
        .filter(|o| o.wanted.is_some())
        .map(|o| format!("{}={}", o.def.key, o.text(o.wanted)))
        .collect();
    let fixed: Vec<String> = opts
        .iter()
        .filter_map(|o| {
            o.env
                .as_ref()
                .map(|(t, _, _)| format!("{}={t} ({})", o.def.key, o.def.env.unwrap_or_default()))
        })
        .collect();
    println!(
        "settings       {}: {}{}",
        path.display(),
        if set.is_empty() {
            "every option at default (the title's own values)".to_owned()
        } else {
            format!(
                "{} of {} options set: {}",
                set.len(),
                opts.len(),
                set.join(", ")
            )
        },
        if fixed.is_empty() {
            String::new()
        } else {
            format!("; fixed by the environment: {}", fixed.join(", "))
        }
    );
    for o in opts
        .iter()
        .filter(|o| matches!(o.def.target, Target::OutputSize { .. }))
    {
        let given = match (&o.env, o.running) {
            (Some((_, v, _)), _) => format!("{} from {}", o.number(*v), o.def.env.unwrap_or_default()),
            (None, Some(i)) => format!("{} from {}", o.def.choices[i].text, path.display()),
            (None, None) => "the title's own, its saved setting".to_owned(),
        };
        println!("resolution     the title's output size this run: {given}");
    }
    menu::load_hud(&path);
    *state() = Some(State {
        ultrawide_output: None,
        path,
        file,
        opts,
        menu: menu::Menu::default(),
        manager: None,
        live: false,
        applied: false,
        applied_lod: None,
    });
    // The size the file asks for (F10's or the launcher's, which no longer passes JAXE_RESOLUTION) is the display's
    // mode the title is told, as the switch's was; not under the ultrawide output, which sizes the output itself.
    if !external_ultrawide && ultrawide_requested().is_none()
        && let Some((width, height)) = requested_resolution()
    {
        jaxe_gpu::dxgi::ask_display_size(width, height);
    }
}

/// The title's settings manager is hooked: its apply always, its update's
/// condition if `live` (else every change waits for the next start).
pub fn hooked(manager: &'static SettingsManager, live: bool) {
    if let Some(s) = state().as_mut() {
        s.manager = Some(manager);
        s.live = live;
    }
    #[cfg(feature = "diagnostics")]
    if live {
        let _ = count::TABLE.set(manager);
        jaxe_gpu::on_report(count::report);
    }
}

/// Diagnostics: what the hooks of the manager's update and of its condition
/// saw since the last report, so a run's log says whether a change made in
/// the menu was given, held by a flag of the manager ([`asking`] gives
/// nothing while either is set), and committed by an update.
#[cfg(feature = "diagnostics")]
mod count {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use jaxe_game::hooks::SettingsManager;

    /// The manager's offsets, read at every entry without the state's lock.
    pub(super) static TABLE: OnceLock<&'static SettingsManager> = OnceLock::new();
    /// Updates entered, and times the update's condition was asked.
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static ASKED: AtomicU64 = AtomicU64::new(0);
    /// Of them, with the pending flag set and with the restart flag set at
    /// entry, whether or not a change of ours waited.
    static PENDING: AtomicU64 = AtomicU64::new(0);
    static RESTART: AtomicU64 = AtomicU64::new(0);
    /// Of them, with a change of ours waiting, and of those held by a flag.
    static WAITING: AtomicU64 = AtomicU64::new(0);
    static HELD: AtomicU64 = AtomicU64::new(0);
    /// Sets of ours given, and of those the title took as no change.
    static GIVEN: AtomicU64 = AtomicU64::new(0);
    static UNCHANGED: AtomicU64 = AtomicU64::new(0);

    /// At the update's entry.
    ///
    /// # Safety
    /// As [`super::updating`].
    pub(super) unsafe fn entered(manager: usize) {
        CALLS.fetch_add(1, Relaxed);
        let Some(m) = TABLE.get() else { return };
        // SAFETY: the manager's flag bytes (the caller; offsets of the table).
        let (pending, restart) = unsafe {
            (
                ((manager + m.pending_flag_at) as *const u8).read() != 0,
                ((manager + m.restart_flag_at) as *const u8).read() != 0,
            )
        };
        PENDING.fetch_add(u64::from(pending), Relaxed);
        RESTART.fetch_add(u64::from(restart), Relaxed);
    }

    pub(super) fn asked() {
        ASKED.fetch_add(1, Relaxed);
    }

    pub(super) fn waiting() {
        WAITING.fetch_add(1, Relaxed);
    }

    pub(super) fn held() {
        HELD.fetch_add(1, Relaxed);
    }

    pub(super) fn given(changed: bool) {
        GIVEN.fetch_add(1, Relaxed);
        UNCHANGED.fetch_add(u64::from(!changed), Relaxed);
    }

    /// The report's line: when the update ran or a change of ours waits.
    pub(super) fn report() {
        let take = |c: &AtomicU64| c.swap(0, Relaxed);
        let (calls, asked) = (take(&CALLS), take(&ASKED));
        let (pending, restart) = (take(&PENDING), take(&RESTART));
        let (waiting, held) = (take(&WAITING), take(&HELD));
        let (given, unchanged) = (take(&GIVEN), take(&UNCHANGED));
        let queued = super::QUEUED.load(Relaxed);
        if calls == 0 && given == 0 && !queued {
            return;
        }
        tracing::debug!(
            "settings manager's update since the last report: {calls} calls, at entry the pending flag set in \
             {pending} and the restart flag in {restart}; its condition asked {asked} times, {waiting} with a \
             change of ours waiting, {held} of them held by a flag; {given} sets given ({unchanged} taken as no \
             change); a change of ours waiting now: {}",
            if queued { "yes" } else { "no" }
        );
    }
}

/// Reads a field of a settings block.
///
/// # Safety
/// `block` must be a settings block of [`BLOCK_SIZE`] bytes.
unsafe fn read(block: *const u8, at: usize, kind: Kind) -> f64 {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => f64::from(p.read()),
            Kind::U32 => f64::from(p.cast::<u32>().read_unaligned()),
            Kind::I32 => f64::from(p.cast::<i32>().read_unaligned()),
            Kind::F32 => f64::from(p.cast::<f32>().read_unaligned()),
        }
    }
}

/// Writes a field of a settings block.
///
/// # Safety
/// As [`read`], and the block writable.
unsafe fn write(block: *mut u8, at: usize, kind: Kind, v: f64) {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => p.write(u8::from(v != 0.0)),
            Kind::U32 => p.cast::<u32>().write_unaligned(v as u32),
            Kind::I32 => p.cast::<i32>().write_unaligned(v as i32),
            Kind::F32 => p.cast::<f32>().write_unaligned(v as f32),
        }
    }
}

/// The value an option has in a settings block; `None` for one of the
/// layer's own options.
///
/// # Safety
/// As [`read`].
unsafe fn get(block: *const u8, target: Target) -> Option<f64> {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => Some(read(block, at, kind)),
            Target::OutputSize {
                width_at,
                height_at,
            } => Some(size(
                read(block, width_at, Kind::U32) as u32,
                read(block, height_at, Kind::U32) as u32,
            )),
            Target::UpscalerScale
            | Target::Reflex
            | Target::Upscaler
            | Target::LensFlareIntensity
            | Target::Sharpening
            | Target::Exposure
            | Target::FootFov
            | Target::VehicleFov
            | Target::FirstPersonFov
            | Target::VehicleHeight
            | Target::FollowDelay
            | Target::FovScale
            | Target::Borderless
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::FsrVersion
            | Target::FrameGen
            | Target::Ultrawide
            | Target::AntiLag
            | Target::InterfaceColour
            | Target::TextureDetail
            | Target::FirstPerson
            | Target::DualSense
            | Target::FullSizeReflections
            | Target::FullSizeGlass
            | Target::FullSizeWater
            | Target::ScreenLighting
            | Target::RainFix
            | Target::Language => None,
        }
    }
}

/// Puts an option's value into a settings block; nothing for one of the
/// layer's own options.
///
/// # Safety
/// As [`write`].
unsafe fn put(block: *mut u8, target: Target, v: f64) {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => write(block, at, kind, v),
            Target::OutputSize {
                width_at,
                height_at,
            } => {
                let (w, h) = size_of(v);
                write(block, width_at, Kind::U32, f64::from(w));
                write(block, height_at, Kind::U32, f64::from(h));
                // When rendering below 4K (e.g. 2560x1440 or 1920x1080 on Series X), enable
                // the title's legacy 4K UI layout flag (+0x638) and size (+0x63C/+0x640) so
                // HUD/menus scale properly and match the patched UI memory pool (Issues #7, #14).
                if (w, h) != (3840, 2160) {
                    write(block, 0x638, Kind::Bool, 1.0);
                    write(block, 0x63C, Kind::U32, 3840.0);
                    write(block, 0x640, Kind::U32, 2160.0);
                }
            }
            Target::UpscalerScale
            | Target::Reflex
            | Target::Upscaler
            | Target::LensFlareIntensity
            | Target::Sharpening
            | Target::Exposure
            | Target::FootFov
            | Target::VehicleFov
            | Target::FirstPersonFov
            | Target::VehicleHeight
            | Target::FollowDelay
            | Target::FovScale
            | Target::Borderless
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::FsrVersion
            | Target::FrameGen
            | Target::Ultrawide
            | Target::AntiLag
            | Target::InterfaceColour
            | Target::TextureDetail
            | Target::FirstPerson
            | Target::DualSense
            | Target::FullSizeReflections
            | Target::FullSizeGlass
            | Target::FullSizeWater
            | Target::ScreenLighting
            | Target::RainFix
            | Target::Language => {}
        }
    }
}

/// At the entry of `frame_settings_mgr_apply(manager, block, flag)`: our
/// values into `block`, which the title is about to make current; the
/// title's own values read from it first where ours are not in it.
///
/// # Safety
/// `block` must be the title's settings block, [`BLOCK_SIZE`] bytes,
/// writable, and not read by another thread meanwhile.
pub unsafe fn applying(block: *mut u8) {
    use jaxe_game::settings::{PRESET_AT, PS5_PRO_PRESET};
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    // SAFETY: check the actual preset in the caller's block, including on reapply.
    let pro = unsafe { read(block, PRESET_AT, Kind::U32) } == f64::from(PS5_PRO_PRESET);
    let pro_detail = pro && std::env::var("JAXE_PRO_DETAIL").as_deref() == Ok("1");
    let first = !s.applied;
    if first {
        reflection_gi(&mut s.opts, crate::reflections::active());
    }
    s.applied = true;
    s.applied_lod = None;
    let trees = jaxe_core::config::driving().trees;
    // A longer object distance alone cannot keep an object whose projected
    // size is below the separate small-object threshold. Like the tree and
    // impostor choices, this is a fallback only. Explicit picks win below.
    let keep_small = trees && std::env::var("JAXE_TREE_VISIBILITY").as_deref() == Ok("1");
    let mut ours = Vec::new();
    for o in &mut s.opts {
        // SAFETY: the caller's block.
        let Some(was) = (unsafe { get(block, o.def.target) }) else {
            continue;
        };
        // Keep 1.5 recorded on subsequent applies so world initialization can
        // restore it. Preserve custom distances and explicit player settings.
        let fallback = match o.def.key {
            "tree_quality" | "imposter_quality" if trees && matches!(was, 0.0 | 1.0) => Some(2.0),
            "lod_scale" if trees && matches!(was, 1.0 | 1.5) => Some(1.5),
            "small_cull_threshold" if keep_small && matches!(was, 0.0 | 0.5 | 1.0 | 2.0 | 4.0) => {
                Some(0.0)
            }
            _ if pro_detail => pro_detail_default(o.def),
            _ => None,
        };
        match o.written().or(fallback) {
            None => o.title = Some(was),
            Some(v) => {
                if first {
                    o.title = Some(fallback.unwrap_or(was));
                }
                // SAFETY: as above, and writable (the caller).
                unsafe { put(block, o.def.target, v) };
                if o.def.key == "lod_scale" {
                    s.applied_lod = Some(v as f32);
                }
                if first {
                    ours.push(format!(
                        "{} {} (the title's {})",
                        o.def.key,
                        o.number(v),
                        o.number(was)
                    ));
                }
                if o.def.env == Some("JAXE_FRAME_RATE") && o.env.is_some() && was != v {
                    println!(
                        "frame rate     the title's settings held a cap of {was} frames a second: made {v} (JAXE_FRAME_RATE)"
                    );
                }
            }
        }
    }
    if first {
        if pro {
            let mut values = Vec::new();
            for o in &s.opts {
                if matches!(
                    o.def.key,
                    "bvh_quality"
                        | "global_illumination_quality"
                        | "rt_directional_shadows"
                        | "rt_local_shadows"
                        | "rt_lod_light_shadows"
                ) && let Some(v) = o.written().or(o.title)
                {
                    values.push(format!("{}={}", o.def.key, o.number(v)));
                }
            }
            println!("settings       PS5 Pro applied, {}", values.join(", "));
        }
        println!(
            "settings       the title's first settings apply: {}",
            if ours.is_empty() {
                "nothing of ours in it".to_owned()
            } else {
                format!("ours put in: {}", ours.join(", "))
            }
        );
    }
}

/// At the entry of `frame_settings_mgr_update(manager)`, in a diagnostics
/// build: counted.
///
/// # Safety
/// `manager` must be the title's settings manager.
#[cfg(feature = "diagnostics")]
pub unsafe fn updating(manager: usize) {
    // SAFETY: the caller's.
    unsafe { count::entered(manager) };
}

/// At the entry of `frame_settings_mgr_needs_update(manager)`: a change
/// waiting to take effect in this run goes to the manager's set in a copy
/// of its current block, unless the manager holds a pending or a
/// restart-pending block of its own (then at a later frame).
///
/// The place is the title's: the manager's update is a node of a job
/// graph the title begins every frame, and this function is the node's
/// condition. With the settings file idle and nothing pending it answers
/// no and the update is not entered, which is every frame of the world;
/// the update itself is no place to hand a change over. The condition is
/// asked every frame, after the frame before's run of the graph was waited
/// for and before this one's update can be queued, so the set races with
/// no update, and its answer then has the pending flag the set raised:
/// the update commits the change in the same frame. A change of the
/// restart list needs no update (`jaxe_game::settings::When::Reset`).
///
/// # Safety
/// `manager` must be the title's settings manager, at the entry of its
/// update's condition.
pub unsafe fn asking(manager: usize) {
    // SAFETY: this condition runs between frame graphs on the settings thread.
    unsafe { crate::reflections::keep_full_size() };
    #[cfg(feature = "diagnostics")]
    count::asked();
    if !QUEUED.load(Ordering::Acquire) {
        return;
    }
    #[cfg(feature = "diagnostics")]
    count::waiting();
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let Some(m) = s.manager else { return };
    // SAFETY: the manager's flag bytes (the caller; offsets of the table).
    let busy = unsafe {
        ((manager + m.pending_flag_at) as *const u8).read() != 0
            || ((manager + m.restart_flag_at) as *const u8).read() != 0
    };
    if busy {
        #[cfg(feature = "diagnostics")]
        count::held();
        return;
    }
    // Aligned as the title's own blocks; a copy the title only reads.
    let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
    let block = copy.as_mut_ptr().cast::<u8>();
    // SAFETY: the manager's current block, BLOCK_SIZE bytes; written only
    // on this thread (by the apply).
    unsafe {
        std::ptr::copy_nonoverlapping((manager + m.current_at) as *const u8, block, BLOCK_SIZE)
    };
    let mut given = Vec::new();
    for o in &mut s.opts {
        let Some(pick) = o.queued.take() else {
            continue;
        };
        o.running = pick;
        if o.def.target.in_block()
            && let Some(v) = pick.map(|i| o.def.choices[i].value).or(o.title)
        {
            // SAFETY: our copy, BLOCK_SIZE bytes.
            unsafe { put(block, o.def.target, v) };
            given.push(format!("{}={}", o.def.key, o.number(v)));
        }
    }
    QUEUED.store(false, Ordering::Release);
    drop(guard);
    if given.is_empty() {
        return;
    }
    // SAFETY: the manager's vtable and its set slot (the table); the set
    // reads the copy (frame_settings_copy into its pending block) and does
    // not keep it.
    let changed = unsafe {
        let vtable = *(manager as *const usize);
        let set: extern "system" fn(usize, usize) -> u8 =
            std::mem::transmute(*((vtable + m.set_slot) as *const usize));
        set(manager, block as usize)
    };
    #[cfg(feature = "diagnostics")]
    count::given(changed & 1 != 0);
    println!(
        "settings       given at once to the title's settings manager ({}): {}{}",
        thread(),
        given.join(", "),
        if changed & 1 != 0 {
            ""
        } else {
            "; it took no change"
        }
    );
    drop(copy);
}

/// The calling thread, for the log.
fn thread() -> String {
    // SAFETY: a plain query.
    let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    format!("thread {id}")
}

/// Co-op's page in the F10 menu: not shown in this build (co-op has its own menu, F6).
pub fn set_other_page(_page: jaxe_abi::page::OtherPage) {}

/// F10's Interface colour against the launcher's Theme, by DexterZoo: the one changed last wins, as with the other
/// settings the two share. The launcher passes its theme at every start (`JAXE_THEME_ACCENT`, `JAXE_THEME_BG`,
/// `JAXE_THEME`); when an Interface colour is picked in F10 (or loaded from a graphics profile), the theme of that
/// run is kept in `interface-colour.theme` beside the settings file. At a later start under another theme (the
/// launcher's Theme changed after the pick), the pick goes back to its default, the launcher's theme, in the file
/// too; under the same theme the pick stays.
pub(crate) mod launcher_colour {
    use std::path::{Path, PathBuf};

    use jaxe_game::settings::Target;

    use super::{Opt, file, save};

    /// The launcher's theme of this run, as it passes it.
    fn theme() -> String {
        ["JAXE_THEME_ACCENT", "JAXE_THEME_BG", "JAXE_THEME"]
            .map(|v| std::env::var(v).unwrap_or_default().trim().to_ascii_lowercase())
            .join(" ")
    }

    fn kept(settings: &Path) -> PathBuf {
        settings.with_file_name("interface-colour.theme")
    }

    /// An Interface colour was picked (`true`) or put back to the launcher's theme (`false`) in this run.
    pub(crate) fn picked(settings: &Path, on: bool) {
        let at = kept(settings);
        let done = if on {
            std::fs::write(&at, theme())
        } else {
            match std::fs::remove_file(&at) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        };
        if let Err(e) = done {
            tracing::warn!("settings: {} not updated ({e})", at.display());
        }
    }

    /// At the start, before the file's picks apply.
    pub(super) fn settle(settings: &Path, file: &mut file::File, opts: &mut [Opt]) {
        let Some(o) = opts.iter_mut().find(|o| o.def.target == Target::InterfaceColour) else { return };
        let Some(pick) = o.wanted else {
            picked(settings, false);
            return;
        };
        let now = theme();
        match std::fs::read_to_string(kept(settings)) {
            Ok(then) if then.trim() != now => {
                o.wanted = None;
                file.set(o.def.key, "default", o.def.page);
                if let Err(e) = save(settings, &file.text()) {
                    tracing::warn!("settings: {} not written ({e})", settings.display());
                }
                picked(settings, false);
                println!(
                    "settings       {}: the launcher's theme changed after F10's Interface colour {} was picked: the \
                     launcher's theme wins",
                    o.def.key, o.def.choices[pick].text
                );
            }
            Ok(_) => {}
            // Picked before this rule (no theme kept): this run's theme is taken as the pick's.
            Err(_) => picked(settings, true),
        }
    }
}
