//! The settings the F10 menu shares with config.toml: window mode, output size, frame rate, VSync, upscaler
//! and its quality, frame generation, HDR, what holds the title's frame beginnings and graphics effects.
//! The menu starts from the resolved config and writes a change back to it, so the launcher and
//! the menu show the same values. A list row is a list of config values; a config value the list does not have is
//! added to it as its own row, so the menu never shows a value the config does not hold. The frame rate is a slider
//! in whole FPS, which keeps a config value off its steps until it is moved.

use jaxe_game::frame_rate::Interval;
use jaxe_gpu::settings::FrameStart;
use jaxe_game::resolution::{Fsr4Preset, Output, Upscaler, common_sizes};

macro_rules! keys {
    ($($key:ident = $value:expr;)+) => {
        $(pub const $key: &str = $value;)+
    };
}

keys! {
    FULLSCREEN = "display.fullscreen";
    OUTPUT = "display.output";
    PERF_HUD = "display.perf_hud";
    PERF_HUD_CORNER = "display.perf_hud_corner";
    PERF_HUD_SCALE = "display.perf_hud_scale";
    PERF_HUD_ALPHA = "display.perf_hud_alpha";
    PERF_HUD_BACKGROUND = "display.perf_hud_background";
    FRAME_INTERVAL = "display.frame_interval";
    VSYNC = "display.vsync";
    UPSCALER = "display.upscaler";
    UPSCALER_QUALITY = "display.upscaler_quality";
    FSR4_MODEL = "display.fsr4_model";
    FSR_SHARPNESS = "display.fsr_sharpness";
    FRAME_GENERATION = crate::settings::FrameGeneration::KEY;
    DLSS_PRESET = "display.dlss_preset";
    RECONSTRUCTION = "display.ray_reconstruction";
    MULTIPLIER = "display.frame_generation_frames";
    HDR = "display.hdr";
    ADAPTIVE_TRIGGERS = "input.adaptive_triggers";
    TRIGGER_STRENGTH = "input.trigger_strength";
    RUMBLE_STRENGTH = "input.rumble_strength";
    HAPTICS_STRENGTH = "input.haptics_strength";
    LIGHT_BAR_COLOR = "input.light_bar_color";
    LIGHT_BAR_LEVEL = "input.light_bar_level";
    LIGHT_BAR_BRIGHTNESS = "input.light_bar_brightness";
    CONTROLLER_SPEAKER = "audio.controller_speaker";
    FRAME_START = "display.frame_start";
    VIGNETTE = "display.vignette";
    COLOUR_FILTER = "display.colour_filter";
    EXPOSURE = "display.exposure";
    LENS_FLARE = "display.lens_flare";
    STARBURSTS = "display.starbursts";
    LENS_GHOSTS = "display.lens_ghosts";
    ADVANCED_GRAPHICS = "display.advanced_graphics";
    DEPTH_OF_FIELD = "display.depth_of_field";
    TEXTURE_DETAIL = crate::settings::TextureDetail::KEY;
    RAY_TRACING = crate::settings::RayTracing::KEY;
    SMALL_OBJECTS = crate::settings::SmallObjects::KEY;
    HEAT_HAZE = "display.heat_haze";
    RAIN_FIX = "display.rain_fix";
    LOD_SCALE = "graphics.lod_scale";
    GRASS_LOD = "graphics.grass_lod";
    MOTION_BLUR = "graphics.motion_blur";
    MOTION_BLUR_SCALE = "graphics.motion_blur_scale";
    ASPECT_RATIO = crate::settings::AspectRatio::KEY;
    GAMMA = "display.gamma";
    ANTI_ALIASING = crate::settings::AntiAliasing::KEY;
    HUD_SCALE = "display.hud_scale";
    MINIMAP_ZOOM = "display.minimap_zoom";
    REFRESH_SLOTS = "display.refresh_slots";
    TREE_LOD = "display.tree_lod_distance";
    MOUSE_SENSITIVITY = "input.mouse_sensitivity";
    AIM_SENSITIVITY = "input.mouse_aim_sensitivity";
    FOV_THIRD_FOOT = "display.fov_third_person_foot";
    FOV_THIRD_VEHICLE = "display.fov_third_person_vehicle";
    FOV_FIRST_FOOT = "display.fov_first_person_foot";
    FOV_FIRST_VEHICLE = "display.fov_first_person_vehicle";
}

pub const RAY_TRACED: [&str; 3] = ["display.ray_traced_reflections", "display.ray_traced_lighting", "display.ray_traced_shadows"];
pub const FOV: [&str; 4] = [FOV_THIRD_FOOT, FOV_THIRD_VEHICLE, FOV_FIRST_FOOT, FOV_FIRST_VEHICLE];

/// The menu's HDR rows: 0 Auto, 1 Off, 2 On.
pub const HDR_ROWS: [(Option<bool>, &[u8]); 3] = [(None, b"Auto\0"), (Some(false), b"Off\0"), (Some(true), b"On\0")];

pub fn hdr_mode_of(hdr: bool) -> i32 {
    HDR_ROWS.iter().position(|row| row.0 == Some(hdr)).map_or(0, |at| at as i32)
}

/// `display.hdr` for an HDR row. Auto is None: the key is taken out, and the next launch gets the default.
pub fn hdr_of(mode: i32) -> Option<bool> {
    usize::try_from(mode).ok().and_then(|at| HDR_ROWS.get(at)).and_then(|row| row.0)
}

pub fn frame_start_of(index: i32) -> FrameStart {
    FrameStart::ALL.get(index as usize).copied().unwrap_or_default()
}

/// The last Low Latency row: AMD Anti-Lag 2 only on a card that offers it.
pub fn frame_start_last(anti_lag_offered: bool) -> i32 {
    (if anti_lag_offered { FrameStart::AntiLag } else { FrameStart::GpuWait }) as i32
}

/// The size at `aspect` whose height is nearest `height`: a picked size kept across an aspect change.
pub fn nearest_size(height: u32, aspect: f32) -> Option<Output> {
    common_sizes(aspect).iter().min_by_key(|&&(_, h)| h.abs_diff(height)).map(|&(w, h)| Output::Size(w, h))
}

/// The rows of jaxe-menu.ini's old `output_res_preset`, which the move to config.toml reads.
const OLD_OUTPUTS: [(Output, &str); 9] = [
    (Output::Monitor, "Native"),
    (Output::Size(3840, 2160), "3840x2160"),
    (Output::Size(3840, 1600), "3840x1600"),
    (Output::Size(3440, 1440), "3440x1440"),
    (Output::Size(2560, 1440), "2560x1440"),
    (Output::Size(2560, 1080), "2560x1080"),
    (Output::Size(1920, 1080), "1920x1080"),
    (Output::Size(1664, 936), "1664x936"),
    (Output::Size(1280, 720), "1280x720"),
];

/// The frame rate caps the launcher offers: a label and the least milliseconds between frames.
pub const RATES: [(&str, f64); 10] = [
    ("Uncapped", 0.0),
    ("240 FPS", 1000.0 / 240.0),
    ("144 FPS", 1000.0 / 144.0),
    ("120 FPS", 1000.0 / 120.0),
    ("100 FPS", 10.0),
    ("90 FPS", 1000.0 / 90.0),
    ("75 FPS", 1000.0 / 75.0),
    ("60 FPS", 1000.0 / 60.0),
    ("45 FPS", 1000.0 / 45.0),
    ("30 FPS", 1000.0 / 30.0),
];

/// The refresh in Hz of the screen `monitor` names, or with none named the fastest one connected; `None` where DRM
/// does not say.
pub fn screen_hz(screens: &[jaxe_linux::drm::ConnectorInfo], monitor: Option<&str>) -> Option<u32> {
    match monitor {
        Some(name) => screens.iter().find(|c| c.name.eq_ignore_ascii_case(name))?.refresh_hz,
        None => screens.iter().filter_map(|c| c.refresh_hz).max(),
    }
}

/// The caps whose frames each last 2, 3 or 4 of `hz`'s refreshes, so frame generation fills every refresh and a fixed
/// refresh shows each frame as long: rounded down where they are no whole FPS, so frames never come early. None under
/// the slider's 30.
pub fn refresh_caps(hz: u32) -> impl Iterator<Item = u16> {
    (2..=4).map(move |n| (hz / n) as u16).filter(|&fps| fps >= 30)
}

pub fn slider_caps() -> &'static [u16] {
    static CAPS: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    CAPS.get_or_init(|| {
        let launcher = RATES.iter().filter(|r| r.1 > 0.0).map(|r| (1000.0 / r.1).round() as u16);
        let screen = if cfg!(test) {
            None
        } else {
            let monitor = crate::settings::get().display.monitor.as_ref().map(|m| m.as_str());
            screen_hz(&jaxe_linux::drm::connected_connectors(), monitor)
        };
        let mut caps: Vec<u16> = (30..=240).step_by(5).chain(launcher).chain(screen.into_iter().flat_map(refresh_caps)).collect();
        caps.sort_unstable();
        caps.dedup();
        caps
    })
}

/// The slider's last step: no cap of ours.
pub fn slider_top() -> f32 {
    slider_caps().len() as f32
}

/// Where the slider stands for `interval`: the cap nearest its FPS, or the step past the top for none of our caps.
pub fn slider_position(interval: Interval) -> f32 {
    match interval {
        Interval::Ms(ms) if ms > 0.0 => {
            let fps = 1000.0 / ms;
            let caps = slider_caps();
            (0..caps.len()).min_by(|&a, &b| (f64::from(caps[a]) - fps).abs().total_cmp(&(f64::from(caps[b]) - fps).abs())).unwrap_or(0) as f32
        }
        _ => slider_top(),
    }
}

/// The cap a slider position sets: 1000 / FPS ms of the cap there, or 0 (uncapped) past the top.
pub fn slider_interval(position: f32) -> Interval {
    let caps = slider_caps();
    match position.is_finite().then(|| position.round().max(0.0) as usize).and_then(|i| caps.get(i)) {
        Some(&fps) => Interval::Ms(1000.0 / f64::from(fps)),
        None => Interval::Ms(0.0),
    }
}

/// Whether the slider shows `interval` as it is: config.toml can give a cap off its steps (144 FPS), one past its
/// ends (50 ms) or the title's own timing, which the slider stands near but would change once moved.
pub fn slider_holds(interval: Interval) -> bool {
    same_interval(slider_interval(slider_position(interval)), interval)
}

/// The name of a frame rate cap: "Uncapped", "60 FPS", or the config's own value when it is no whole FPS.
pub fn rate_name(interval: Interval) -> String {
    match interval {
        Interval::Title => "Game's own".to_owned(),
        Interval::Ms(ms) if ms <= 0.0 => "Uncapped".to_owned(),
        Interval::Ms(ms) => {
            let fps = (1000.0 / ms).round();
            if same_interval(Interval::Ms(1000.0 / fps), interval) { format!("{fps} FPS") } else { format!("{ms} ms") }
        }
    }
}

/// Milliseconds as the menu writes them to config.toml: 16.667, not 16.666666666666668.
pub fn written_ms(ms: f64) -> f64 {
    (ms * 1000.0).round() / 1000.0
}

/// Two intervals the menu treats as the same row: a written 16.667 is the 60 FPS row.
pub fn same_interval(a: Interval, b: Interval) -> bool {
    match (a, b) {
        (Interval::Title, Interval::Title) => true,
        (Interval::Ms(a), Interval::Ms(b)) => (a - b).abs() < 0.001,
        _ => false,
    }
}

/// A menu row's values, with a label for each.
#[derive(Debug, Clone, PartialEq)]
pub struct Rows<T> {
    pub values: Vec<T>,
    pub labels: Vec<String>,
}

impl<T: Copy> Rows<T> {
    /// The row of `value`.
    pub fn index(&self, value: T, same: impl Fn(T, T) -> bool) -> usize {
        self.values.iter().position(|&row| same(row, value)).unwrap_or(0)
    }

    /// The value of row `index`, or the first row's.
    pub fn value(&self, index: i32) -> T {
        let at = usize::try_from(index).unwrap_or(0);
        self.values.get(at).or(self.values.first()).copied().expect("a menu row list is never empty")
    }

    pub fn last(&self) -> i32 {
        i32::try_from(self.values.len().saturating_sub(1)).unwrap_or(0)
    }
}

/// The output rows: None (the monitor's size), the common sizes of `aspect`, then each of `configs` (the run's value,
/// and what a reset goes back to) as a row of its own when it is none of those.
pub fn output_rows(aspect: f32, configs: &[Option<Output>]) -> Rows<Option<Output>> {
    let mut values: Vec<Option<Output>> = vec![None];
    values.extend(common_sizes(aspect).iter().map(|&(w, h)| Some(Output::Size(w, h))));
    let mut labels: Vec<String> = vec!["As the monitor".to_owned()];
    labels.extend(values[1..].iter().flatten().map(Output::to_string));
    for &config in configs {
        if let Some(output @ Output::Size(..)) = config
            && !values.contains(&config)
        {
            values.push(config);
            labels.push(output.to_string());
        }
    }
    Rows { values, labels }
}

pub fn fps(ms: f64) -> String {
    let ms = RATES
        .into_iter()
        .map(|(_, preset)| preset)
        .find(|&preset| same_interval(Interval::Ms(preset), Interval::Ms(ms)))
        .unwrap_or(ms);
    let rate = if ms == 0.0 { 0.0 } else { 1000.0 / ms };
    if rate.round() > 0.0 && same_interval(Interval::Ms(ms), Interval::Ms(1000.0 / rate.round())) {
        return format!("{rate:.0}");
    }
    format!("{rate:.3}").trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Whether `picked` waits for the next launch in a run that booted with `booted`. The title's own timing cannot
/// come back mid-run once the boot patched the title's rate to our cap, so this run keeps the cap; every cap of
/// ours applies live.
pub fn rate_waits_for_restart(picked: Interval, booted: Interval) -> bool {
    matches!((picked, booted), (Interval::Title, Interval::Ms(_)))
}

/// The row of `output`; an older "monitor" value stands on Match monitor.
pub fn output_index(rows: &Rows<Option<Output>>, output: Option<Output>) -> usize {
    rows.index(output.filter(|output| *output != Output::Monitor), |a, b| a == b)
}

/// The rate the title's own setting is told for `interval`: 60, 45 or 30 when the cap is one of those, else 0
/// (none). None leaves the title's setting as it booted.
pub fn title_rate(interval: Interval) -> Option<u32> {
    match interval {
        Interval::Title => None,
        Interval::Ms(ms) if ms <= 0.0 => Some(0),
        Interval::Ms(ms) => Some(match (1000.0 / ms).round() as u32 {
            rate @ (30 | 45 | 60) => rate,
            _ => 0,
        }),
    }
}

pub fn quality_index(quality: Fsr4Preset) -> i32 {
    Fsr4Preset::ALL.iter().position(|&row| row == quality).map_or(2, |at| at as i32)
}

pub fn quality_of(index: i32) -> Fsr4Preset {
    Fsr4Preset::ALL[usize::try_from(index).unwrap_or(0).min(Fsr4Preset::ALL.len() - 1)]
}

/// What a pause-menu ini from before the menu shared these settings held for them, as config keys and values.
/// Only the keys it sets: its `frame_rate_preset` and `output_res_preset` count the rows the menu had then.
pub fn from_old_ini(text: &str) -> Vec<(&'static str, toml::Value)> {
    const OLD_RATES: [f64; 9] =
        [0.0, 1000.0 / 240.0, 1000.0 / 144.0, 1000.0 / 120.0, 1000.0 / 90.0, 1000.0 / 75.0, 1000.0 / 60.0, 1000.0 / 45.0, 1000.0 / 30.0];
    let mut found = Vec::new();
    let mut quality = None;
    let mut upscaler = None;
    // The first pause menus saved every row, gamma, anti-aliasing and motion blur at their defaults too: those mean
    // the title's own.
    let every_row = text.starts_with("// Jaxe native pause-menu options.") && text.contains("log_forwarders = ");
    let mut old_fov_scale = None;
    let mut fov_rows = false;
    for (key, value) in super::config::entries(text) {
        let number = value.parse::<i32>().ok();
        let float = value.parse::<f64>().ok().filter(|f| f.is_finite());
        let round = |f: f64| (f * 1000.0).round() / 1000.0;
        match key {
            "aspect_ratio" => {
                if let Some(aspect) = number.and_then(|at| crate::settings::AspectRatio::ALL.get(usize::try_from(at).ok()?))
                    && *aspect != crate::settings::AspectRatio::Auto
                {
                    found.push((ASPECT_RATIO, toml::Value::String(jaxe_core::config::name(aspect))));
                }
            }
            "minimap_zoom" => {
                if let Some(level) = number.filter(|level| (1..=10).contains(level) && *level != 5) {
                    found.push((MINIMAP_ZOOM, toml::Value::Integer(level.into())));
                }
            }
            "hud_scale" => {
                if let Some(scale) = float.filter(|scale| *scale != 1.0) {
                    found.push((HUD_SCALE, toml::Value::Float(round(scale.clamp(0.8, 1.5)))));
                }
            }
            "gamma" => {
                if let Some(gamma) = float.filter(|gamma| !(every_row && *gamma == 15.0)) {
                    found.push((GAMMA, toml::Value::Integer(gamma.round().clamp(0.0, 30.0) as i64)));
                }
            }
            "taa_mode" => {
                if let Some(mode) = number.filter(|mode| (0..=2).contains(mode) && !(every_row && *mode == 2)) {
                    let mode = crate::settings::AntiAliasing::ALL[mode as usize];
                    found.push((ANTI_ALIASING, toml::Value::String(jaxe_core::config::name(&mode))));
                }
            }
            "motion_blur" => {
                if let Some(on) = super::config::parse_bool(value).filter(|on| !(every_row && *on)) {
                    found.push((MOTION_BLUR, toml::Value::Boolean(on)));
                }
            }
            "motion_blur_scale" => {
                if let Some(scale) = float.filter(|scale| !(every_row && *scale == 1.0)) {
                    found.push((MOTION_BLUR_SCALE, toml::Value::Float(round(scale.clamp(0.0, 2.0)))));
                }
            }
            // View Distance multiplied the title's own lodScale, 1.0 in every preset.
            "tree_lod_distance" => {
                if let Some(scale) = float {
                    let distance = scale.clamp(crate::tree_lod::MIN as f64, crate::tree_lod::MAX as f64).round();
                    found.push((TREE_LOD, toml::Value::Integer(distance as i64)));
                }
            }
            "view_distance" => {
                if let Some(scale) = float.filter(|scale| *scale != 1.0) {
                    found.push((LOD_SCALE, toml::Value::Float(round(scale.clamp(0.25, 3.0)))));
                }
            }
            "fov_scale" => old_fov_scale = float,
            key if let Some(cam) = super::gameplay_fov::Cam::ALL.into_iter().find(|cam| cam.key() == key) => {
                fov_rows = true;
                if let Ok(degrees) = value.parse::<u32>()
                    && degrees != 0
                {
                    found.push((FOV[cam as usize], toml::Value::Integer(super::gameplay_fov::snap_degrees(degrees).into())));
                }
            }
            "window_mode" => {
                if let Some(mode) = number {
                    found.push((FULLSCREEN, toml::Value::Boolean(mode != 1)));
                }
            }
            "output_res_preset" => {
                // Native was the monitor's size: config.toml's default.
                if let Some((output @ Output::Size(..), _)) = number.and_then(|at| OLD_OUTPUTS.get(usize::try_from(at).ok()?)) {
                    found.push((OUTPUT, toml::Value::String(output.to_string())));
                }
            }
            "frame_rate_preset" => {
                if let Some(&ms) = number.and_then(|at| OLD_RATES.get(usize::try_from(at).ok()?)) {
                    found.push((FRAME_INTERVAL, toml::Value::Float(written_ms(ms))));
                }
            }
            "vsync_enabled" => {
                if let Some(on) = super::config::parse_bool(value) {
                    found.push((VSYNC, toml::Value::Boolean(on)));
                }
            }
            // Row 5 was SGSR 2, which never had a config value.
            "upscaler_backend" => {
                upscaler = number.filter(|row| *row != 5).map(|row| match row {
                    1 => Upscaler::Dlss,
                    2 => Upscaler::Fsr3,
                    3 => Upscaler::Fsr4,
                    4 => Upscaler::Xess,
                    6 => Upscaler::Title,
                    _ => Upscaler::Off,
                })
            }
            "upscaler_quality" => quality = number.filter(|at| (0..6).contains(at)).map(quality_of),
            _ => {}
        }
    }
    if let Some(upscaler) = upscaler {
        found.push((UPSCALER, toml::Value::String(jaxe_core::config::name(&upscaler))));
        if upscaler != Upscaler::Off
            && let Some(quality) = quality
        {
            found.push((UPSCALER_QUALITY, toml::Value::String(quality.name().to_owned())));
        }
    }
    // An ini from before the per-camera rows: its Player FOV Scale gives the on-foot rows the degrees it gave each.
    if !fov_rows && let Some(scale) = old_fov_scale {
        let (third, first) = super::gameplay_fov::migrate_old_scale(scale as f32);
        for (cam, degrees) in [(super::gameplay_fov::Cam::ThirdFoot, third), (super::gameplay_fov::Cam::FirstFoot, first)] {
            if degrees != 0 {
                found.push((FOV[cam as usize], toml::Value::Integer(degrees.into())));
            }
        }
    }
    found
}

/// Whether a line of the pause-menu ini is one a run moves out: every key the ini held is a config.toml key now
/// or no longer applies. The ini's frame generation, HDR, Anti-Lag 2 and icon keys are among them, but
/// `from_old_ini` gives none of their values: the config's keys were what ran, and no row changed the icon.
pub fn is_old_ini_line(line: &str) -> bool {
    const OLD: &[&str] = &[
        "window_mode",
        "output_res_preset",
        "frame_rate_preset",
        "vsync_enabled",
        "upscaler_backend",
        "upscaler_quality",
        "frame_gen_backend",
        "hdr_mode",
        "amd_antilag",
        "aspect_ratio",
        "minimap_zoom",
        "hud_scale",
        "gamma",
        "taa_mode",
        "motion_blur",
        "motion_blur_scale",
        "view_distance",
        "tree_lod_distance",
        "verbose_logging",
        "fov_scale",
        "fov_third_person_foot",
        "fov_third_person_vehicle",
        "fov_first_person_foot",
        "fov_first_person_vehicle",
        "solid_unfocused_icon",
        "icon_stroke_width",
        "icon_color",
        "icon_size_preset",
        "icon_opacity",
        "log_forwarders",
    ];
    super::config::entries(line).any(|(key, _)| OLD.contains(&key))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VsyncAdvice {
    WaylandMailbox,
    FixedRefresh(Option<u32>),
    WaylandMailboxAndFixedRefresh(Option<u32>),
}

impl VsyncAdvice {
    pub fn from_context(ctx: jaxe_gpu::vk::swapchain::VsyncAdviceContext) -> Option<Self> {
        use jaxe_gpu::vk::swapchain::RefreshSupport;
        match (ctx.wayland_mailbox, ctx.refresh) {
            (true, RefreshSupport::Fixed(hz)) => Some(Self::WaylandMailboxAndFixedRefresh(hz)),
            (true, RefreshSupport::Unknown | RefreshSupport::Variable) => Some(Self::WaylandMailbox),
            (false, RefreshSupport::Fixed(hz)) => Some(Self::FixedRefresh(hz)),
            (false, RefreshSupport::Unknown | RefreshSupport::Variable) => None,
        }
    }

    pub fn description(self) -> String {
        let (tears_not, hz) = match self {
            Self::WaylandMailbox => return "Better off here: Wayland shows whole frames anyway, and this only adds delay.".to_owned(),
            Self::WaylandMailboxAndFixedRefresh(hz) => ("Wayland shows whole frames anyway, and ", hz),
            Self::FixedRefresh(hz) => ("", hz),
        };
        let screen = hz.map_or_else(|| "this screen's refresh rate is fixed".to_owned(), |hz| format!("this screen is fixed at {hz} Hz"));
        format!("Better off here: {tears_not}{screen}, so anything slower drops to a half or a third of it.")
    }
}

/// Resolves pre-launch VSync advice context for the launcher GUI from the Wayland mailbox probe,
/// DRM connector capabilities, the configured `display.monitor` (if any), and the launcher's
/// current monitor.
pub fn launcher_vsync_context(
    wayland_mailbox: bool,
    selected_monitor: Option<&str>,
    current_monitor: Option<&str>,
    connectors: &[jaxe_linux::drm::ConnectorInfo],
    monitor_refresh_hz: impl Fn(&str) -> Option<u32>,
) -> jaxe_gpu::vk::swapchain::VsyncAdviceContext {
    use jaxe_gpu::vk::swapchain::{RefreshSupport, VsyncAdviceContext};

    let target = selected_monitor
        .or(current_monitor)
        .and_then(|name| connectors.iter().find(|c| c.name.eq_ignore_ascii_case(name)))
        .or_else(|| (selected_monitor.is_none() && connectors.len() == 1).then(|| &connectors[0]));

    let refresh = match target {
        Some(conn) => match conn.vrr_capable {
            Some(false) => RefreshSupport::Fixed(conn.refresh_hz.or_else(|| monitor_refresh_hz(&conn.name))),
            Some(true) => RefreshSupport::Variable,
            None => RefreshSupport::Unknown,
        },
        None if selected_monitor.is_none() && !connectors.is_empty() => {
            let mut saw_fixed = false;
            let mut saw_variable = false;
            for conn in connectors {
                match conn.vrr_capable {
                    Some(false) => saw_fixed = true,
                    Some(true) => saw_variable = true,
                    None => {}
                }
            }
            if saw_fixed && !saw_variable && connectors.iter().all(|c| c.vrr_capable == Some(false)) {
                RefreshSupport::Fixed(None)
            } else {
                RefreshSupport::Unknown
            }
        }
        None => RefreshSupport::Unknown,
    };

    VsyncAdviceContext { wayland_mailbox, refresh }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_value_the_menu_has_no_row_for_gets_a_row_of_its_own() {
        let cases = [
            ("a listed size", Some(Output::Size(2560, 1440)), 10, 2, Some(Output::Size(2560, 1440))),
            ("an older \"monitor\" is Match monitor", Some(Output::Monitor), 10, 0, None),
            ("a size the menu lacks", Some(Output::Size(3360, 1440)), 11, 10, Some(Output::Size(3360, 1440))),
            ("the monitor's size, the default", None, 10, 0, None),
        ];
        for (name, config, rows, at, value) in cases {
            let list = output_rows(16.0 / 9.0, &[config]);
            assert_eq!(list.values.len(), rows, "case {name}: rows");
            assert_eq!(output_index(&list, config), at, "case {name}: row");
            assert_eq!(list.value(at as i32), value, "case {name}: the row's value");
            assert_eq!(list.labels[0], "As the monitor", "case {name}");
        }
    }

    #[test]
    fn the_output_sizes_are_the_common_ones_of_the_nearest_aspect() {
        let cases: [(&str, f32, &[&str]); 5] = [
            ("16:9", 16.0 / 9.0, &["3840x2160", "2560x1440", "1920x1080", "1600x900", "1366x768", "1280x720", "960x540", "854x480", "640x360"]),
            ("the 21:9 row", super::super::config::aspect_ratio_value(3).unwrap(), &["5120x2160", "3840x1600", "3440x1440", "2560x1080", "1720x720", "1280x540", "860x360"]),
            ("Auto on a 2560x1080 monitor", 2560.0 / 1080.0, &["5120x2160", "3840x1600", "3440x1440", "2560x1080", "1720x720", "1280x540", "860x360"]),
            ("16:10", 1.6, &["3840x2400", "3200x2000", "3072x1920", "2880x1800", "2560x1600", "2240x1400", "1920x1200", "1680x1050", "1440x900", "1280x800", "1024x640", "768x480"]),
            ("Auto on a 5:4 monitor: 4:3's", 1.25, &["1600x1200", "1440x1080", "1280x960", "1024x768", "800x600", "640x480"]),
        ];
        for (name, aspect, sizes) in cases {
            let list = output_rows(aspect, &[]);
            assert_eq!((list.labels[0].as_str(), list.values[0]), ("As the monitor", None), "case {name}");
            assert_eq!(list.labels[1..], *sizes, "case {name}");
        }
    }

    #[test]
    fn a_picked_size_keeps_its_height_across_an_aspect_change() {
        let cases = [
            ("1440 at 16:9 to 21:9", 1440, 43.0 / 18.0, Output::Size(3440, 1440)),
            ("1080 at 21:9 to 16:9", 1080, 16.0 / 9.0, Output::Size(1920, 1080)),
            ("900 to 21:9: the nearest, 1080", 900, 43.0 / 18.0, Output::Size(2560, 1080)),
        ];
        for (name, height, aspect, want) in cases {
            assert_eq!(nearest_size(height, aspect), Some(want), "case {name}");
        }
    }

    /// The slider position of a cap of `fps`.
    fn at(fps: u16) -> f32 {
        slider_caps().iter().position(|&cap| cap == fps).expect("a cap of the slider") as f32
    }

    #[test]
    fn the_frame_rate_slider_offers_the_launchers_caps() {
        for (label, ms) in RATES {
            assert!(same_interval(slider_interval(slider_position(Interval::Ms(ms))), Interval::Ms(ms)), "{label}");
        }
        assert_eq!(slider_caps().first(), Some(&30));
        assert_eq!(slider_caps().last(), Some(&240));
        assert!(slider_caps().windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn the_frame_rate_slider_stands_at_the_cap_it_sets() {
        let cases = [
            ("the config's default 10 ms", Interval::Ms(10.0), at(100), true),
            ("60 FPS written to 3 places", Interval::Ms(16.667), at(60), true),
            ("40 FPS", Interval::Ms(25.0), at(40), true),
            ("144 FPS", Interval::Ms(6.944), at(144), true),
            ("the bottom", Interval::Ms(1000.0 / 30.0), at(30), true),
            ("the top", Interval::Ms(4.167), at(240), true),
            ("uncapped", Interval::Ms(0.0), slider_top(), true),
            ("a cap off the steps", Interval::Ms(12.3), at(80), false),
            ("a cap under the bottom", Interval::Ms(50.0), at(30), false),
            ("a cap over the top", Interval::Ms(2.0), at(240), false),
            ("the game's own timing", Interval::Title, slider_top(), false),
        ];
        for (name, interval, position, holds) in cases {
            assert_eq!(slider_position(interval), position, "case {name}: position");
            assert_eq!(slider_holds(interval), holds, "case {name}: the position sets the same cap");
        }
    }

    #[test]
    fn refresh_caps_last_whole_refreshes_and_never_come_early() {
        let cases: [(u32, &[u16]); 3] = [(144, &[72, 48, 36]), (165, &[82, 55, 41]), (60, &[30])];
        for (hz, want) in cases {
            assert_eq!(refresh_caps(hz).collect::<Vec<_>>(), want, "{hz} Hz");
        }
    }

    #[test]
    fn a_slider_position_sets_the_cap_there() {
        let cases = [
            ("the bottom", at(30), Interval::Ms(1000.0 / 30.0)),
            ("a launcher cap", at(144), Interval::Ms(1000.0 / 144.0)),
            ("a step on from 144", at(144) + 1.0, Interval::Ms(1000.0 / 145.0)),
            ("the top", at(240), Interval::Ms(1000.0 / 240.0)),
            ("past the top", slider_top(), Interval::Ms(0.0)),
            ("under the bottom", -3.0, Interval::Ms(1000.0 / 30.0)),
        ];
        for (name, position, want) in cases {
            assert!(same_interval(slider_interval(position), want), "case {name}: {:?}", slider_interval(position));
        }
    }

    #[test]
    fn a_cap_is_named_in_fps_only_when_it_is_a_whole_fps() {
        let cases = [
            ("written 60", Interval::Ms(16.667), "60 FPS"),
            ("40", Interval::Ms(25.0), "40 FPS"),
            ("uncapped", Interval::Ms(0.0), "Uncapped"),
            ("off the steps", Interval::Ms(12.3), "12.3 ms"),
            ("the game's own", Interval::Title, "Game's own"),
        ];
        for (name, interval, want) in cases {
            assert_eq!(rate_name(interval), want, "case {name}");
        }
    }

    #[test]
    fn what_a_reset_goes_back_to_has_a_row_even_when_the_run_does_not_use_it() {
        // A profile picks a preset; the file's top, which a reset goes back to, has a value the menu lacks.
        let outputs = output_rows(16.0 / 9.0, &[Some(Output::Size(1920, 1080)), Some(Output::Size(5120, 1440))]);
        let at = output_index(&outputs, Some(Output::Size(5120, 1440)));
        assert_eq!(outputs.value(at as i32), Some(Output::Size(5120, 1440)), "the top's output has its row");
        assert_eq!(outputs.labels[at], "5120x1440");
    }

    #[test]
    fn only_the_titles_timing_in_a_run_that_booted_with_a_cap_waits_for_a_restart() {
        let cases = [
            ("game timing, booted with a cap", Interval::Title, Interval::Ms(10.0), true),
            ("game timing, booted with it", Interval::Title, Interval::Title, false),
            ("a cap, booted with game timing", Interval::Ms(16.667), Interval::Title, false),
            ("another cap", Interval::Ms(0.0), Interval::Ms(10.0), false),
        ];
        for (name, picked, booted, waits) in cases {
            assert_eq!(rate_waits_for_restart(picked, booted), waits, "case {name}");
        }
    }

    #[test]
    fn the_title_is_told_its_own_rate_only_for_the_caps_it_has() {
        let cases = [
            ("60", Interval::Ms(1000.0 / 60.0), Some(60)),
            ("45", Interval::Ms(1000.0 / 45.0), Some(45)),
            ("30", Interval::Ms(1000.0 / 30.0), Some(30)),
            ("100 has no title setting", Interval::Ms(10.0), Some(0)),
            ("uncapped", Interval::Ms(0.0), Some(0)),
            ("game timing keeps the boot value", Interval::Title, None),
        ];
        for (name, interval, want) in cases {
            assert_eq!(title_rate(interval), want, "case {name}");
        }
    }

    #[test]
    fn the_low_latency_row_offers_anti_lag_2_only_on_a_card_that_has_it() {
        // (case, the card offers Anti-Lag 2, the choices the row steps through)
        let cases = [
            ("a card with Anti-Lag 2", true, vec![FrameStart::Off, FrameStart::PresentTimed, FrameStart::GpuTimed, FrameStart::GpuWait, FrameStart::AntiLag]),
            ("a card without", false, vec![FrameStart::Off, FrameStart::PresentTimed, FrameStart::GpuTimed, FrameStart::GpuWait]),
        ];
        for (name, offered, want) in cases {
            let rows: Vec<FrameStart> = (0..=frame_start_last(offered)).map(frame_start_of).collect();
            assert_eq!(rows, want, "case {name}");
        }
    }

    #[test]
    fn an_old_ini_gives_the_values_that_were_in_effect() {
        let text = "window_mode = 1\noutput_res_preset = 4\nframe_rate_preset = 6\nvsync_enabled = 0\n\
                    upscaler_backend = 3\nupscaler_quality = 3\ngamma = 15\n";
        let found = from_old_ini(text);
        let get = |key| found.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone());
        assert_eq!(get(FULLSCREEN), Some(toml::Value::Boolean(false)), "window_mode 1 is windowed");
        assert_eq!(get(OUTPUT), Some(toml::Value::String("2560x1440".into())), "output row 4");
        assert_eq!(get(FRAME_INTERVAL), Some(toml::Value::Float(16.667)), "old row 6 was 60 FPS, not today's row 6");
        assert_eq!(get(VSYNC), Some(toml::Value::Boolean(false)));
        assert_eq!(get(UPSCALER), Some(toml::Value::String("fsr4".into())));
        assert_eq!(get(UPSCALER_QUALITY), Some(toml::Value::String("balanced".into())));
        assert_eq!(get(GAMMA), Some(toml::Value::Integer(15)), "the ini's 15 stays the game's 15");
        assert_eq!(found.len(), 7, "{found:?}");
        let inert = from_old_ini("frame_gen_backend = 1\nhdr_mode = 2\namd_antilag = 1\n");
        assert!(inert.is_empty(), "values nothing applied are not moved: {inert:?}");
    }

    #[test]
    fn the_menus_own_ini_keys_move_to_their_config_keys() {
        const EVERY_ROW: &str = "// Jaxe native pause-menu options.\nlog_forwarders = 0\n";
        // (case, ini text, what moves)
        let cases: [(&str, String, Vec<(&str, toml::Value)>); 9] = [
            ("gamma below the middle", "gamma = 10\n".into(), vec![(GAMMA, toml::Value::Integer(10))]),
            ("TAA off", "taa_mode = 0\n".into(), vec![(ANTI_ALIASING, toml::Value::String("off".into()))]),
            (
                "blur off at half strength",
                "motion_blur = 0\nmotion_blur_scale = 0.5\n".into(),
                vec![(MOTION_BLUR, toml::Value::Boolean(false)), (MOTION_BLUR_SCALE, toml::Value::Float(0.5))],
            ),
            ("view distance 2x is a lodScale of 2", "view_distance = 2.0\n".into(), vec![(LOD_SCALE, toml::Value::Float(2.0))]),
            ("view distance past the slider", "view_distance = 9.0\n".into(), vec![(LOD_SCALE, toml::Value::Float(3.0))]),
            (
                "aspect, minimap and HUD",
                "aspect_ratio = 3\nminimap_zoom = 8\nhud_scale = 1.2\n".into(),
                vec![
                    (ASPECT_RATIO, toml::Value::String("21:9".into())),
                    (MINIMAP_ZOOM, toml::Value::Integer(8)),
                    (HUD_SCALE, toml::Value::Float(1.2)),
                ],
            ),
            ("the defaults move nothing", "aspect_ratio = 0\nminimap_zoom = 5\nhud_scale = 1.0\nview_distance = 1.0\n".into(), vec![]),
            (
                "an every-row ini's defaults are the game's own",
                format!("{EVERY_ROW}gamma = 15\ntaa_mode = 2\nmotion_blur = 1\nmotion_blur_scale = 1.0\n"),
                vec![],
            ),
            (
                "an every-row ini's other values move",
                format!("{EVERY_ROW}gamma = 20\ntaa_mode = 1\n"),
                vec![
                    (GAMMA, toml::Value::Integer(20)),
                    (ANTI_ALIASING, toml::Value::String("taa".into())),
                ],
            ),
        ];
        for (name, text, want) in cases {
            assert_eq!(from_old_ini(&text), want, "case {name}");
        }
    }

    #[test]
    fn an_old_ini_without_the_window_and_pacing_keys_gives_none_of_them() {
        let found = from_old_ini("upscaler_backend = 0\nupscaler_quality = 2\n");
        let keys: Vec<&str> = found.iter().map(|(key, _)| *key).collect();
        assert_eq!(keys, [UPSCALER], "off carries no quality, and keys the ini never saved stay unset");
        assert!(from_old_ini("upscaler_backend = 5\n").is_empty(), "the old SGSR 2 row had no config value");
    }

    #[test]
    fn only_the_shared_keys_count_as_old_ini_lines() {
        let cases = [
            ("window_mode = 0", true),
            ("upscaler_quality = 2", true),
            ("gamma = 15", true),
            ("// window_mode = 0", false),
            ("fov_scale = 1.00", true),
            ("icon_color = 0", true),
            ("menu_tab = 2", false),
            ("hdr_mode = 0", true),
            ("frame_gen_mode = 0", false),
        ];
        for (line, want) in cases {
            assert_eq!(is_old_ini_line(line), want, "case {line}");
        }
    }

    #[test]
    fn vsync_advice_triggers_for_wayland_mailbox_or_fixed_refresh_only() {
        use jaxe_gpu::vk::swapchain::{RefreshSupport, VsyncAdviceContext};
        let cases = [
            (
                "neither Wayland mailbox nor fixed refresh",
                VsyncAdviceContext { wayland_mailbox: false, refresh: RefreshSupport::Unknown },
                None,
            ),
            (
                "VRR display without Wayland mailbox",
                VsyncAdviceContext { wayland_mailbox: false, refresh: RefreshSupport::Variable },
                None,
            ),
            (
                "Wayland mailbox with VRR",
                VsyncAdviceContext { wayland_mailbox: true, refresh: RefreshSupport::Variable },
                Some(VsyncAdvice::WaylandMailbox),
            ),
            (
                "fixed 60 Hz without Wayland mailbox",
                VsyncAdviceContext { wayland_mailbox: false, refresh: RefreshSupport::Fixed(Some(60)) },
                Some(VsyncAdvice::FixedRefresh(Some(60))),
            ),
            (
                "fixed unknown Hz without Wayland mailbox",
                VsyncAdviceContext { wayland_mailbox: false, refresh: RefreshSupport::Fixed(None) },
                Some(VsyncAdvice::FixedRefresh(None)),
            ),
            (
                "Wayland mailbox and fixed 60 Hz",
                VsyncAdviceContext { wayland_mailbox: true, refresh: RefreshSupport::Fixed(Some(60)) },
                Some(VsyncAdvice::WaylandMailboxAndFixedRefresh(Some(60))),
            ),
            (
                "Wayland mailbox and fixed unknown Hz",
                VsyncAdviceContext { wayland_mailbox: true, refresh: RefreshSupport::Fixed(None) },
                Some(VsyncAdvice::WaylandMailboxAndFixedRefresh(None)),
            ),
        ];
        for (case, ctx, want) in cases {
            let got = VsyncAdvice::from_context(ctx);
            assert_eq!(got, want, "{case}");
            if let Some(advice) = got {
                let text = advice.description();
                assert!(!text.is_empty(), "{case}");
                if let RefreshSupport::Fixed(Some(hz)) = ctx.refresh {
                    assert!(text.contains(&format!("{hz} Hz")), "{case}: expected {hz} Hz in {text:?}");
                }
            }
        }
    }

    #[test]
    fn launcher_vsync_context_selects_the_configured_or_active_drm_connector() {
        use jaxe_gpu::vk::swapchain::RefreshSupport;
        use jaxe_linux::drm::ConnectorInfo;

        let hdmi = ConnectorInfo { name: "HDMI-A-1".into(), vrr_capable: Some(false), refresh_hz: Some(60) };
        let dp = ConnectorInfo { name: "DP-1".into(), vrr_capable: Some(true), refresh_hz: Some(144) };
        let hdmi_no_hz = ConnectorInfo { name: "HDMI-A-2".into(), vrr_capable: Some(false), refresh_hz: None };

        let cases = [
            ("sole fixed connector with automatic monitor", true, None, None, &[hdmi.clone()][..], RefreshSupport::Fixed(Some(60))),
            ("configured monitor picks fixed HDMI over VRR DP", false, Some("HDMI-A-1"), Some("DP-1"), &[dp.clone(), hdmi.clone()][..], RefreshSupport::Fixed(Some(60))),
            ("configured monitor picks VRR DP over fixed HDMI", true, Some("DP-1"), Some("HDMI-A-1"), &[dp.clone(), hdmi.clone()][..], RefreshSupport::Variable),
            ("automatic monitor uses current monitor when known", false, None, Some("DP-1"), &[dp.clone(), hdmi.clone()][..], RefreshSupport::Variable),
            ("multi-monitor mixed VRR with no target stays unknown", false, None, None, &[dp.clone(), hdmi.clone()][..], RefreshSupport::Unknown),
            ("multi-monitor all fixed with no target reports fixed", false, None, None, &[hdmi.clone(), hdmi_no_hz.clone()][..], RefreshSupport::Fixed(None)),
            ("falls back to winit refresh rate when CRTC refresh missing", false, Some("HDMI-A-2"), None, &[hdmi_no_hz.clone()][..], RefreshSupport::Fixed(Some(75))),
            ("no connectors (headless)", false, None, None, &[][..], RefreshSupport::Unknown),
        ];
        for (case, wl, selected, current, conns, want_refresh) in cases {
            let got = launcher_vsync_context(wl, selected, current, conns, |name| {
                (name == "HDMI-A-2").then_some(75)
            });
            assert_eq!(got.wayland_mailbox, wl, "{case}: wayland_mailbox");
            assert_eq!(got.refresh, want_refresh, "{case}: refresh");
        }
    }
}
