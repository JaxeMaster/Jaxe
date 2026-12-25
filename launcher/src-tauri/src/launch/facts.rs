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
    stock: Values,
    active: Values,
    /// The switches of the guide that are about this graphics card.
    hardware: Vec<&'static str>,
    profile: Profile,
}

/// What the choice *Profile* stands for now, row by row.
#[derive(Serialize)]
struct Profile {
    /// The console that runs.
    console: String,
    /// One of the row's choices; `console` where the game keeps that console's own value, and `monitor` for a scale that
    /// fits the monitor.
    values: Values,
}

type Values = serde_json::Map<String, serde_json::Value>;

pub fn read(ctx: &Ctx) -> Launch {
    let settings = ctx.settings();
    let around = surroundings(ctx, &settings);
    let hw = ctx.machine.for_rules(&settings);
    let now = plan_in(ctx, &hw, &settings, Run::Preview, None, &around);
    Launch {
        stock: known(&stock(ctx, &hw, &settings, &around).env),
        active: known(&now.env),
        hardware: about(&hw),
        profile: profile(ctx, &hw, settings, &around, now.suited),
        summary: now.summary,
    }
}

const PROFILE: &str = "Profile";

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
    suited: Suited,
) -> Profile {
    let reflections = settings.get("D_reflection_quality").to_owned();
    for row in rows_with_profile().filter(|row| row.key.starts_with("D_")) {
        settings.set(row.key, PROFILE);
    }
    // It scales the detail distance.
    settings.set("DrawDistance", "100%");
    let game = plan_in(ctx, hw, &settings, Run::Preview, None, around).game;
    // The one value that goes by another setting of the detail: `set_reflections`.
    let lighting = (reflections != PROFILE).then(|| {
        settings.set("D_reflection_quality", &reflections);
        plan_in(ctx, hw, &settings, Run::Preview, None, around).game
    });
    let text = |key: &str| {
        let light = key == "D_global_illumination_quality";
        let game = lighting.as_ref().filter(|_| light).unwrap_or(&game);
        game.text(key.trim_start_matches("D_"))
    };
    let value = |row: &Place| match row.key {
        "Console" => suited.console.to_owned(),
        "Resolution" => suited.resolution.to_owned(),
        "UpscaleQuality" if suited.quality == "Monitor" => "monitor".to_owned(),
        "UpscaleQuality" => suited.quality.to_owned(),
        "Upscaler" => suited.upscaler.to_owned(),
        "FrameRate" => suited.rate.to_owned(),
        // The engine's own when nothing is set.
        "D_exposure" => "0.0".to_owned(),
        key => match text(key) {
            "default" | "" => "console".to_owned(),
            own => as_choice(row, own).to_owned(),
        },
    };
    Profile {
        values: rows_with_profile()
            .map(|row| (row.key.to_owned(), value(&row).into()))
            .collect(),
        console: suited.runs,
    }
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
                let told = profile(&test.ctx, hw, settings.clone(), &around, suited);
                assert_eq!(told.values.len(), rows_with_profile().count());
                for row in rows_with_profile() {
                    let value = told.values[row.key].as_str().unwrap();
                    if value == "console" || value == "monitor" {
                        assert!(row.key.starts_with("D_") || row.key == "UpscaleQuality");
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
    }

    #[test]
    fn the_light_of_the_profile_goes_by_the_reflections_that_are_picked() {
        let test = testing::ctx("launch-profile-light");
        let hw = card(Gen::Rdna2, 8, 16);
        let around = Surroundings::default();
        for (reflections, light) in [("Profile", "medium"), ("ultra", "high"), ("low", "medium")] {
            let mut settings = test.ctx.settings();
            settings.set("D_reflection_quality", reflections);
            let plan = plan_in(&test.ctx, &hw, &settings, Run::Preview, None, &around);
            assert_eq!(plan.game.text("global_illumination_quality"), light);
            // What is picked for the light itself does not matter.
            for own in ["Profile", "low"] {
                settings.set("D_global_illumination_quality", own);
                let suited = plan_in(&test.ctx, &hw, &settings, Run::Preview, None, &around).suited;
                let told = profile(&test.ctx, &hw, settings.clone(), &around, suited);
                let told = told.values["D_global_illumination_quality"]
                    .as_str()
                    .unwrap();
                assert_eq!(without_star(told), light);
            }
        }
    }

    #[test]
    fn the_window_is_told_what_the_profile_stands_for_whatever_is_picked() {
        let test = testing::ctx("launch-profile-told");
        test.machine.set(card(Gen::Rdna3, 8, 16));
        let before = read(&test).profile;
        assert_eq!(before.values["D_volumetrics_quality"], "medium");
        assert_eq!(before.values["D_texture_detail"], "★ full");
        assert_eq!(before.values["D_particle_quality"], "console");
        assert_eq!(before.values["D_upscaler_sharpening"], "1.0");
        assert_eq!(before.console, "Series X");
        let picks = [
            ("D_volumetrics_quality", "high"),
            ("D_lod_scale", "0.5"),
            ("DrawDistance", "150%"),
            ("FrameRate", "120"),
            ("Upscaler", "XeSS"),
        ];
        test.ctx.change(&picks).unwrap();
        assert_eq!(read(&test).profile.values, before.values);
        // The console that is picked decides what the game keeps of its own.
        test.ctx.change(&[("Console", "Series S")]).unwrap();
        let after = read(&test).profile;
        assert_eq!(
            (after.console.as_str(), &after.values),
            ("Series S", &before.values)
        );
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
