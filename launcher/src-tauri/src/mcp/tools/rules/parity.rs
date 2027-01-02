//! The rules beside those of the window, through `tools/mcp-rules.mjs`, on many made-up settings.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde::Deserialize;
use serde_json::{Value, json};

use super::*;
use crate::hardware::Gen;
use crate::ini::Document;
use crate::testing;

const WORLDS: usize = 600;

/// The same row of numbers at every run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % end
    }

    fn one<'a, T: ?Sized>(&mut self, all: &[&'a T]) -> &'a T {
        all[self.below(all.len())]
    }
}

/// A value for a row: mostly one of its choices, sometimes what only a hand or an older version writes.
fn value(numbers: &mut Numbers, place: &Place) -> String {
    const SWITCHES: [&str; 4] = [
        "",
        "JAXE_VSYNC=1",
        "JAXE_VSYNC=1; jaxe_probe_opt=0",
        "XJAXE_PROBE_OPT=1",
    ];
    match (place.key, numbers.below(12)) {
        ("Extra", _) => numbers.one(&SWITCHES).to_owned(),
        ("Language", _) => {
            let languages = &schema().languages;
            languages[numbers.below(languages.len())].name.clone()
        }
        ("StreamBudget", 0) => "1650".to_owned(),
        ("StreamBudget", 1) => "0 MB".to_owned(),
        ("StreamBudget", 2) => "2050 mb".to_owned(),
        ("AmdNrQuickNr", 3..=5) => GONE.to_owned(),
        (_, 0) => "nonsense".to_owned(),
        (_, 1) => place.choices[numbers.below(place.choices.len())].to_uppercase(),
        (_, 2) => without_star(&place.choices[numbers.below(place.choices.len())]).to_owned(),
        _ => place.choices[numbers.below(place.choices.len())].clone(),
    }
}

fn world(numbers: &mut Numbers, ctx: &Arc<Ctx>) -> World {
    let mut file = String::new();
    // Few at a time, as most rules are about the defaults of the others.
    let often = 1 + numbers.below(4);
    for place in schema().places() {
        let is_linked = place.key.starts_with("AmdNr") || place.key.starts_with("Lens");
        if is_linked || numbers.below(often) == 0 {
            file += &format!("{}={}\n", place.key, value(numbers, &place));
        }
    }
    if numbers.below(4) == 0 {
        let size = &schema().ultrawide[numbers.below(schema().ultrawide.len())];
        file += &format!("Ultrawide={size}\n");
    }
    if numbers.below(3) == 0 {
        file += "D_reflection_quality=ultra\n";
    }
    let any = |numbers: &mut Numbers| numbers.below(2) == 0;
    let generations = [Gen::Rdna4, Gen::Rdna35, Gen::Rdna3, Gen::Rdna2, Gen::Other];
    World {
        ctx: ctx.clone(),
        settings: Settings::read(&Document::parse(&file)),
        hardware: Hardware {
            is_amd: any(numbers),
            generation: generations[numbers.below(generations.len())],
            ..Hardware::default()
        },
        engine: Selected {
            old: any(numbers),
            lens: any(numbers),
            flare: any(numbers),
        },
    }
}

type Row = (String, bool, bool, String, Vec<String>, bool);
type Saved = BTreeMap<String, String>;

#[derive(Deserialize)]
struct Window {
    worlds: Vec<Vec<Row>>,
    saves: Vec<(String, String, Saved, Saved)>,
}

fn window(worlds: &[World]) -> Window {
    let given: Vec<Value> = worlds
        .iter()
        .map(|world| {
            let values: Saved = world
                .settings
                .iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect();
            let hardware =
                json!({ "isAmd": world.hardware.is_amd, "generation": world.hardware.generation });
            json!({ "values": values, "hardware": hardware, "engine": world.engine })
        })
        .collect();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/mcp-rules.mjs");
    let mut node = Command::new("node")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("node, which builds the window, is needed to compare with it");
    let mut input = node.stdin.take().unwrap();
    input
        .write_all(json!(given).to_string().as_bytes())
        .unwrap();
    drop(input);
    let output = node.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn row(world: &World, place: &Place) -> Row {
    let used = world.usable(place);
    let is_visible = !matches!(used, Use::Hidden(_));
    let choices = world.choices(place);
    (
        place.key.to_owned(),
        is_visible,
        used == Use::Works,
        world.shown(place),
        choices.iter().map(ToString::to_string).collect(),
        world.is_changed(place),
    )
}

#[test]
fn the_rows_are_as_the_window_has_them() {
    let test = testing::ctx("mcp-rules");
    let mut numbers = Numbers(7);
    let worlds: Vec<_> = (0..WORLDS)
        .map(|_| world(&mut numbers, &test.ctx))
        .collect();
    let window = window(&worlds);
    assert_eq!(window.worlds.len(), WORLDS);
    let mut seen = [0; 3];
    for (world, rows) in worlds.iter().zip(window.worlds) {
        for (place, mut wanted) in schema().places().zip(rows) {
            // One that is not there cannot be used either.
            wanted.2 &= wanted.1;
            seen[usize::from(wanted.1) + usize::from(wanted.2)] += 1;
            assert_eq!(row(world, &place), wanted, "{:?}", world.settings);
        }
    }
    assert!(seen.iter().all(|count| *count > 500), "{seen:?}");
}

#[test]
fn a_choice_saves_what_it_saves_in_the_window() {
    let window = window(&[]);
    let defaults = Settings::read(&Document::parse(""));
    let saved = |changes: Changes| -> Saved {
        changes
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect()
    };
    assert!(window.saves.len() > 500);
    for (key, choice, own, all) in window.saves {
        let place = schema().places().find(|place| place.key == key).unwrap();
        assert_eq!(saved(own_changes(&place, &choice)), own, "{key} {choice}");
        assert_eq!(
            saved(picked(&place, &choice, &defaults)),
            all,
            "{key} {choice}"
        );
    }
}
