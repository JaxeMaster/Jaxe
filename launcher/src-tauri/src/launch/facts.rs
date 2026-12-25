//! What the window shows of the plan.

use serde::Serialize;

use crate::ctx::Ctx;
use crate::hardware::{Gen, Hardware};
use crate::pairs::Pairs;
use crate::schema::schema;
use crate::settings::Settings;

use super::policy::is_mesh_guard_gpu;
use super::{Plan, Run, Surroundings, plan_in, surroundings};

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
        summary: now.summary,
    }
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
