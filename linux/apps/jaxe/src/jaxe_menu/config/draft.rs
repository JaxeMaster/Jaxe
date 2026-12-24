use super::{Interval, Write, shared};
use crate::jaxe_menu::{engine, gpu_caps, ultrawide};
use crate::settings::{FrameGeneration, Settings};
use jaxe_core::hud::Level;
use jaxe_probe::Mutex;

#[derive(Clone, Copy, Default)]
enum Edit<T> {
    #[default]
    Keep,
    Set(T),
    Reset,
}

static DRAFT: Mutex<Option<Draft>> = Mutex::new(None);

fn read<T: Copy>(field: impl FnOnce(&Draft) -> Edit<T>) -> Edit<T> {
    DRAFT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or(Edit::Keep, field)
}

fn edit(sid: u32, change: impl FnOnce(&mut Draft)) {
    {
        let mut draft = DRAFT.lock().unwrap_or_else(|e| e.into_inner());
        let Some(draft) = draft.as_mut() else { return };
        change(draft);
    }
    // The preview reads all three rows, so release the draft lock first.
    if matches!(sid, ids::SID_LIGHT_BAR_COLOR | ids::SID_LIGHT_BAR_LEVEL | ids::SID_LIGHT_BAR_BRIGHTNESS) {
        preview_light_bar();
    }
}

pub fn begin() {
    DRAFT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_default();
}

fn inherited() -> Of<'static> {
    Of(super::inherited_settings())
}

pub struct Of<'a>(pub &'a Settings);

macro_rules! rows {
    (
        [$($own:ident = $own_number:literal;)+]
        $($id:ident = $number:literal: $field:ident, $set:ident, $ty:ident, $settings:ident => $of:expr;)+
    ) => {
        pub mod ids {
            $(pub const $own: u32 = $own_number;)+
            $(pub const $id: u32 = $number;)+
        }

        impl Of<'_> {
            $(
                pub fn $field(&self) -> $ty {
                    let $settings = self.0;
                    $of
                }
            )+
        }

        #[derive(Default)]
        struct Draft {
            ray_traced: [Edit<bool>; 3],
            $($field: Edit<$ty>,)+
        }

        $(
            pub fn $field() -> $ty {
                match read(|draft| draft.$field) {
                    Edit::Keep => super::$field(),
                    Edit::Set(value) => value,
                    Edit::Reset => inherited().$field(),
                }
            }

            pub fn $set(value: $ty) {
                edit(ids::$id, |draft| draft.$field = Edit::Set(value));
            }
        )+

        pub fn reset_single(sid: u32) {
            edit(sid, |draft| draft.reset(sid));
            // A graphics row applies from the next launch: its reset goes to config.toml now, not through the draft.
            crate::jaxe_menu::graphics::sync_slider(sid, true);
            crate::jaxe_menu::graphics::reset(sid);
        }

        #[test]
        fn resetting_a_row_leaves_unrelated_draft_settings_untouched() {
            for sid in [$(ids::$id),+] {
                let mut draft = Draft { vsync_enabled: Edit::Set(false), ..Draft::default() };
                draft.reset(sid);
                $(assert_eq!(
                    matches!(draft.$field, Edit::Reset),
                    sid == ids::$id || (sid == ids::SID_FG_BACKEND && ids::$id == ids::SID_FG_MODE),
                    "resetting {sid} affected {}", stringify!($field),
                );)+
                if sid != ids::SID_VSYNC {
                    assert!(matches!(draft.vsync_enabled, Edit::Set(false)), "resetting {sid} changed pending VSync");
                }
            }
        }

        impl Draft {
            #[deny(unreachable_patterns)]
            fn reset(&mut self, sid: u32) {
                match sid {
                    ids::SID_ASPECT_RATIO => super::reset_aspect_ratio(),
                    ids::SID_OUT_RES => super::reset_output_res(),
                    ids::SID_RT_REFLECTIONS..=ids::SID_RT_SHADOWS => self.ray_traced[(sid - ids::SID_RT_REFLECTIONS) as usize] = Edit::Reset,
                    $(ids::$id => self.$field = Edit::Reset,)+
                    _ => (),
                }
                if sid == ids::SID_FG_BACKEND {
                    self.frame_gen_mode = Edit::Reset;
                }
            }

            fn apply(self) {
                for (i, part) in self.ray_traced.into_iter().enumerate() {
                    match part {
                        Edit::Keep => continue,
                        Edit::Set(value) => super::set_ray_traced(i, value, Write::Pick),
                        Edit::Reset => super::set_ray_traced(i, inherited_ray_traced(i), Write::Inherit),
                    }
                }
                $(match self.$field {
                    Edit::Keep => (),
                    // Explicit opacity can equal the current level's default but must survive a level change.
                    Edit::Set(value) if value == super::$field()
                        && (ids::$id != ids::SID_PERF_ALPHA || jaxe_gpu::hud::look().alpha.is_some()) => (),
                    Edit::Set(value) => {
                        super::$set(value, Write::Pick);
                    }
                    Edit::Reset => {
                        super::$set(inherited().$field(), Write::Inherit);
                    }
                })+
            }
        }
    };
}

rows! {
    [
        SID_OUT_RES = 2;
        SID_ASPECT_RATIO = 8;
        SID_RT_REFLECTIONS = 52;
        SID_RT_SHADOWS = 54;
    ]
    SID_WIN_MODE = 1: window_mode, set_window_mode, i32, s => i32::from(!s.display.fullscreen);
    SID_FPS_CAP = 3: frame_rate_interval, set_frame_rate_interval, Interval, s => s.display.frame_interval;
    SID_VSYNC = 4: vsync_enabled, set_vsync_enabled, bool, s => s.display.vsync;
    SID_GAMMA = 5: gamma, set_gamma, f32, s => s.display.gamma.map_or_else(engine::boot_gamma, |gamma| gamma.title() as f32);
    SID_FOV_THIRD_FOOT = 68: fov_third_foot, set_fov_third_foot, i32, s => fov(s.display.fov_third_person_foot);
    SID_FOV_THIRD_VEHICLE = 69: fov_third_vehicle, set_fov_third_vehicle, i32, s => fov(s.display.fov_third_person_vehicle);
    SID_FOV_FIRST_FOOT = 70: fov_first_foot, set_fov_first_foot, i32, s => fov(s.display.fov_first_person_foot);
    SID_FOV_FIRST_VEHICLE = 71: fov_first_vehicle, set_fov_first_vehicle, i32, s => fov(s.display.fov_first_person_vehicle);
    SID_HUD = 7: hud_scale, set_hud_scale, f32, s => s.display.hud_scale.get();
    SID_MINIMAP_ZOOM = 9: minimap_zoom, set_minimap_zoom, i32, s => s.display.minimap_zoom.get();
    SID_PERF_HUD = 59: perf_hud, set_perf_hud, i32, s => s.display.perf_hud as i32;
    SID_PERF_CORNER = 60: perf_hud_corner, set_perf_hud_corner, i32, s => s.display.perf_hud_corner as i32;
    SID_PERF_SCALE = 61: perf_hud_scale, set_perf_hud_scale, f32, s => s.display.perf_hud_scale;
    SID_PERF_ALPHA = 62: perf_hud_alpha, set_perf_hud_alpha, f32, s => alpha(s.display.perf_hud_alpha);
    SID_PERF_BACKGROUND = 63: perf_hud_background, set_perf_hud_background, f32, s => s.display.perf_hud_background;
    SID_UPS_ACTIVE = 10: upscaler_backend, set_upscaler_backend, i32, s => super::on_this_gpu(s.display.upscaler as i32);
    SID_UPS_QUAL = 11: upscaler_quality, set_upscaler_quality, i32, s => shared::quality_index(s.display.upscaler_quality);
    SID_FSR4_MODEL = 65: fsr4_model, set_fsr4_model, i32, s => s.display.fsr4_model.row();
    SID_DLSS_PRESET = 12: dlss_preset, set_dlss_preset, i32, s => super::model_index(s.display.dlss_preset, s.display.ray_reconstruction);
    SID_SHARPNESS = 13: fsr_sharpness, set_fsr_sharpness, f32, s => s.display.fsr_sharpness.get();
    SID_FG_BACKEND = 20: frame_gen_backend, set_frame_gen_backend, i32, s => supported_generation(s.display.frame_generation as i32);
    SID_FG_MODE = 19: frame_gen_mode, set_frame_gen_mode, i32, s => s.display.frame_generation_frames.get() as i32 - 2;
    SID_REFRESH_SLOTS = 73: refresh_slots, set_refresh_slots, bool, s => s.display.refresh_slots;
    SID_FRAME_START = 23: frame_start, set_frame_start, i32, s => super::available_frame_start(s.display.frame_start as i32);
    SID_TAA = 30: taa_mode, set_taa_mode, i32, s => s.display.anti_aliasing.map_or_else(engine::boot_taa, |aa| aa as i32);
    SID_MBLUR = 31: motion_blur, set_motion_blur, bool, s => super::picture_of(s).blur;
    SID_MBLUR_SCALE = 32: motion_blur_scale, set_motion_blur_scale, f32, s => super::picture_of(s).blur_scale;
    SID_LOD = 50: lod_scale, set_lod_scale, f32, s => super::picture_of(s).lod;
    SID_GRASS = 56: grass_lod, set_grass_lod, f32, s => super::picture_of(s).grass;
    SID_SMALL_OBJECTS = 57: small_objects, set_small_objects, i32, s => s.display.small_objects as i32;
    SID_TEX_DETAIL = 33: texture_detail, set_texture_detail, i32, s => i32::from(s.display.texture_detail.drop());
    SID_RAY_TRACING = 64: ray_tracing, set_ray_tracing, i32, s => s.display.ray_tracing as i32;
    SID_HDR_MODE = 34: hdr_mode, set_hdr_mode, i32, s => shared::hdr_mode_of(s.display.hdr);
    SID_ADAPTIVE_TRIGGERS = 58: adaptive_triggers, set_adaptive_triggers, bool, s => s.input.adaptive_triggers;
    SID_TRIGGER_STRENGTH = 74: trigger_strength, set_trigger_strength, f32, s => s.input.trigger_strength.get();
    SID_RUMBLE_STRENGTH = 75: rumble_strength, set_rumble_strength, f32, s => s.input.rumble_strength.get();
    SID_HAPTICS_STRENGTH = 76: haptics_strength, set_haptics_strength, f32, s => s.input.haptics_strength.get();
    SID_MOUSE_SENSITIVITY = 78: mouse_sensitivity, set_mouse_sensitivity, f32, s => s.input.mouse_sensitivity.get();
    SID_AIM_SENSITIVITY = 79: aim_sensitivity, set_aim_sensitivity, f32, s => s.input.mouse_aim_sensitivity.get();
    SID_LIGHT_BAR_COLOR = 80: light_bar_color, set_light_bar_color, i32, s => s.input.light_bar_color as i32;
    SID_LIGHT_BAR_LEVEL = 81: light_bar_level, set_light_bar_level, i32, s => s.input.light_bar_level as i32;
    SID_LIGHT_BAR_BRIGHTNESS = 67: light_bar_brightness, set_light_bar_brightness, f32, s => s.input.light_bar_brightness.get();
    SID_CONTROLLER_SPEAKER = 66: controller_speaker, set_controller_speaker, bool, s => s.audio.controller_speaker;
    SID_VIGNETTE = 48: vignette, set_vignette, bool, s => s.display.vignette;
    SID_COLOUR_FILTER = 82: colour_filter, set_colour_filter, bool, s => s.display.colour_filter;
    SID_EXPOSURE = 86: exposure, set_exposure, f32, s => s.display.exposure.get();
    SID_LENS_FLARE = 83: lens_flare, set_lens_flare, f32, s => s.display.lens_flare.get();
    SID_STARBURSTS = 84: starbursts, set_starbursts, f32, s => s.display.starbursts.get();
    SID_LENS_GHOSTS = 85: lens_ghosts, set_lens_ghosts, f32, s => s.display.lens_ghosts.get();
    SID_DOF = 49: depth_of_field, set_depth_of_field, bool, s => s.display.depth_of_field;
    SID_HEAT_HAZE = 51: heat_haze, set_heat_haze, bool, s => s.display.heat_haze;
    SID_RAIN_FIX = 90: rain_fix, set_rain_fix, bool, s => s.display.rain_fix;
    SID_TREE_LOD = 72: tree_lod_distance, set_tree_lod_distance, f32, s => s.display.tree_lod_distance.get() as f32;
    SID_SHOW_ADVANCED = 77: advanced_graphics, set_advanced_graphics, bool, s => s.display.advanced_graphics;
}

fn fov(degrees: Option<crate::settings::Fov>) -> i32 {
    degrees.map_or(0, crate::settings::Fov::get) as i32
}

fn inherited_ray_traced(part: usize) -> bool {
    super::ray_traced_of(&super::inherited_settings().display)[part]
}

pub fn ray_traced(part: usize) -> bool {
    match read(|d| d.ray_traced[part]) {
        Edit::Keep => super::ray_traced(part),
        Edit::Set(value) => value,
        Edit::Reset => inherited_ray_traced(part),
    }
}

pub fn set_ray_traced(part: usize, value: bool) {
    edit(ids::SID_RT_REFLECTIONS + part as u32, |d| d.ray_traced[part] = Edit::Set(value));
}

fn supported_generation(backend: i32) -> i32 {
    if gpu_caps::supported_fg_backends().contains(&backend) {
        backend
    } else {
        0
    }
}

pub fn generation() -> i32 {
    if super::supports_generation(upscaler_backend()) {
        frame_gen_backend()
    } else {
        0
    }
}

/// The highest multiplier index (frames shown a title frame, less 2) backend `fg` takes; 0: none but 2x.
pub fn multiplier_top(fg: i32) -> i32 {
    match FrameGeneration::at(fg) {
        FrameGeneration::Lite | FrameGeneration::Full | FrameGeneration::Xefg | FrameGeneration::ApexNr => 4,
        // AMD's with the FSR multi-frame generation shim: up to its frames a dispatch, plus the real one.
        FrameGeneration::Fsr => jaxe_gpu::vk::framegen::mfg::max().map_or(0, |max| max as i32 - 1),
        FrameGeneration::Off => 0,
    }
}

pub fn multiplier() -> i32 {
    let top = multiplier_top(generation());
    if top == 0 {
        return 0;
    }
    let value = match read(|d| d.frame_gen_mode) {
        Edit::Keep => super::selected_multiplier(),
        _ => frame_gen_mode(),
    };
    value.clamp(0, top)
}

pub fn quality_last() -> i32 {
    super::quality_limit(upscaler_backend())
}

pub fn quality() -> i32 {
    upscaler_quality().min(quality_last())
}

/// The frame rate cap's place on its slider.
pub fn cap_position() -> f32 {
    shared::slider_position(frame_rate_interval())
}

pub fn pick_cap(position: f32) {
    let picked = shared::slider_interval(position);
    let current = cap_position();
    if position != current && shared::slider_position(picked) != current {
        set_frame_rate_interval(picked);
    }
}

fn level() -> Level {
    Level::at(perf_hud())
}

fn alpha(value: Option<f32>) -> f32 {
    jaxe_gpu::hud::drawn_alpha(value)
}

pub fn opacity() -> f32 {
    if matches!(read(|d| d.perf_hud_alpha), Edit::Keep) {
        alpha(jaxe_gpu::hud::look().alpha)
    } else {
        perf_hud_alpha()
    }
}

pub fn perf_hud_shown() -> bool {
    level() != Level::Off
}

pub fn perf_hud_has_background() -> bool {
    !matches!(level(), Level::Off | Level::Mini)
}

fn preview_light_bar() {
    use jaxe_game::pad_effects::{self, LightBarBrightness, LightBarColor, LightBarLevel, LightBarPreview};

    let brightness = match read(|d| d.light_bar_brightness) {
        Edit::Set(value) => LightBarBrightness::new(super::on(value, LightBarBrightness::STEPS)),
        _ => LightBarBrightness::new(light_bar_brightness()),
    };
    if let (Some(&color), Some(&level), Ok(brightness)) = (
        LightBarColor::ALL.get(light_bar_color() as usize),
        LightBarLevel::ALL.get(light_bar_level() as usize),
        brightness,
    ) {
        pad_effects::preview_light_bar(Some(LightBarPreview { color, level, brightness }));
    }
}

pub fn finish() {
    let Some(draft) = DRAFT.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    let upscaler = (super::upscaler_backend(), super::upscaler_quality(), super::dlss_selection());
    let generation = (super::frame_gen_backend(), super::frame_gen_mode());
    let pacing = (super::frame_rate_interval(), super::vsync_enabled());
    let rays = (super::ray_tracing(), [0, 1, 2].map(super::ray_traced));
    draft.apply();
    jaxe_game::pad_effects::preview_light_bar(None);
    if rays != (super::ray_tracing(), [0, 1, 2].map(super::ray_traced)) {
        super::apply_ray_tracing();
    }
    if upscaler != (super::upscaler_backend(), super::upscaler_quality(), super::dlss_selection()) {
        ultrawide::ask_upscaler();
    }
    if generation != (super::frame_gen_backend(), super::frame_gen_mode()) {
        super::apply_generation();
    }
    if pacing != (super::frame_rate_interval(), super::vsync_enabled()) {
        engine::sync_gpu_pacing();
    }
}

#[test]
fn tree_lod_applies_on_exit_and_round_trips_independently_of_view_distance() {
    use crate::jaxe_menu::config;

    let world = config::lod_scale();
    let original = config::tree_lod_distance();
    let picked = config::picked_lod_scale();
    let old = config::PENDING.lock().unwrap().changes.remove(shared::TREE_LOD);
    // Apply just the draft. The display callbacks in finish need a running title.
    let apply = || {
        let pending = DRAFT.lock().unwrap().take().unwrap();
        pending.apply();
    };
    for (asked, expected) in [
        (0.25, 1.0),
        (1.25, 1.0),
        (1.5, 2.0),
        (9.75, 10.0),
        (20.0, 10.0),
    ] {
        config::set_tree_lod_distance(asked, Write::Pick);
        assert_eq!(config::tree_lod_distance(), expected);
    }
    for multiplier in 1..=10 {
        let previous = config::tree_lod_distance();
        let scale = multiplier as f32;
        begin();
        set_tree_lod_distance(scale);
        assert_eq!(tree_lod_distance(), scale);
        assert_eq!(config::tree_lod_distance(), previous);
        apply();
        assert_eq!(config::tree_lod_distance(), scale);
        assert_eq!(config::PENDING.lock().unwrap().changes[shared::TREE_LOD], Some(toml::Value::Integer(multiplier as i64)));
    }
    begin();
    reset_single(ids::SID_TREE_LOD);
    apply();
    assert_eq!(config::tree_lod_distance(), 1.0);
    let mut pending = config::PENDING.lock().unwrap();
    assert_eq!(pending.changes.remove(shared::TREE_LOD), Some(None));
    if let Some(value) = old {
        pending.changes.insert(shared::TREE_LOD, value);
    }
    crate::tree_lod::set(original);
    assert_eq!(config::lod_scale(), world);
    assert_eq!(config::picked_lod_scale(), picked);
}
