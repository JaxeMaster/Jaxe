//! What the window shows of the plan.

use serde::Serialize;

use crate::ctx::Ctx;
use crate::hardware::{Gen, Hardware};
use crate::pairs::Pairs;
use crate::schema::{Place, schema};
use crate::settings::Settings;

use super::picture::without_star;
use super::policy::is_mesh_guard_gpu;
use super::{Plan, Run, Suited, Surroundings, plan_in, surroundings};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Launch {
    /// The line in the dock.
    summary: String,
    /// The switches of the guide by name: what the launcher sets with every choice at its default, and with these. A
    /// switch it leaves out is missing.
    support: Vec<String>,
    stock: Values,
    active: Values,
    /// The switches of the guide that are about this graphics card.
    hardware: Vec<&'static str>,
    /// What the choice *Profile* stands for now, row by row: one of the row's choices, or a value between them. `game`
    /// where the game keeps its own and [`GAME`] does not have it.
    profile: Values,
}

type Values = serde_json::Map<String, serde_json::Value>;

pub fn read(ctx: &Ctx) -> Launch {
    let settings = ctx.settings();
    let around = surroundings(ctx, &settings);
    let hw = ctx.machine.for_rules(&settings);
    let now = plan_in(ctx, &hw, &settings, Run::Preview, None, &around);
    Launch {
        stock: known(&stock(ctx, &hw, &settings, &around).env),
        support: now
            .env
            .text("JAXE_SUPPORT_PACK")
            .split(',')
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect(),
        active: known(&now.env),
        hardware: about(&hw),
        profile: profile(ctx, &hw, settings, &around, &now.suited),
        summary: now.summary,
    }
}

const PROFILE: &str = "Profile";

/// The detail the game sets itself for the console it is told, as the engine reads it in a start of game version 1.0.2.1:
/// on Series X, Series S and PS5 Pro. Empty: not read yet. On Series X no size or frame rate changed one.
const GAME: [(&str, [&str; 3]); 13] = [
    ("texture_streaming_quality", ["medium", "low", "medium"]),
    ("lod_scale", ["1", "1", "1"]),
    ("grass_lod", ["1", "0.8", "1"]),
    ("small_cull_threshold", ["1", "1", "1"]),
    ("directional_shadow_quality", ["high", "medium", "low"]),
    ("reflection_quality", ["low", "low", "low"]),
    ("global_illumination_quality", ["medium", "medium", "high"]),
    ("rt_directional_shadows", ["low", "low", "high"]),
    ("rt_dynamic_shadows", ["on", "on", "on"]),
    // Above every choice of the row: `high` is 2.
    ("volumetrics_quality", ["4", "4", "4"]),
    ("particle_quality", ["medium", "medium", "medium"]),
    ("hair_gpu_memory_budget", ["high", "low", "high"]),
    ("motion_blur", ["on", "on", "on"]),
];

fn own_of_the_game(name: &str, console: &str) -> &'static str {
    let column = ["Series X", "Series S", "PS5 Pro"]
        .iter()
        .position(|own| own.eq_ignore_ascii_case(console));
    let row = GAME.iter().find(|(own, _)| *own == name);
    match (row, column) {
        (Some((_, values)), Some(column)) if !values[column].is_empty() => values[column],
        // The engine's own option, at the full size for every console.
        _ if name == "texture_detail" => "full",
        _ => "game",
    }
}

/// The scale the engine takes without a pick, `JAXE_MATCH_MONITOR`: the picture stays 1920 wide, or half the size where
/// that is no scale it has.
fn monitor_scale(width: u32) -> String {
    match width {
        1920 => "Native".to_owned(),
        1921..3840 => format!("{:.0}%", 192_000.0 / f64::from(width)),
        _ => "Performance".to_owned(),
    }
}

fn rows_with_profile() -> impl Iterator<Item = Place<'static>> {
    let has_it = |row: &Place| row.choices.iter().any(|choice| choice == PROFILE);
    schema().places().filter(has_it)
}

/// `suited` is from the plan for the settings as they are. The detail is read from a plan in which it follows the
/// profile, with the rest as it is: the console decides some of it.
fn profile(
    ctx: &Ctx,
    hw: &Hardware,
    mut settings: Settings,
    around: &Surroundings,
    suited: &Suited,
) -> Values {
    // The engine runs the light on High with these reflections: `set_reflections`.
    let full_reflections = settings.is("D_reflection_quality", "ultra");
    for row in rows_with_profile().filter(|row| row.key.starts_with("D_")) {
        settings.set(row.key, PROFILE);
    }
    // It scales the detail distance.
    settings.set("DrawDistance", "100%");
    let game = plan_in(ctx, hw, &settings, Run::Preview, None, around).game;
    let value = |row: &Place| match row.key {
        "Console" => suited.console.to_owned(),
        "Resolution" => suited.resolution.to_owned(),
        "UpscaleQuality" if suited.quality == "Monitor" => monitor_scale(around.screen.width),
        "UpscaleQuality" => suited.quality.to_owned(),
        "Upscaler" => suited.upscaler.to_owned(),
        "FrameRate" => suited.rate.to_owned(),
        // The engine's own when nothing is set.
        "D_exposure" => "0.0".to_owned(),
        "D_global_illumination_quality" if full_reflections => as_choice(row, "high").to_owned(),
        key => {
            let name = key.trim_start_matches("D_");
            let own = match game.text(name) {
                "default" | "" => own_of_the_game(name, &suited.runs),
                own => own,
            };
            as_choice(row, own).to_owned()
        }
    };
    rows_with_profile()
        .map(|row| (row.key.to_owned(), value(&row).into()))
        .collect()
}

/// The value as the row has it: `1.0` for `1`, and with the star of the best choice.
fn as_choice<'a>(row: &Place<'a>, value: &'a str) -> &'a str {
    let number = |text: &str| text.parse::<f64>().ok();
    let same = |choice: &&String| {
        let choice = without_star(choice);
        choice.eq_ignore_ascii_case(value)
            || number(value).is_some_and(|own| number(choice) == Some(own))
    };
    row.choices.iter().find(same).map_or(value, String::as_str)
}

fn stock(ctx: &Ctx, hw: &Hardware, settings: &Settings, around: &Surroundings) -> Plan {
    let mut stock = Settings::read(&crate::ini::Document::parse(""));
    stock.set("GameDir", settings.get("GameDir"));
    plan_in(ctx, hw, &stock, Run::Preview, None, around)
}

/// Only what the guide lists: other switches can hold paths.
fn known(env: &Pairs) -> Values {
    let names = schema().switches.iter().map(|switch| switch.name.as_str());
    names
        .filter_map(|name| Some((name.to_owned(), env.get(name)?.into())))
        .collect()
}

/// `$swHwSet`.
fn about(hw: &Hardware) -> Vec<&'static str> {
    let radeon = matches!(hw.generation, Gen::Rdna2 | Gen::Rdna3 | Gen::Rdna4);
    [
        ("JAXE_GUARD_MESH_INDIRECT", is_mesh_guard_gpu(hw)),
        ("JAXE_OWNED_SLAB", hw.generation == Gen::Rdna3),
        ("JAXE_HEAP_FIRST_LANE", radeon),
        ("JAXE_MESH_COUNTS", radeon),
        ("JAXE_LOAD_RESET", hw.vram_gb < 12),
    ]
    .into_iter()
    .filter_map(|(name, applies)| applies.then_some(name))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::Screen;
    use crate::testing;

    #[test]
    fn the_guide_sees_what_the_settings_change_and_what_is_stock() {
        let test = testing::ctx("launch-facts");
        let before = read(&test);
        assert!(!before.summary.is_empty());
        assert_eq!(before.stock, before.active);
        let changes = [("VSync", "On"), ("Extra", "JAXE_FEED_DIRECT=0;JAXE_OWN=1")];
        test.ctx.change(&changes).unwrap();
        let after = read(&test);
        assert_eq!(after.stock, before.stock);
        assert_eq!(after.active["JAXE_FEED_DIRECT"], "0");
        assert_eq!(after.active["JAXE_VSYNC"], "1");
        assert!(
            !after.active.contains_key("JAXE_OWN"),
            "only what the guide lists"
        );
    }

    #[test]
    fn no_folder_and_no_tester_key_reaches_the_window() {
        let test = testing::ctx("launch-private");
        test.file("jaxe/bin/jaxe-rx6000.exe", "MZ");
        test.machine.set(Hardware {
            generation: Gen::Rdna2,
            is_amd: true,
            vram_gb: 12,
            ..Hardware::default()
        });
        let key = "jxt_0123456789abcdef0123";
        test.ctx
            .change(&[("TesterKey", key), ("Mods", "On"), ("ModMenu", "On")])
            .unwrap();
        let shown = serde_json::to_string(&read(&test)).unwrap();
        assert!(!shown.contains(key));
        let folder = test.dir().file_name().unwrap().to_str().unwrap().to_owned();
        assert!(!shown.contains(&folder), "{shown}");
    }

    #[test]
    fn only_a_polaris_card_has_its_switch_in_the_guide() {
        let test = testing::ctx("launch-polaris");
        let shown = |generation, gpu: &str, extra: &str| {
            test.machine.set(Hardware {
                gpu: gpu.to_owned(),
                generation,
                is_amd: true,
                vram_gb: 8,
                ram_gb: 16,
                ..Hardware::default()
            });
            test.ctx.change(&[("Extra", extra)]).unwrap();
            let now = read(&test);
            let value = |values: &Values| values.get("JAXE_POLARIS_AUTO").cloned();
            (value(&now.stock), value(&now.active), now.summary)
        };
        let (stock, active, summary) = shown(Gen::Polaris, "AMD Radeon RX 580", "");
        assert_eq!((stock, active), (Some("1".into()), Some("1".into())));
        assert!(
            summary.starts_with("RX 400/500 (lighter)  |  Series S"),
            "{summary}"
        );
        let off = "JAXE_POLARIS_AUTO=0";
        let (stock, active, summary) = shown(Gen::Polaris, "AMD Radeon RX 580", off);
        assert_eq!((stock, active), (Some("1".into()), Some("0".into())));
        assert!(
            summary.starts_with("RX 400/500 (lighter)  |  Series X"),
            "{summary}"
        );
        // Copied from another PC.
        let (stock, active, _) = shown(Gen::Rdna2, "AMD Radeon RX 6600", off);
        assert_eq!((stock, active), (None, None));
    }

    /// A PC of a tier, and what the window is told about *Profile* there.
    fn card(generation: Gen, vram_gb: u32, ram_gb: u32) -> Hardware {
        Hardware {
            generation,
            is_amd: generation != Gen::Other,
            vram_gb,
            ram_gb,
            threads: 16,
            ..Hardware::default()
        }
    }

    #[test]
    fn picking_what_the_profile_stands_for_changes_nothing() {
        let test = testing::ctx("launch-profile-same");
        let cards = [
            card(Gen::Rdna4, 16, 32),
            card(Gen::Rdna2, 12, 32),
            card(Gen::Rdna3, 8, 16),
            card(Gen::Polaris, 8, 16),
            card(Gen::Other, 24, 64),
        ];
        let screens = [(1920, 1080), (2560, 1440), (3840, 2160), (3440, 1440)];
        let mut compared = 0;
        let mut seen = std::collections::BTreeSet::new();
        for (hw, console) in cards.iter().flat_map(|hw| {
            let consoles = ["Profile", "Series S", "PS5 Pro"];
            consoles.map(|console| (hw, console))
        }) {
            for (width, height) in screens {
                let around = Surroundings {
                    screen: Screen { width, height },
                    ..Surroundings::default()
                };
                let mut settings = test.ctx.settings();
                settings.set("Console", console);
                let game = |settings: &Settings| {
                    let plan = plan_in(&test.ctx, hw, settings, Run::Preview, None, &around);
                    (plan.game, plan.summary)
                };
                let before = game(&settings);
                let suited = plan_in(&test.ctx, hw, &settings, Run::Preview, None, &around).suited;
                let told = profile(&test.ctx, hw, settings.clone(), &around, &suited);
                assert_eq!(told.len(), rows_with_profile().count());
                for row in rows_with_profile() {
                    let value = told[row.key].as_str().unwrap();
                    // No pick of the launcher: the game's own value, and the engine's own scale.
                    let left = if row.key == "UpscaleQuality" {
                        suited.quality == "Monitor"
                    } else {
                        let name = row.key.trim_start_matches("D_");
                        before.0.text(name) == "default" && row.key.starts_with("D_")
                    };
                    if left {
                        seen.insert(format!("{} {}: {value}", suited.runs, row.key));
                        continue;
                    }
                    assert!(
                        row.choices.iter().any(|c| c == value),
                        "{}: {value}",
                        row.key
                    );
                    if row.key == "Console" && console != "Profile" {
                        continue;
                    }
                    let mut picked = settings.clone();
                    picked.set(row.key, value);
                    let mut after = game(&picked);
                    // Written out, it is the same as leaving the line out or `1`.
                    if row.key == "D_exposure" {
                        assert_eq!(after.0.remove("exposure").as_deref(), Some("0.0"));
                    }
                    if row.key == "D_upscaler_sharpening" {
                        assert_eq!(after.0.text("upscaler_sharpening"), "1.0");
                        after.0.set("upscaler_sharpening", "1");
                    }
                    assert_eq!(after, before, "{} {value} {console} {hw:?}", row.key);
                    compared += 1;
                }
            }
        }
        assert!(compared > 500, "{compared}");
        for own in [
            "PS5 Pro D_global_illumination_quality: ★ high",
            "PS5 Pro D_grass_lod: 1",
            "Series S D_grass_lod: 0.8",
            "Series X D_grass_lod: 1",
            "Series X UpscaleQuality: 56%",
            "Series X UpscaleQuality: 75%",
            "Series X UpscaleQuality: Native",
            "Series X UpscaleQuality: Performance",
        ] {
            assert!(seen.contains(own), "{own} is not in {seen:?}");
        }
    }

    #[test]
    fn the_light_of_the_profile_goes_by_the_reflections_that_are_picked() {
        let test = testing::ctx("launch-profile-light");
        let around = Surroundings::default();
        for vram_gb in [8, 16] {
            let hw = card(Gen::Rdna2, vram_gb, 16);
            for (reflections, light) in
                [("Profile", "medium"), ("ultra", "high"), ("low", "medium")]
            {
                let mut settings = test.ctx.settings();
                settings.set("D_reflection_quality", reflections);
                let plan = plan_in(&test.ctx, &hw, &settings, Run::Preview, None, &around);
                // Only the lighter tier writes it. With more memory the game keeps its own.
                let written = if vram_gb == 8 { light } else { "default" };
                assert_eq!(plan.game.text("global_illumination_quality"), written);
                // What is picked for the light itself does not matter.
                for own in ["Profile", "low"] {
                    settings.set("D_global_illumination_quality", own);
                    let plan = plan_in(&test.ctx, &hw, &settings, Run::Preview, None, &around);
                    let told = profile(&test.ctx, &hw, settings.clone(), &around, &plan.suited);
                    let told = told["D_global_illumination_quality"].as_str().unwrap();
                    assert_eq!(without_star(told), light);
                }
            }
        }
    }

    #[test]
    fn the_window_is_told_what_the_profile_stands_for_whatever_is_picked() {
        let test = testing::ctx("launch-profile-told");
        test.machine.set(card(Gen::Rdna3, 8, 16));
        let before = read(&test).profile;
        assert_eq!(before["D_volumetrics_quality"], "medium");
        assert_eq!(before["D_texture_detail"], "★ full");
        assert_eq!(before["D_particle_quality"], "medium");
        assert_eq!(before["D_upscaler_sharpening"], "1.0");
        let picks = [
            ("D_volumetrics_quality", "high"),
            ("D_lod_scale", "0.5"),
            ("DrawDistance", "150%"),
            ("FrameRate", "120"),
            ("Upscaler", "XeSS"),
        ];
        test.ctx.change(&picks).unwrap();
        assert_eq!(read(&test).profile, before);
    }

    #[test]
    fn the_console_that_is_picked_decides_what_the_game_keeps_of_its_own() {
        let test = testing::ctx("launch-profile-console");
        test.machine.set(card(Gen::Rdna4, 16, 32));
        let told = |console, key: &str| {
            test.ctx.change(&[("Console", console)]).unwrap();
            read(&test).profile[key].as_str().unwrap().to_owned()
        };
        for (key, series_x, pro) in [
            ("D_texture_detail", "★ full", "★ full"),
            ("D_rt_directional_shadows", "low", "high"),
            ("D_volumetrics_quality", "4", "4"),
            ("D_motion_blur", "off", "on"),
        ] {
            assert_eq!(told("Profile", key), series_x);
            assert_eq!(told("PS5 Pro", key), pro);
        }
        assert_eq!(told("Series S", "D_particle_quality"), "medium");
        assert_eq!(told("Series S", "D_motion_blur"), "off");
    }

    #[test]
    fn series_s_and_ps5_pro_show_values_of_their_own() {
        let test = testing::ctx("launch-profile-measured");
        test.machine.set(card(Gen::Rdna4, 16, 32));
        for (console, key, own) in [
            // Between two choices of the row.
            ("Series S", "D_grass_lod", "0.8"),
            ("Series S", "D_texture_streaming_quality", "low"),
            ("PS5 Pro", "D_directional_shadow_quality", "low"),
            ("PS5 Pro", "D_texture_streaming_quality", "medium"),
        ] {
            test.ctx.change(&[("Console", console)]).unwrap();
            let told = read(&test).profile;
            assert_eq!(told[key], own, "{console} {key}");
        }
    }

    #[test]
    fn the_values_of_the_game_are_of_rows_the_profile_has() {
        for (name, _) in GAME {
            let key = format!("D_{name}");
            assert!(rows_with_profile().any(|row| row.key == key), "{key}");
        }
    }

    #[test]
    fn the_switches_about_a_card_are_marked() {
        let card = |generation, vram_gb| {
            about(&Hardware {
                generation,
                vram_gb,
                ..Hardware::default()
            })
        };
        assert_eq!(card(Gen::Other, 24), Vec::<&str>::new());
        assert_eq!(
            card(Gen::Rdna4, 16),
            ["JAXE_HEAP_FIRST_LANE", "JAXE_MESH_COUNTS"]
        );
        assert!(card(Gen::Rdna3, 8).contains(&"JAXE_OWNED_SLAB"));
        assert!(card(Gen::Rdna3, 8).contains(&"JAXE_LOAD_RESET"));
    }
}
