use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::flicker::{Card, Choice};
use super::*;
use crate::hardware::Gen;
use crate::pairs::Pairs;
use crate::testing::{self, Test};

// ---- the same situations through the code of jaxe.ps1 (tools/fixes.ps1) ----

/// Picks from lists, always the same ones.
struct Picker(u64);

impl Picker {
    fn number(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % below
    }

    fn of<T: Copy>(&mut self, list: &[T]) -> T {
        list[self.number(list.len())]
    }

    fn often(&mut self) -> bool {
        self.number(4) != 0
    }
}

struct Case {
    settings: Settings,
    hardware: Hardware,
    plan: Plan,
    old_engine: bool,
    relay: &'static str,
    trial: Option<String>,
    running: bool,
    last: Option<Session>,
    shown: Option<String>,
    /// Also click every button of every fix.
    click: bool,
}

const LOOKED_AT: [&str; 9] = [
    "Extra",
    "FlickerProtection",
    "FlickerSaved",
    "D_rt_directional_shadows",
    "D_rt_dynamic_shadows",
    "D_directional_shadow_quality",
    "CrashFix",
    "CompileThreads",
    "CrashData",
];

const SWITCHES: [&str; 24] = [
    "",
    "JAXE_A=1; JAXE_VSYNC=1",
    "jaxe_vsync = 1;JAXE_VSYNC=1",
    "JAXE_VSYNC=0;JAXE_VSYNC=1",
    "JAXE_VSYNC_X=1",
    "JAXE_RADEON_LIGHTING=1",
    "X; JAXE_RADEON_LIGHTING=0",
    "JAXE_NVIDIA_MESH_GUARD=1",
    "JAXE_NVIDIA_MESH_GUARD=0;;X",
    "JAXE_ASTRA_RETICLE_RELAY=1",
    "JAXE_ASTRA_RETICLE_RELAY=0",
    "JAXE_ASTRA_RETICLE_RELAY",
    "JAXE_LEAVE_OUT=11276d0c8bbe180a",
    "JAXE_LEAVE_OUT=aa, 11276D0C8BBE180A ,bb;JAXE_NO_MODS=1",
    "JAXE_LEAVE_OUT=aa;JAXE_LEAVE_OUT=11276d0c8bbe180a",
    "jaxe_leave_out=11276d0c8bbe180a,,;Y=2",
    "JAXE_APU_WORKERS=1;JAXE_DSP_THREAD=1;JAXE_SOUND_PACERS=16",
    "JAXE_APU_WORKERS=1;JAXE_DSP_THREAD=1",
    "JAXE_HEAP_NONUNIFORM=ON;JAXE_BARRIER_DEDUP=0",
    "JAXE_AMD_LEAVE_OUT=06a8af4c912176a2,d36148c34da53e8c",
    "JAXE_AMD_LEAVE_OUT=default",
    "JAXE_STREAM_FLOOR_MB=3600;JAXE_ALIAS_SHARE=0;JAXE_LAZY_COMPUTE=0",
    "A=b=c;JAXE_NO_MODS= 1 ;",
    "JAXE_LEAVE_OUT=;JAXE_NO_MODS",
];

fn case(pick: &mut Picker) -> Case {
    let mut settings = Settings::read(&Default::default());
    let extra = pick.of(&SWITCHES);
    assert_eq!(extra, extra.trim(), "as a file has it");
    for (key, values) in [
        ("Extra", &[extra][..]),
        ("FlickerProtection", &["Auto", "Auto", "aggressive", "Off"]),
        (
            "D_rt_directional_shadows",
            &["Profile", "Profile", "Profile", "★ medium", "off"],
        ),
        ("D_rt_dynamic_shadows", &["Profile", "Profile", "★ low"]),
        (
            "D_directional_shadow_quality",
            &["Profile", "★ Profile", "high"],
        ),
        ("CrashFix", &["Auto", "on (all AMD cards)", "Off"]),
        ("CompileThreads", &["Auto", "Fewer"]),
        ("CrashData", &["Off", "On"]),
    ] {
        settings.set(key, pick.of(values));
    }
    // What the player set ends up in the plan, and what a card gets by itself is there too.
    let mut env = Pairs::default();
    for entry in extra.split(';') {
        if let Some((name, value)) = entry.split_once('=') {
            env.set(name.trim(), value.trim());
        }
    }
    for (name, value) in [
        ("JAXE_RADEON_LIGHTING", "1"),
        ("JAXE_NVIDIA_MESH_GUARD", "1"),
        ("JAXE_HOST_MAX_WAVE", "32"),
        ("JAXE_BARRIER_DEDUP", "0"),
        ("JAXE_LEAVE_OUT", "aa , 11276d0c8bbe180a"),
    ] {
        if !env.contains(name) && pick.number(6) == 0 {
            env.set(name, value);
        }
    }
    let mut game = Pairs::default();
    if pick.number(5) == 0 {
        game.set("global_illumination_quality", pick.of(&["low", "high"]));
        game.set("full_size_reflections", pick.of(&["on", "off"]));
    }
    // Now and then something flicker protection is not for.
    let gpu = if pick.number(10) == 0 {
        pick.of(&["", "(??)"])
    } else {
        pick.of(&[
            "AMD Radeon RX 9070 XT",
            "AMD Radeon(TM) RX 7900",
            "NVIDIA GeForce RTX 5070",
        ])
    };
    let generation = if pick.number(10) == 0 {
        pick.of(&[Gen::Other, Gen::Polaris])
    } else {
        pick.of(&[Gen::Rdna2, Gen::Rdna3, Gen::Rdna35, Gen::Rdna4, Gen::Rdna4])
    };
    let console = if pick.number(10) == 0 {
        pick.of(&["series-s", "series-x-4k"])
    } else {
        pick.of(&["series-x", "ps5-pro"])
    };
    let hardware = Hardware {
        gpu: gpu.into(),
        generation,
        is_amd: pick.number(8) != 0,
        vram_gb: pick.of(&[8, 16]),
        ..Hardware::default()
    };
    let plan = Plan {
        env,
        cmd: vec!["--console".into(), console.into()],
        game,
        flicker_engine: if pick.number(8) != 0 {
            "0f1e2d3c".into()
        } else {
            String::new()
        },
        nvidia_mesh_available: pick.of(&[true, false]),
        lighting_available: pick.often(),
        lighting_default: pick.of(&[true, false]),
        lighting_conflicts: pick
            .of(&[&[][..], &["JAXE_A"], &["JAXE_A", "JAXE_B"]])
            .iter()
            .map(|name| (*name).to_owned())
            .collect(),
        ..Plan::default()
    };
    let mut case = Case {
        settings,
        hardware,
        plan,
        old_engine: pick.number(6) == 0,
        relay: pick.of(&["", "", " Auto ", "0", "Extended", "off"]),
        trial: None,
        running: pick.number(6) == 0,
        last: None,
        shown: None,
        click: pick.number(6) == 0,
    };
    // The keys that fit are long: they come from the test itself.
    let Some(test) = case.test() else {
        return case;
    };
    let one = |pick: &mut Picker| {
        pick.of(&[test.key.as_str(), test.key.as_str(), "v1-other"])
            .to_owned()
    };
    case.shown = Some(one(pick));
    let saved = ["", "", "a;b", "a;{};b", "{}"][pick.number(5)].replace("{}", &one(pick));
    case.settings.set("FlickerSaved", &saved);
    if pick.number(3) == 0 {
        case.trial = Some(one(pick));
    }
    if pick.often() {
        case.last = Some(Session {
            key: one(pick),
            state: pick.of(&["base", "trial", "trial", "saved"]).into(),
            repeated_dips: pick.of(&[true, false]),
        });
    }
    case
}

impl Case {
    fn test(&self) -> Option<flicker::Test> {
        flicker::test(
            &self.hardware,
            &self.settings,
            &self.plan,
            self.trial.as_deref(),
        )
    }

    fn input(&self) -> Value {
        let table = |pairs: &Pairs| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_owned(), json!(v)))
                .collect::<serde_json::Map<_, _>>()
        };
        let Self {
            hardware: hw, plan, ..
        } = self;
        json!({
            "hw": { "IsAMD": hw.is_amd, "Gen": hw.generation, "Gpu": hw.gpu, "VramGB": hw.vram_gb },
            // Only what the page looks at: the script goes through them many times.
            "set": self.settings.iter().filter(|(k, _)| LOOKED_AT.contains(k)).map(|(k, v)| (k.to_owned(), json!(v))).collect::<serde_json::Map<_, _>>(),
            "launch": {
                "Env": table(&plan.env), "Game": table(&plan.game), "Cmd": plan.cmd, "FlickerEngine": plan.flicker_engine,
                "LightingAvailable": plan.lighting_available, "LightingDefault": plan.lighting_default,
                "LightingConflicts": plan.lighting_conflicts, "NvidiaMeshAvailable": plan.nvidia_mesh_available,
            },
            "old": self.old_engine, "relay": self.relay, "trial": self.trial, "running": self.running,
            "session": self.last.as_ref().map(|l| json!({ "key": l.key, "state": l.state, "dips": l.repeated_dips })),
            "shown": self.shown, "click": self.click,
        })
    }

    /// What tools/fixes.ps1 writes for it.
    fn result(&self) -> Value {
        let list = list::list(&list::Now {
            settings: &self.settings,
            hardware: &self.hardware,
            plan: &self.plan,
            old_engine: self.old_engine,
            relay: self.relay,
        });
        let test = self.test();
        let last = self.last.as_ref().filter(|_| !self.running);
        let card = flicker::card(
            &self.hardware,
            &self.settings,
            &self.plan,
            test.as_ref(),
            last,
        );
        let mut played = self.plan.clone();
        let line = flicker::apply(test.as_ref(), &mut played);
        let mut game: Vec<_> = played
            .game
            .iter()
            .map(|(k, v)| (k.to_owned(), json!(v)))
            .collect();
        game.sort_by(|a, b| a.0.cmp(&b.0));

        let mut edits = vec![];
        for reset in [false, true] {
            for fix in schema().fixes.iter().filter(|_| self.click) {
                let edit = if reset {
                    list::reset(fix, &self.settings)
                } else {
                    list::apply(fix, &self.settings, &self.plan)
                };
                let said = edit.said.map(|text| text.key).unwrap_or_default();
                edits.push(json!({ "fix": fix.key, "reset": reset, "changes": self.changes(&edit.changes), "said": said }));
            }
        }
        let choices = [
            ("Auto", Choice::Auto),
            ("Off", Choice::Off),
            ("Aggressive", Choice::Aggressive),
            ("try", Choice::Try),
            ("keep", Choice::Keep),
            ("cancel", Choice::Cancel),
            ("undo", Choice::Undo),
        ]
        .map(|(name, choice)| {
            let outcome = flicker::choose(
                choice,
                self.shown.as_deref(),
                &self.settings,
                test.as_ref(),
                last,
            );
            let trial = outcome
                .trial
                .unwrap_or(self.trial.clone())
                .unwrap_or_default();
            json!({ "choice": name, "changes": self.changes(&outcome.changes), "trial": trial })
        });
        json!({
            "rows": list.rows.iter().map(row).collect::<Vec<_>>(),
            "count": list.applied.to_string(),
            "card": card.map(|card| shown_card(&card)),
            "line": line.unwrap_or_default(),
            "game": game.into_iter().collect::<serde_json::Map<_, _>>(),
            "edits": edits,
            "choices": choices,
        })
    }

    /// The changes that are any, in the order of their names.
    fn changes(&self, changes: &[(&str, String)]) -> Value {
        let mut list: Vec<_> = changes
            .iter()
            .filter(|(k, v)| self.settings.get(k) != v)
            .collect();
        list.sort();
        list.iter()
            .map(|(k, v)| ((*k).to_owned(), json!(v)))
            .collect()
    }
}

fn row(row: &list::Row) -> Value {
    let state = match row.state {
        list::State::Unavailable => "ui.fixUnavailable",
        list::State::Auto => "ui.fixAuto",
        list::State::On => "ui.fixOn",
        list::State::Off => "ui.fixOff",
    };
    let apply = match row.act {
        None => "",
        Some(list::Act::Apply) => "ui.apply",
        Some(list::Act::Disable) => "ui.fixDisable",
    };
    let mut text = if row.key == "radeonLighting" {
        "fix.radeonLighting.desc".to_owned()
    } else {
        String::new()
    };
    if !row.ignored.is_empty() {
        text += &format!(" ui.fixIgnored {}", row.ignored.join(", "));
    }
    json!({
        "key": row.key, "state": state, "on": row.on, "apply": apply, "reset": row.reset, "hidden": row.hidden, "text": text,
    })
}

/// The texts of the card by their keys, as Update-FlickerCard puts them together.
fn shown_card(card: &Card) -> Value {
    let setup = card
        .generation
        .zip(card.console)
        .map(|(g, c)| format!("  ·  {g}  ·  {c}"));
    let action = card.action.map(|a| format!("  shadow.{a}"));
    json!({
        "visible": true,
        "key": card.key.clone().unwrap_or_default(),
        "title": format!("shadow.title{}", setup.unwrap_or_default()),
        "text": format!("shadow.{}{}", card.state, action.unwrap_or_default()),
        "mode": card.mode,
        "tip": if card.news { format!("shadow.{}  nav.Fixes → shadow.title", card.state) } else { "plain".into() },
        "acts": card.acts,
    })
}

/// A game's log with fps lines, reports of flashes and other lines, and the settings saved with it.
fn write_game(folder: &Path, pick: &mut Picker) {
    let logs = folder.join("logs");
    let mut log = String::new();
    let mut at = 0.0_f64;
    let begins = chrono::NaiveDate::from_ymd_opt(2026, 12, 20)
        .unwrap()
        .and_hms_opt(20, 0, 0)
        .unwrap();
    for _ in 0..pick.of(&[0, 4, 20, 60]) {
        at += pick.of(&[0.2, 0.9, 1.0, 1.1, 2.0, 4.9, 7.0]);
        let time = begins + chrono::Duration::microseconds((at * 1e6) as i64);
        let time = time.format("%Y-%m-%dT%H:%M:%S%.6f");
        let (dim, plain) = pick.of(&[("", ""), ("\x1b[2m", "\x1b[0m")]);
        let info = format!("{dim}{time}Z{plain} {dim} INFO{plain}");
        log += &match pick.number(6) {
            0..=2 => {
                let (samples, severe) =
                    (pick.of(&[8, 12, 20, 30, 59, 60]), pick.of(&[0, 1, 5, 40]));
                format!(
                    "{info} jaxe_gpu::flash::report: AMD lighting: sampled frames samples={samples} mild=3 severe={severe}\n"
                )
            }
            3 | 4 => {
                let (fps, draws) = (
                    pick.of(&["58.4", "31.0", "119.7", "24"]),
                    pick.of(&[120, 999, 1000, 4200, 9000]),
                );
                format!("{info} jaxe_gpu::host: {fps} fps, 16.9 ms GPU, {draws} draws/frame\n")
            }
            _ => format!("{info} jaxe_gpu::host: times between presents, longest 612.0 ms\r\n"),
        };
    }
    let write = |name: String, text: &str| {
        crate::files::write_whole(&logs.join(name), text.as_bytes()).unwrap()
    };
    write("run-20261220-200000.log.err".into(), &log);
    let line = pick.of(&[
        "shadowTest=v1-AMDRadeonRX9070XT-RDNA4-16-0f1e2d3c-ps5-pro-sun-Profile base",
        "shadowTest=v1-AMDRadeonRX9070XT-RDNA4-16-0f1e2d3c-ps5-pro-sun-Profile base",
        "ShadowTest=v1-a TRIAL",
        "shadowTest=v1-a trial ",
        "shadowTest=v1_a trial",
        "",
    ]);
    let before = "x=y\r\n".repeat(pick.of(&[0, 7, 7, 8]));
    if pick.number(8) != 0 {
        write(
            "settings-20261220-200000.txt".into(),
            &format!("{before}{line}\r\ngame: a = b\r\n"),
        );
    }
}

#[test]
fn fixes_and_flicker_protection_do_what_jaxe_ps1_does() {
    let t = testing::ctx("fixes-parity");
    let mut pick = Picker(20261224);
    let cases: Vec<_> = (0..240).map(|_| case(&mut pick)).collect();
    let inputs: Vec<_> = cases.iter().map(Case::input).collect();
    let input = t.file("cases.json", serde_json::to_vec(&inputs).unwrap());
    let games = t.dir().join("games");
    for i in 0..120 {
        write_game(&games.join(format!("{i:03}")), &mut pick);
    }
    let out = t.dir().join("out.json");
    let path = |path: &Path| path.to_str().unwrap().to_owned();
    testing::script(
        "fixes.ps1",
        &[
            "-Cases",
            &path(&input),
            "-Games",
            &path(&games),
            "-Out",
            &path(&out),
        ],
    );
    let result: Value = serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap();

    let theirs = result["cases"].as_array().unwrap();
    assert_eq!(theirs.len(), cases.len());
    let mut texts = String::new();
    for ((case, input), theirs) in cases.iter().zip(&inputs).zip(theirs) {
        let ours = case.result();
        for (part, ours) in ours.as_object().unwrap() {
            // A hidden card says nothing.
            if part == "card" && ours.is_null() {
                assert_eq!(theirs[part]["visible"], false, "{input}");
                continue;
            }
            assert_eq!(*ours, theirs[part], "{part} of {input}");
        }
        texts += &ours["card"]["text"].to_string();
    }
    // Every text of the card came up, so the cases reach every branch.
    for text in
        "base trial saved forcing tested detected disabled unavailable gi reset sun both moving"
            .split(' ')
    {
        assert!(texts.contains(&format!("shadow.{text}")), "{text}");
    }

    let sessions = result["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 120);
    let mut dips = 0;
    for theirs in sessions {
        let folder = games.join(theirs["name"].as_str().unwrap());
        let last = session::newest(&folder.join("logs")).and_then(|log| session::read(&log));
        // Without a test, the key is empty: nothing can match it.
        let ours = last.map_or(json!(["", "", false]), |l| {
            json!([l.key, l.state, l.repeated_dips])
        });
        let theirs_now = match theirs["key"].as_str() {
            Some("") => json!(["", "", false]),
            _ => json!([theirs["key"], theirs["state"], theirs["dips"]]),
        };
        assert_eq!(ours, theirs_now, "{theirs}");
        dips += u32::from(theirs["dips"] == true);
    }
    assert!(dips >= 10, "{dips}");
}

#[test]
fn every_fix_sets_values_the_rows_have() {
    for fix in &schema().fixes {
        assert!(
            fix.switches.is_empty() != fix.settings.is_empty(),
            "{}",
            fix.key
        );
        for (key, on, off) in &fix.settings {
            let choices = schema().choices(key);
            assert!(choices.contains(on) && choices.contains(off), "{key}");
        }
    }
}

// ---- actions and facts ----

fn run(t: &Test, name: &str, input: Value) -> Reply {
    action(&t.ctx, name, input)
}

fn fact(t: &Test, name: &str) -> Value {
    t.facts().get(name).cloned().unwrap_or_default()
}

fn ini(t: &Test) -> String {
    let text = std::fs::read_to_string(t.install.ini()).unwrap();
    text.trim_start_matches('\u{feff}').to_owned()
}

#[test]
fn a_fix_is_applied_and_taken_out_again_beside_the_players_own_switches() {
    let t = testing::ctx("fixes-apply");
    t.file(
        "jaxe/jaxe.ini",
        "Theme=Gold\r\nExtra=JAXE_MINE=1;JAXE_LEAVE_OUT=aa\r\n",
    );
    let said = run(&t, "apply", json!({ "key": "waterBlocks" })).unwrap();
    assert_eq!(said["key"], "ui.fixApplied");
    assert_eq!(
        ini(&t),
        "Theme=Gold\r\nExtra=JAXE_MINE=1;JAXE_LEAVE_OUT=aa,11276d0c8bbe180a\r\n"
    );
    // The window knows before it has the answer.
    assert_eq!(fact(&t, "fixes")["applied"], 1);

    let said = run(&t, "reset", json!({ "key": "waterBlocks" })).unwrap();
    assert_eq!(said["key"], "ui.fixReset");
    assert_eq!(
        ini(&t),
        "Theme=Gold\r\nExtra=JAXE_MINE=1;JAXE_LEAVE_OUT=aa\r\n"
    );
    assert_eq!(fact(&t, "fixes")["applied"], 0);

    run(&t, "apply", json!({ "key": "amdCrashAll" })).unwrap();
    assert!(t.settings().is("CrashFix", "On (all AMD cards)"));
}

#[test]
fn only_fixes_and_choices_of_the_list_are_accepted() {
    let t = testing::ctx("fixes-refused");
    let before = ini(&t);
    for (name, input) in [
        ("apply", json!({ "key": "JAXE_X=1" })),
        ("apply", json!("waterBlocks")),
        ("reset", json!({})),
        ("flicker", json!({ "choice": "auto" })),
        ("flicker", json!({ "choice": "FlickerSaved", "key": "x" })),
        ("other", json!({ "key": "waterBlocks" })),
    ] {
        assert_eq!(
            run(&t, name, input.clone()),
            Err(Refusal::Unknown),
            "{input}"
        );
    }
    assert_eq!(ini(&t), before);
}

#[test]
fn a_fix_that_cannot_be_saved_says_so_and_does_not_show_as_applied() {
    let t = testing::ctx("fixes-unsaved");
    std::fs::remove_file(t.install.ini()).unwrap();
    let Err(Refusal::Failed { lines }) = run(&t, "apply", json!({ "key": "tearing" })) else {
        panic!("it was accepted");
    };
    assert_eq!(lines[0].key, "app.missing");
    assert!(!t.install.ini().exists());
}

/// Hardware and a plan with a test in reach, which `launch::plan` gives on a real PC.
fn radeon() -> (Hardware, Plan) {
    let hardware = Hardware {
        gpu: "AMD Radeon RX 9070 XT".into(),
        generation: Gen::Rdna4,
        is_amd: true,
        vram_gb: 16,
        ..Hardware::default()
    };
    let plan = Plan {
        cmd: vec!["--console".into(), "ps5-pro".into()],
        flicker_engine: "0f1e2d3c".into(),
        ..Plan::default()
    };
    (hardware, plan)
}

#[test]
fn a_test_changes_one_game_and_no_benchmark_or_step_of_tune() {
    let t = testing::ctx("fixes-trial");
    let (hardware, plan) = radeon();
    let settings = t.settings();
    let key = flicker::test(&hardware, &settings, &plan, None)
        .unwrap()
        .key;
    memory(&t, |m| m.trial = Some(key.clone()));

    // They come first and must leave the test for the game.
    let others = [
        Run::Tune,
        Run::Bench { custom: false },
        Run::Bench { custom: true },
        Run::Preview,
    ];
    for run in others {
        let mut other = plan.clone();
        let line = apply_flicker_plan(&t, &hardware, &settings, &mut other, run);
        assert!(line.is_none() && other == plan, "{run:?}");
        assert_eq!(memory(&t, |m| m.trial.clone()).as_ref(), Some(&key));
    }

    let mut first = plan.clone();
    let line = apply_flicker_plan(&t, &hardware, &settings, &mut first, Run::Play).unwrap();
    assert_eq!(line, format!("shadowTest={key} trial"));
    assert_eq!(first.game.text("rt_directional_shadows"), "low");
    flicker_started(&t, &line);

    let mut second = plan.clone();
    let line = apply_flicker_plan(&t, &hardware, &settings, &mut second, Run::Play).unwrap();
    assert_eq!(line, format!("shadowTest={key} base"));
    assert_eq!(second, plan);
}

#[test]
fn a_test_that_did_not_start_is_still_there_for_the_next_game() {
    let t = testing::ctx("fixes-kept-trial");
    memory(&t, |m| m.trial = Some("v1-a".into()));
    flicker_started(&t, "shadowTest=v1-a base");
    assert_eq!(memory(&t, |m| m.trial.clone()).as_deref(), Some("v1-a"));
    // Another mode ends it.
    run(&t, "flicker", json!({ "choice": "Off", "key": null })).unwrap();
    assert_eq!(memory(&t, |m| m.trial.clone()), None);
    assert!(t.settings().is("FlickerProtection", "Off"));
}

#[test]
fn the_last_log_is_read_once_and_again_when_it_changes() {
    let t = testing::ctx("fixes-log");
    let look = || {
        refresh(&t.ctx);
        while memory(&t, |m| m.reading) {
            thread::sleep(Duration::from_millis(5));
        }
        memory(&t, |m| m.last.clone())
    };
    // Logs are not read while an engine runs, and another test can have started its stand-in for one.
    let read = |before: Option<&session::Log>| {
        let start = Instant::now();
        loop {
            match look() {
                Some(last) if Some(&last.0) != before => return last,
                _ => assert!(start.elapsed() < Duration::from_secs(90)),
            }
            thread::sleep(Duration::from_millis(5));
        }
    };
    assert_eq!(look(), None);

    let log = "jaxe/logs/run-20261220-200000.log.err";
    let fps =
        "2026-12-20T20:00:05.000000Z  INFO jaxe_gpu::host: 60.0 fps, 16 ms, 5000 draws/frame\n";
    t.file(
        "jaxe/logs/settings-20261220-200000.txt",
        "shadowTest=v1-a trial\n",
    );
    t.file(log, "");
    let (known, session) = read(None);
    assert!(session.is_none(), "it never got into the city");

    refresh(&t.ctx);
    assert!(
        !memory(&t, |m| m.reading),
        "nothing changed, so nothing is read"
    );

    t.file(log, fps);
    let (_, session) = read(Some(&known));
    assert!(session.unwrap().was_trial());
}
