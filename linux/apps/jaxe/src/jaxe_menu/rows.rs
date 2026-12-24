//! What the F10 menu lists: each setting as it stands now, the values it can take and what a pick does.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

use jaxe_core::hud::{Corner, Level};
use jaxe_gpu::settings::FrameStart;
use jaxe_hle::modules::fidelityfx::{self, models::Fsr4Model};
use jaxe_game::pad_effects::{LightBarColor, LightBarLevel};
use jaxe_game::resolution::Upscaler;
use jaxe_runtime::mods::{self, ConfigKind, ModConfigRow, ModHotkeyRow, ModRuntime};

use super::config::{self, draft, draft::ids::*, value_name};
use super::gameplay_fov::{self, Cam};
use super::gpu_caps;
use super::graphics::{self, FIRST_SID};
use super::shared;
use crate::graphics_ui::{self, GROUPS, KEYS};
use crate::settings::{AntiAliasing, Exposure, FrameGeneration, LensLight, RayTracing, SmallObjects, TextureDetail, layout};
use crate::tree_lod;

/// The menu's pages. The last one shows while a loaded mod has settings or hotkeys.
pub(super) const TABS: [&str; 5] = ["Picture", "Controls", "HUD", "Pad", "Mods"];
const MODS: usize = 4;

pub(super) fn tabs() -> usize {
    if mod_sections().is_empty() { MODS } else { TABS.len() }
}

/// The rows of page `tab` as the settings stand now.
pub(super) fn of(tab: usize) -> Vec<Row> {
    match tab {
        0 => picture(),
        1 => controls(),
        2 => hud(),
        3 => pad(),
        _ => from_mods(),
    }
}

pub(super) struct Row {
    /// Shown over the list while the cursor is on the row.
    pub group: Cow<'static, str>,
    pub title: String,
    pub help: String,
    /// Why it can't be changed now; empty where its help says so.
    pub locked: Option<&'static str>,
    /// A pick counts from the next start.
    pub later: bool,
    /// How many values it can take, and the one it stands at.
    pub steps: usize,
    pub at: usize,
    /// The values are steps along a range.
    pub slides: bool,
    text: Box<dyn Fn(usize) -> String>,
    set: Box<dyn Fn(usize)>,
    reset: Box<dyn Fn()>,
    /// Confirming runs this at once instead of offering values.
    pub press: Option<Box<dyn Fn()>>,
}

impl Row {
    pub fn text(&self, at: usize) -> String {
        (self.text)(at)
    }

    /// Whether it is on at `at`, for a setting that is only off or on.
    pub fn switch(&self, at: usize) -> Option<bool> {
        let switch = self.steps == 2 && self.press.is_none() && self.text(0) == "Off" && self.text(1) == "On";
        switch.then_some(at == 1)
    }

    pub fn set(&self, at: usize) {
        if at != self.at && self.locked.is_none() {
            (self.set)(at);
            super::log(&format!("Setting changed: {} = {}", self.title, self.text(at)));
        }
    }

    pub fn reset(&self) {
        (self.reset)();
    }

    fn lock(mut self, locked: bool, why: &'static str) -> Self {
        self.locked = locked.then_some(why).or(self.locked);
        self
    }

    fn note(mut self, note: Option<String>) -> Self {
        if let Some(note) = note {
            self.help = format!("{}\n{note}", self.help).trim_start().to_owned();
        }
        self
    }
}

/// A setting's name and what it does, as the launcher has them.
fn named(key: &str) -> (&'static str, &'static str) {
    static NAMES: OnceLock<HashMap<String, (String, &'static str)>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        graphics::entries(&crate::settings::Settings::default()).into_iter().map(|entry| (entry.key, (entry.title, entry.help))).collect()
    });
    names.get(key).map_or(("", ""), |(title, help)| (title, help))
}

/// The row of config key `key`, whose draft the menu keeps under `sid`: one step for each of `values`.
fn choice<T: Copy + PartialEq + 'static>(
    key: &str,
    sid: u32,
    values: Vec<T>,
    now: T,
    name: impl Fn(T) -> String + 'static,
    set: impl Fn(T) + 'static,
) -> Row {
    let (title, help) = named(key);
    let waits = waits(key);
    let (steps, at) = (values.len(), values.iter().position(|&value| value == now).unwrap_or(0));
    let names = values.clone();
    let row = Row {
        group: "".into(),
        title: title.to_owned(),
        help: help.to_owned(),
        locked: None,
        later: graphics_ui::next_launch(key) || waits.as_ref().is_some_and(|(_, later)| *later),
        steps,
        at,
        slides: false,
        text: Box::new(move |at| names.get(at).map_or_else(String::new, |&value| name(value))),
        set: Box::new(move |at| {
            if let Some(&value) = values.get(at) {
                set(value);
            }
        }),
        reset: Box::new(move || draft::reset_single(sid)),
        press: None,
    };
    let pinned = config::pinned(key) || key == shared::DLSS_PRESET && config::pinned(shared::RECONSTRUCTION);
    row.note(waits.map(|(note, _)| note)).note(pinned.then(|| graphics::PINNED.to_owned()))
}

/// The row of a list the config module numbers from 0 to `last`.
fn numbered(key: &str, sid: u32, now: i32, last: i32, name: impl Fn(i32) -> String + 'static, set: impl Fn(i32) + 'static) -> Row {
    choice(key, sid, (0..=last.max(0)).collect(), now, name, set)
}

fn switch(key: &str, sid: u32, on: bool, set: impl Fn(bool) + 'static) -> Row {
    choice(key, sid, vec![false, true], on, on_off, set)
}

/// The row of a number between `min` and `max`; a value the file holds off the steps stays a step of its own.
fn slider(key: &str, sid: u32, now: f32, [min, max, step]: [f32; 3], name: fn(f32) -> String, set: impl Fn(f32) + 'static) -> Row {
    let last = ((max - min) / step).round() as usize;
    let mut values: Vec<f32> = (0..=last).map(|at| (min + at as f32 * step).min(max)).collect();
    let at = (((now - min) / step).round().max(0.0) as usize).min(last);
    values[at] = now;
    Row { slides: true, ..choice(key, sid, values, now, name, set) }
}

fn on_off(on: bool) -> String {
    if on { "On" } else { "Off" }.to_owned()
}

fn percent(value: f32) -> String {
    format!("{}%", (value * 100.0).round())
}

fn stops(value: f32) -> String {
    format!("{value:+.1} EV")
}

fn plain(value: f32) -> String {
    ((value * 100.0).round() / 100.0).to_string()
}

/// The row of a setting whose list the launcher makes: the game's own graphics settings, and those read at the start.
fn listed(key: &'static str) -> Option<Row> {
    let sid = match KEYS.iter().position(|own| *own == key) {
        Some(at) => FIRST_SID + at as u32,
        None => graphics::listed_sid(key)?,
    };
    let graphics::MenuRow { title, help, labels, selected, pinned } = graphics::row(sid)?;
    Some(Row {
        group: "".into(),
        title: if key.starts_with("input.buttons.") { format!("Game's {title}") } else { title },
        help,
        locked: pinned.then_some(""),
        later: graphics_ui::next_launch(key),
        steps: labels.len(),
        at: selected,
        slides: false,
        text: Box::new(move |at| labels.get(at).cloned().unwrap_or_default()),
        set: Box::new(move |at| graphics::choose(sid, at)),
        reset: Box::new(move || draft::reset_single(sid)),
        press: None,
    })
}

fn group(name: &'static str, rows: impl IntoIterator<Item = Option<Row>>) -> impl Iterator<Item = Row> {
    rows.into_iter().flatten().map(move |row| Row { group: name.into(), ..row })
}

fn picture() -> Vec<Row> {
    let upscaler = draft::upscaler_backend();
    let runs = |backend: Upscaler| upscaler == backend as i32;
    let native = runs(Upscaler::Off);

    let interval = draft::frame_rate_interval();
    let held = draft::cap_position();
    let cap = numbered(
        shared::FRAME_INTERVAL,
        SID_FPS_CAP,
        held as i32,
        shared::slider_top() as i32,
        move |at| shared::rate_name(if at == held as i32 { interval } else { shared::slider_interval(at as f32) }),
        |at| draft::pick_cap(at as f32),
    );
    let cap = Row { slides: true, ..cap };
    let vsync = shared::VsyncAdvice::from_context(jaxe_gpu::vk::swapchain::vsync_advice_context());
    let screen = [
        Some(numbered(
            shared::OUTPUT,
            SID_OUT_RES,
            config::output_res_preset(),
            config::output_res_last(),
            |at| config::output_res_name(at).to_owned(),
            |at| match config::output_res_value(at) {
                Some(_) => config::set_output_res_preset(at),
                None => draft::reset_single(SID_OUT_RES),
            },
        )),
        Some(numbered(
            shared::ASPECT_RATIO,
            SID_ASPECT_RATIO,
            config::aspect_ratio(),
            config::LAST_ASPECT,
            |at| config::aspect_ratio_name(at).to_owned(),
            config::set_aspect_ratio,
        )),
        Some(cap),
        Some(switch(shared::VSYNC, SID_VSYNC, draft::vsync_enabled(), draft::set_vsync_enabled).note(vsync.map(shared::VsyncAdvice::description))),
    ];

    let upscalers = gpu_caps::supported_upscalers();
    let dlss = (upscalers.contains(&Upscaler::Dlss) && config::dlss_last() > 0).then(|| {
        let name = |at| config::dlss_preset_name(at).trim_start_matches("DLSS ").to_owned();
        numbered(shared::DLSS_PRESET, SID_DLSS_PRESET, draft::dlss_preset(), config::dlss_last(), name, draft::set_dlss_preset)
            .lock(!runs(Upscaler::Dlss), "Only with DLSS.")
    });
    // With the upscaler off at the start AMD's file loads at its first use, so the row stands once FidelityFX is there.
    let model = (fidelityfx::models::hooked() || fidelityfx::serving()).then(|| {
        numbered(shared::FSR4_MODEL, SID_FSR4_MODEL, draft::fsr4_model(), Fsr4Model::ALL.len() as i32 - 1, value_name::<Fsr4Model>, draft::set_fsr4_model)
            .lock(!runs(Upscaler::Fsr4), "Only with FSR 4.")
    });
    let image = [
        Some(choice(
            shared::UPSCALER,
            SID_UPS_ACTIVE,
            upscalers,
            gpu_caps::upscaler(upscaler),
            |backend| gpu_caps::name(backend).to_owned(),
            |backend| draft::set_upscaler_backend(backend as i32),
        )),
        Some(
            numbered(
                shared::UPSCALER_QUALITY,
                SID_UPS_QUAL,
                draft::quality(),
                draft::quality_last(),
                move |at| config::quality_name(upscaler, at).to_owned(),
                draft::set_upscaler_quality,
            )
            .lock(native, "Turn on an upscaler first."),
        ),
        listed("display.render_scale"),
        model,
        Some(
            slider(shared::FSR_SHARPNESS, SID_SHARPNESS, draft::fsr_sharpness(), [0.0, 1.0, 0.05], percent, draft::set_fsr_sharpness)
                .lock(!runs(Upscaler::Fsr4) && !runs(Upscaler::Fsr3), "Only with FSR."),
        ),
        dlss,
    ];
    let output = [
        Some(switch(shared::FULLSCREEN, SID_WIN_MODE, draft::window_mode() == 0, |on| draft::set_window_mode(i32::from(!on)))),
        Some(numbered(shared::HDR, SID_HDR_MODE, draft::hdr_mode(), 2, |at| if at == 0 { "Auto".to_owned() } else { on_off(at == 2) }, draft::set_hdr_mode)),
        listed("display.hdr_peak"),
        listed("display.hdr_ui_white"),
    ];

    let made_by = draft::generation();
    let smoothness = [
        Some(numbered(shared::FRAME_START, SID_FRAME_START, draft::frame_start(), config::frame_start_last(), value_name::<FrameStart>, draft::set_frame_start)),
        Some(
            choice(
                shared::FRAME_GENERATION,
                SID_FG_BACKEND,
                gpu_caps::supported_fg_backends(),
                made_by,
                value_name::<FrameGeneration>,
                draft::set_frame_gen_backend,
            )
            .lock(native || runs(Upscaler::Title), "Needs FSR, DLSS or XeSS as the upscaler."),
        ),
        Some(
            numbered(
                shared::MULTIPLIER,
                SID_FG_MODE,
                draft::multiplier(),
                draft::multiplier_top(made_by),
                |at| config::frame_gen_mode_name(at).to_owned(),
                draft::set_frame_gen_mode,
            )
            .lock(!config::variable_multiplier(made_by), if made_by == 1 { "FSR shows 2x here." } else { "Turn on Frame generation first." }),
        ),
        Some(switch(shared::REFRESH_SLOTS, SID_REFRESH_SLOTS, draft::refresh_slots(), draft::set_refresh_slots)),
        listed("display.frame_latency"),
        listed("display.paused_fps"),
        listed("display.loading_fps"),
        listed("display.background_fps"),
    ];

    let far = |key, sid, now, range, set: fn(f32)| {
        slider(key, sid, now, range, percent, move |value| {
            set(value);
            graphics::sync_slider(sid, false);
        })
    };
    let detail = [
        Some(numbered(shared::TEXTURE_DETAIL, SID_TEX_DETAIL, draft::texture_detail(), 2, value_name::<TextureDetail>, draft::set_texture_detail)),
        listed("display.texture_filtering"),
        Some(far(shared::LOD_SCALE, SID_LOD, draft::lod_scale(), config::LOD_STEPS, draft::set_lod_scale)),
        Some(far(shared::GRASS_LOD, SID_GRASS, draft::grass_lod(), config::GRASS_STEPS, draft::set_grass_lod)),
        tree_lod::available().then(|| {
            let steps = [tree_lod::MIN, tree_lod::MAX, tree_lod::STEP];
            slider(shared::TREE_LOD, SID_TREE_LOD, draft::tree_lod_distance(), steps, plain, draft::set_tree_lod_distance)
        }),
        Some(numbered(shared::SMALL_OBJECTS, SID_SMALL_OBJECTS, draft::small_objects(), SmallObjects::ALL.len() as i32 - 1, value_name::<SmallObjects>, draft::set_small_objects)),
    ];

    const NOT_PREPARED: &str = "Turn on Prepare ray tracing, then start again.";
    let prepared = jaxe_gpu::host_rt::ray_tracing_loaded();
    // Off for the whole run while its structures were not loaded: 0 all, 1 none, 2 the parts picked.
    let rays = if prepared { draft::ray_tracing() } else { 1 };
    let part = |k: usize| {
        switch(shared::RAY_TRACED[k], SID_RT_REFLECTIONS + k as u32, rays == 0 || rays == 2 && draft::ray_traced(k), move |on| draft::set_ray_traced(k, on))
            .lock(rays != 2, "Set Ray tracing to Custom first.")
            .lock(!prepared, NOT_PREPARED)
    };
    let ray_tracing = [
        listed("display.load_ray_tracing"),
        Some(numbered(shared::RAY_TRACING, SID_RAY_TRACING, rays, 2, value_name::<RayTracing>, draft::set_ray_tracing).lock(!prepared, NOT_PREPARED)),
        Some(part(0)),
        Some(part(1)),
        Some(part(2)),
    ];

    let blur = draft::motion_blur();
    let extras = [
        Some(
            numbered(shared::ANTI_ALIASING, SID_TAA, config::title_taa(draft::taa_mode(), upscaler), 2, value_name::<AntiAliasing>, draft::set_taa_mode)
                .lock(!native, "The upscaler does this job."),
        ),
        Some(switch(shared::MOTION_BLUR, SID_MBLUR, blur, |on| {
            draft::set_motion_blur(on);
            graphics::sync_slider(SID_MBLUR, false);
        })),
        Some(
            slider(shared::MOTION_BLUR_SCALE, SID_MBLUR_SCALE, draft::motion_blur_scale(), config::BLUR_SCALE_STEPS, percent, |value| {
                draft::set_motion_blur_scale(value);
                graphics::sync_slider(SID_MBLUR_SCALE, false);
            })
            .lock(!blur, "Turn on Motion blur first."),
        ),
        Some(slider(shared::GAMMA, SID_GAMMA, draft::gamma(), [0.0, 30.0, 1.0], plain, draft::set_gamma)),
        Some(switch(shared::VIGNETTE, SID_VIGNETTE, draft::vignette(), draft::set_vignette)),
        Some(switch(shared::DEPTH_OF_FIELD, SID_DOF, draft::depth_of_field(), draft::set_depth_of_field)),
        crate::heat_haze::available().then(|| switch(shared::HEAT_HAZE, SID_HEAT_HAZE, draft::heat_haze(), draft::set_heat_haze)),
        crate::rain::available().then(|| switch(shared::RAIN_FIX, SID_RAIN_FIX, draft::rain_fix(), draft::set_rain_fix)),
        Some(slider(shared::LENS_FLARE, SID_LENS_FLARE, draft::lens_flare(), LensLight::STEPS, percent, draft::set_lens_flare)),
        Some(slider(shared::STARBURSTS, SID_STARBURSTS, draft::starbursts(), LensLight::STEPS, percent, draft::set_starbursts)),
        Some(slider(shared::LENS_GHOSTS, SID_LENS_GHOSTS, draft::lens_ghosts(), LensLight::STEPS, percent, draft::set_lens_ghosts)),
        Some(slider(shared::EXPOSURE, SID_EXPOSURE, draft::exposure(), Exposure::STEPS, stops, draft::set_exposure)),
        Some(switch(shared::COLOUR_FILTER, SID_COLOUR_FILTER, draft::colour_filter(), draft::set_colour_filter)),
        Some(switch(shared::ADVANCED_GRAPHICS, SID_SHOW_ADVANCED, draft::advanced_graphics(), draft::set_advanced_graphics)),
    ];

    let mut rows = Vec::new();
    rows.extend(group("General", [listed("graphics.preset")]));
    rows.extend(group("Screen", screen));
    rows.extend(group("Image", image));
    rows.extend(group("Camera", Cam::ALL.map(|cam| Some(camera(cam))).into_iter().chain([listed("title.first_person")])));
    rows.extend(group("Output", output));
    rows.extend(group("Smoothness", smoothness));
    rows.extend(group("Detail", detail));
    rows.extend(group("Ray tracing", ray_tracing));
    rows.extend(group("Extras", extras));
    if draft::advanced_graphics() {
        for own in &GROUPS[1..] {
            rows.extend(group(own.title, own.keys.iter().filter(|key| layout::advanced(key)).map(|key| listed(key))));
        }
    }
    rows
}

fn camera(cam: Cam) -> Row {
    let (sid, now, set): (u32, i32, fn(i32)) = match cam {
        Cam::ThirdFoot => (SID_FOV_THIRD_FOOT, draft::fov_third_foot(), draft::set_fov_third_foot),
        Cam::ThirdVehicle => (SID_FOV_THIRD_VEHICLE, draft::fov_third_vehicle(), draft::set_fov_third_vehicle),
        Cam::FirstFoot => (SID_FOV_FIRST_FOOT, draft::fov_first_foot(), draft::set_fov_first_foot),
        Cam::FirstVehicle => (SID_FOV_FIRST_VEHICLE, draft::fov_first_vehicle(), draft::set_fov_first_vehicle),
    };
    let name = |degrees| if degrees == 0 { "Game's own".to_owned() } else { format!("{degrees}\u{b0}") };
    let degrees = (0..gameplay_fov::OPTIONS as i32).map(|at| gameplay_fov::degrees_of_index(at) as i32).collect();
    let now = gameplay_fov::snap_degrees(now.max(0) as u32) as i32;
    choice(shared::FOV[cam as usize], sid, degrees, now, name, set)
        .note(gameplay_fov::own_degrees(cam).map(|own| format!("The game's own is about {own}\u{b0}.")))
}

fn controls() -> Vec<Row> {
    let speed = |which: usize, sid, now, set: fn(f32)| {
        Some(slider(config::SENSITIVITY_KEYS[which], sid, now, config::SENSITIVITY_STEPS, percent, set))
    };
    group("Keyboard and mouse", [
        listed("input.keyboard_mouse"),
        speed(0, SID_MOUSE_SENSITIVITY, draft::mouse_sensitivity(), draft::set_mouse_sensitivity),
        speed(1, SID_AIM_SENSITIVITY, draft::aim_sensitivity(), draft::set_aim_sensitivity),
        listed("input.mouse_invert_y"),
        listed("input.vehicle_auto_centre"),
    ])
    .collect()
}

fn hud() -> Vec<Row> {
    const OFF: &str = "Turn on the F1 panel first.";
    let off = !draft::perf_hud_shown();
    let panel = [
        numbered(shared::PERF_HUD, SID_PERF_HUD, draft::perf_hud(), Level::ALL.len() as i32 - 1, value_name::<Level>, draft::set_perf_hud),
        numbered(shared::PERF_HUD_CORNER, SID_PERF_CORNER, draft::perf_hud_corner(), Corner::ALL.len() as i32 - 1, value_name::<Corner>, draft::set_perf_hud_corner)
            .lock(off, OFF),
        slider(shared::PERF_HUD_SCALE, SID_PERF_SCALE, draft::perf_hud_scale(), [0.5, 2.0, 0.1], percent, draft::set_perf_hud_scale).lock(off, OFF),
        slider(shared::PERF_HUD_ALPHA, SID_PERF_ALPHA, draft::opacity(), [0.1, 1.0, 0.05], percent, draft::set_perf_hud_alpha).lock(off, OFF),
        slider(shared::PERF_HUD_BACKGROUND, SID_PERF_BACKGROUND, draft::perf_hud_background(), [0.0, 1.0, 0.05], percent, draft::set_perf_hud_background)
            .lock(!draft::perf_hud_has_background(), "The frame rate alone has no background.")
            .lock(off, OFF),
    ];
    let zoom = super::hook::minimap_zoom_available().then(|| {
        choice(shared::MINIMAP_ZOOM, SID_MINIMAP_ZOOM, (1..=10).collect(), draft::minimap_zoom(), |zoom| zoom.to_string(), draft::set_minimap_zoom)
    });
    let size = slider(shared::HUD_SCALE, SID_HUD, draft::hud_scale(), [0.8, 1.5, 0.05], percent, draft::set_hud_scale);
    group("F1 panel", panel.map(Some)).chain(group("The game's HUD", [Some(size), zoom])).chain(group("Linux overlay", [listed("display.hud")])).collect()
}

fn pad() -> Vec<Row> {
    let strength = |key, sid, now, top, set: fn(f32)| slider(key, sid, now, [0.0, top, 0.05], percent, set);
    let triggers = draft::adaptive_triggers();
    let feel = [
        Some(strength(shared::RUMBLE_STRENGTH, SID_RUMBLE_STRENGTH, draft::rumble_strength(), 1.0, draft::set_rumble_strength)),
        Some(switch(shared::ADAPTIVE_TRIGGERS, SID_ADAPTIVE_TRIGGERS, triggers, draft::set_adaptive_triggers)),
        Some(
            strength(shared::TRIGGER_STRENGTH, SID_TRIGGER_STRENGTH, draft::trigger_strength(), 1.0, draft::set_trigger_strength)
                .lock(!triggers, "Turn on the adaptive triggers first."),
        ),
        Some(strength(shared::HAPTICS_STRENGTH, SID_HAPTICS_STRENGTH, draft::haptics_strength(), 1.5, draft::set_haptics_strength)),
        Some(switch(shared::CONTROLLER_SPEAKER, SID_CONTROLLER_SPEAKER, draft::controller_speaker(), draft::set_controller_speaker)),
        listed("input.background_gamepad"),
    ];
    let level = draft::light_bar_level();
    let light = [
        numbered(shared::LIGHT_BAR_COLOR, SID_LIGHT_BAR_COLOR, draft::light_bar_color(), LightBarColor::ALL.len() as i32 - 1, value_name::<LightBarColor>, draft::set_light_bar_color),
        numbered(shared::LIGHT_BAR_LEVEL, SID_LIGHT_BAR_LEVEL, level, LightBarLevel::ALL.len() as i32 - 1, value_name::<LightBarLevel>, draft::set_light_bar_level),
        strength(shared::LIGHT_BAR_BRIGHTNESS, SID_LIGHT_BAR_BRIGHTNESS, draft::light_bar_brightness(), 1.0, draft::set_light_bar_brightness)
            .lock(level != LightBarLevel::Custom as i32, "Only with the level on Custom."),
    ];
    let buttons = graphics::LISTED.iter().filter(|key| key.starts_with("input.buttons."));
    group("Feel", feel).chain(group("Light bar", light.map(Some))).chain(group("Buttons", buttons.map(|key| listed(key)))).collect()
}

fn mod_sections() -> Vec<mods::ModSettingsSection> {
    mods::live().map(ModRuntime::settings_sections).unwrap_or_default()
}

fn with_mods<T>(f: impl FnOnce(&ModRuntime) -> T) {
    _ = mods::live().map(f);
}

fn from_mods() -> Vec<Row> {
    mod_sections()
        .into_iter()
        .flat_map(|section| {
            let rows = section.configs.into_iter().map(mod_setting).chain(section.hotkeys.into_iter().map(mod_hotkey));
            rows.map(|row| Row { group: section.mod_name.clone().into(), ..row }).collect::<Vec<_>>()
        })
        .collect()
}

fn mod_setting(ModConfigRow { id, label, description, kind, .. }: ModConfigRow) -> Row {
    type Text = Box<dyn Fn(usize) -> String>;
    type Set = Box<dyn Fn(usize)>;
    let mut press: Option<Box<dyn Fn()>> = None;
    let slides = matches!(kind, ConfigKind::Int { .. } | ConfigKind::Float { .. });
    let (steps, at, text, set): (usize, usize, Text, Set) = match kind {
        ConfigKind::Bool { value, .. } => {
            (2, usize::from(value), Box::new(|at| on_off(at == 1)), Box::new(move |at| with_mods(|mods| mods.set_config_bool(id, at == 1))))
        }
        ConfigKind::Int { value, min, max, step, .. } => {
            let steps = max.saturating_sub(min) / step.max(1);
            let at = value.saturating_sub(min) / step.max(1);
            let of = move |n: usize| if n as i64 == at { value } else { min.saturating_add((n as i64).saturating_mul(step)).min(max) };
            (steps as usize + 1, at as usize, Box::new(move |n| of(n).to_string()), Box::new(move |n| with_mods(|mods| mods.set_config_int(id, of(n)))))
        }
        ConfigKind::Float { value, min, max, step, .. } => {
            let steps = ((max - min) / step).round() as usize;
            let at = (((value - min) / step).round() as usize).min(steps);
            let of = move |n: usize| if n == at { value } else { (min + n as f64 * step).min(max) };
            let text = move |n| ((of(n) * 1000.0).round() / 1000.0).to_string();
            (steps + 1, at, Box::new(text), Box::new(move |n| with_mods(|mods| mods.set_config_float(id, of(n)))))
        }
        ConfigKind::Choice { value, options, .. } => {
            let text = {
                let options = options.clone();
                move |at: usize| options.get(at).cloned().unwrap_or_default()
            };
            (options.len().max(1), value as usize, Box::new(text), Box::new(move |at| with_mods(|mods| mods.set_config_choice(id, at as u32))))
        }
        ConfigKind::Button => {
            press = Some(Box::new(move || with_mods(|mods| mods.trigger_config_button(id))));
            (1, 0, Box::new(|_| "A / Enter".to_owned()), Box::new(|_| {}))
        }
    };
    Row {
        group: "".into(),
        title: label,
        help: description,
        locked: None,
        later: false,
        steps,
        at,
        slides,
        text,
        set,
        reset: Box::new(move || with_mods(|mods| mods.reset_config_item(id))),
        press,
    }
}

fn mod_hotkey(key: ModHotkeyRow) -> Row {
    let id = key.id;
    let shown = if key.capturing { "press the new keys...".to_owned() } else { key.combined_display };
    let mut help = vec![key.description, format!("Keyboard: {}   Pad: {}", key.key_display, key.pad_display)];
    if !key.conflicts.is_empty() {
        help.push(format!("Also used by {}.", key.conflicts.join(", ")));
    }
    help.push("A/Enter, then the new keys or buttons. Esc cancels, Backspace unbinds.".to_owned());
    help.retain(|line| !line.trim().is_empty());
    Row {
        group: "".into(),
        title: key.label,
        help: help.join("\n"),
        locked: None,
        later: false,
        steps: 1,
        at: 0,
        slides: false,
        text: Box::new(move |_| shown.clone()),
        set: Box::new(|_| {}),
        reset: Box::new(move || with_mods(|mods| mods.reset_action_hotkey(id))),
        press: Some(Box::new(move || with_mods(|mods| mods.start_hotkey_capture(id)))),
    }
}

/// What stands between the pick of `key` and the running game: a line for its help, and whether that lasts until the
/// next start.
fn waits(key: &str) -> Option<(String, bool)> {
    let started = super::boot_state()?;
    let later = |now: &str| Some((format!("Counts from the next start. Now: {now}."), true));
    let picked = draft::upscaler_backend();
    match key {
        shared::FRAME_GENERATION | shared::MULTIPLIER => {
            config::generation_now(draft::generation(), draft::multiplier()).map(|now| (format!("Now: {now}."), false))
        }
        shared::UPSCALER => {
            let backend = gpu_caps::upscaler(picked);
            if started.fsr_missing && matches!(backend, Upscaler::Fsr3 | Upscaler::Fsr4) {
                return Some(("FSR's files are missing: Tools > Components in the launcher.".to_owned(), true));
            }
            if super::ultrawide::picked_upscaler_swaps_live(picked, draft::quality()) {
                return None;
            }
            if !fidelityfx::switching() {
                let booted = config::on_this_gpu(started.upscaler);
                return (picked != booted).then(|| later(gpu_caps::name(gpu_caps::upscaler(booted)))).flatten();
            }
            use jaxe_gpu::upscaler::{self, Provider};
            let now = match upscaler::dispatch().provider() {
                Provider::Dlss => Upscaler::Dlss,
                Provider::Fsr3 => Upscaler::Fsr3,
                Provider::Fsr4 => Upscaler::Fsr4,
                Provider::Xess => Upscaler::Xess,
                Provider::Unknown => return None,
            };
            if matches!(backend, Upscaler::Off | Upscaler::Title) {
                return later(gpu_caps::name(now));
            }
            (backend != now).then(|| (format!("Now: {}.", gpu_caps::name(now)), false))
        }
        shared::UPSCALER_QUALITY => {
            if super::ultrawide::picked_upscaler_swaps_live(picked, draft::quality()) {
                return None;
            }
            if picked == Upscaler::Title as i32 && crate::settings::get().display.render_scale.is_some() {
                return Some(("The render scale below decides this now.".to_owned(), false));
            }
            let moved = started.upscaler != Upscaler::Off as i32 && draft::quality() != started.quality;
            moved.then(|| later(config::quality_name(started.upscaler, started.quality))).flatten()
        }
        shared::ASPECT_RATIO => (config::aspect_ratio() != started.aspect).then(|| later(config::aspect_ratio_name(started.aspect))).flatten(),
        shared::FRAME_INTERVAL => {
            let (booted, now) = (crate::settings::get().display.frame_interval, draft::frame_rate_interval());
            if shared::rate_waits_for_restart(now, booted) {
                return later(&shared::rate_name(booted));
            }
            (!shared::slider_holds(now)).then(|| (format!("Now: {}. Moving this sets one of the steps instead.", shared::rate_name(now)), false))
        }
        shared::HUD_SCALE if started.use_vi_ultrawide => later(&percent(started.hud_scale)),
        shared::DEPTH_OF_FIELD => {
            let now = crate::title::depth_of_field_active();
            (draft::depth_of_field() != now).then(|| later(&on_off(now))).flatten()
        }
        shared::OUTPUT => (!config::picked_output_changes_live()).then(config::live_output).and_then(|(w, h)| later(&format!("{w}x{h}"))),
        _ => None,
    }
}

/// Right takes the next value, and must not move a switch's knob to the left.
#[test]
fn only_a_list_from_off_to_on_is_a_switch() {
    let switch = |options: [&str; 2]| {
        let kind = ConfigKind::Choice { value: 0, default: 0, options: options.map(String::from).to_vec() };
        let row = mod_setting(ModConfigRow { id: 1, key: "key".into(), label: "Label".into(), description: String::new(), kind });
        [row.switch(0), row.switch(1)]
    };
    assert_eq!(switch(["Off", "On"]), [Some(false), Some(true)]);
    assert_eq!(switch(["On", "Off"]), [None, None]);
}

/// Every value name comes from the launcher's own list, so the two never differ.
#[test]
fn a_numbered_value_is_named_as_in_the_launcher() {
    fn names<T: jaxe_core::config::Setting>(count: i32) -> Vec<String> {
        (0..count).map(value_name::<T>).collect()
    }
    assert_eq!(names::<Level>(5), ["Off", "Frame rate only", "Strip", "Compact", "Full"]);
    assert_eq!(names::<RayTracing>(3), ["On", "Minimal", "Custom"]);
    assert_eq!(names::<LightBarLevel>(6)[..2], ["Custom", "Off"]);
    assert_eq!(names::<AntiAliasing>(4), ["Off", "TAA 1", "TAA 2", ""]);
}
