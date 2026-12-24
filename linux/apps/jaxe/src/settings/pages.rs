//! The launcher's settings pages, named, ordered and filled as in the Windows launcher. F10 lists
//! its rows itself; only the launcher reads this table.

use super::layout;

type Section = (&'static str, &'static [&'static str]);

/// The pages in the sidebar's order, each with its sections and their keys.
const PAGES: &[(&str, &[Section])] = &[
    ("Graphics", &[
        ("Picture", &[
            "title.console", "graphics.preset", "display.output", "display.aspect_ratio", "display.render_scale",
            "display.fov_third_person_foot", "display.fov_third_person_vehicle", "display.fov_first_person_foot",
            "display.fov_first_person_vehicle", "display.gamma", "display.hdr", "display.hdr_peak", "display.hdr_ui_white",
            "display.vsync",
        ]),
        ("Upscaling", &[
            "display.upscaler", "display.fsr4_model", "display.upscaler_quality", "display.dlss_preset",
            "display.ray_reconstruction", "display.ray_regeneration", "display.anti_aliasing",
        ]),
        ("Frame rate", &[
            "display.frame_interval", "display.frame_latency", "display.paused_fps", "display.loading_fps",
            "display.background_fps",
        ]),
        ("Memory and stability", &["run.keep_free", "run.compile_keep_free", "run.swap_max"]),
    ]),
    ("Detail", &[
        ("Textures and world", &[
            "display.texture_detail", "display.texture_filtering", "graphics.lod_scale", "graphics.grass_lod",
            "display.tree_lod_distance", "display.crowd_density", "display.traffic_density", "display.small_objects",
        ]),
        ("Lighting and shadows", &[
            "display.load_ray_tracing", "display.ray_tracing", "display.ray_traced_reflections",
            "display.ray_traced_lighting", "display.ray_traced_shadows", "display.radiance_cache",
            "display.sun_shadow_cascades",
        ]),
        ("Camera and picture", &[
            "graphics.motion_blur", "graphics.motion_blur_scale", "display.vignette", "display.depth_of_field",
            "display.heat_haze", "display.rain_fix", "display.lens_flare", "display.starbursts", "display.lens_ghosts",
            "display.exposure", "display.colour_filter", "display.fsr_sharpness",
        ]),
        ("Advanced", &["display.advanced_graphics"]),
    ]),
    ("Frame generation", &[
        ("Frame generation", &[
            "display.frame_generation", "display.frame_generation_frames", "display.fsr_paced", "display.mfg_lean",
            "display.mfg_decisive", "display.frame_generation_guard", "display.refresh_slots", "display.frame_start",
            "display.frame_warp",
        ]),
    ]),
    ("Controls", &[
        ("Input", &["input.keyboard_mouse", "input.key_binds", "title.first_person"]),
        ("Mouse", &["input.mouse_sensitivity", "input.mouse_aim_sensitivity", "input.mouse_invert_y", "input.vehicle_auto_centre", "input.mouse_tune"]),
        ("Controller", &[
            "input.adaptive_triggers", "input.trigger_strength", "input.rumble_strength", "input.haptics_strength",
            "audio.controller_speaker", "input.light_bar_color", "input.light_bar_level", "input.light_bar_brightness",
            "input.controller_icons", "input.background_gamepad",
        ]),
        ("Controller buttons", &[
            "input.buttons.a", "input.buttons.b", "input.buttons.x", "input.buttons.y", "input.buttons.lb",
            "input.buttons.rb", "input.buttons.lt", "input.buttons.rt", "input.buttons.ls", "input.buttons.rs",
            "input.buttons.view", "input.buttons.menu", "input.buttons.up", "input.buttons.down", "input.buttons.left",
            "input.buttons.right",
        ]),
    ]),
    ("System", &[
        ("Game", &["game", "title.add_ons", "audio.mute", "audio.speakers"]),
        ("Game window and overlay", &[
            "display.fullscreen", "display.monitor", "display.window_system", "display.perf_hud",
            "display.perf_hud_corner", "display.perf_hud_scale", "display.perf_hud_alpha",
            "display.perf_hud_background", "display.hud_scale", "display.hud_placement", "display.minimap_zoom",
            "title.skip_bink", "title.splash", "title.menu", "title.achievement_popups", "display.hud",
            "display.hud_config",
        ]),
        ("Shaders", &["run.precompile", "run.shader_cache", "run.warm_objects", "display.fast_shaders"]),
        ("Discord", &["discord.status"]),
        ("Diagnostics", &["run.performance_history", "title.affinity"]),
        ("Folders", &["paths.saves", "paths.cache", "paths.logs", "paths.deps"]),
    ]),
];

/// The page's place in the sidebar; one the table does not name (a diagnostic group) comes last.
pub fn order(page: &str) -> usize {
    PAGES.iter().position(|(name, _)| *name == page).unwrap_or(PAGES.len())
}

/// The page and section that show `key`, and its place: its section's index in the page, then its own.
/// The game's own graphics settings follow Detail's sections, and a key the table misses still shows, on System.
/// None for a key the layout leaves out too (a diagnostic one).
pub fn find(key: &str) -> Option<(&'static str, &'static str, (usize, usize))> {
    for (page, sections) in PAGES {
        for (index, (section, keys)) in sections.iter().enumerate() {
            if let Some(at) = keys.iter().position(|own| *own == key) {
                return Some((page, section, (index, at)));
            }
        }
    }
    let (row, (section, at)) = layout::find(key)?;
    let page = if row.advanced { "Detail" } else { "System" };
    Some((page, row.section, (100 + section, at)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings;

    #[test]
    fn every_launcher_setting_is_placed_once_by_the_table() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config.toml");
        std::fs::write(&file, "").unwrap();
        let entries = settings::resolve(Some(&file), None, &[]).unwrap().entries();
        let placed: Vec<&str> = PAGES.iter().flat_map(|(_, sections)| sections.iter()).flat_map(|(_, keys)| keys.iter().copied()).collect();
        for key in &placed {
            assert!(entries.iter().any(|entry| entry.key == *key), "{key} is not a setting");
            assert_eq!(placed.iter().filter(|other| other == &key).count(), 1, "{key} shows twice");
        }
        let missing: Vec<&String> = entries
            .iter()
            .filter(|entry| !entry.diagnostic && !placed.contains(&entry.key.as_str()))
            .filter(|entry| layout::find(&entry.key).is_none_or(|(row, _)| row.ui != layout::Ui::Hidden && !row.advanced))
            .map(|entry| &entry.key)
            .collect();
        assert!(missing.is_empty(), "no page for {missing:?}");
    }
}
