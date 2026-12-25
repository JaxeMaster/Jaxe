//! The Play page against the PowerShell launcher's own functions, through `tools/play.ps1`. PowerShell starts once for
//! all cases.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use super::presence::State;
use super::{presence, profiles, session, slots, status};
use crate::cli::Options;
use crate::ctx::{Ctx, NoWindow};
use crate::hardware::{Gen, Hardware};
use crate::ini::Document;
use crate::install::Install;
use crate::schema::schema;
use crate::settings::Settings;
use crate::testing::{self, Test};

/// The cases made, and what PowerShell answered to each.
struct Both {
    test: Test,
    cases: Value,
    theirs: Value,
}

#[test]
fn the_page_does_what_the_powershell_launcher_does() {
    let test = testing::ctx("play-parity");
    let cases = json!({
        "sessions": sessions(&test),
        "profiles": machines(),
        "presence": presences(&test),
        "scans": scans(&test),
        "slots": setups(&test),
        "picks": picks(&test),
    });
    let file = test.file("cases.json", cases.to_string());
    let answer = testing::script("play.ps1", &["-Cases", file.to_str().unwrap()]);
    let theirs = serde_json::from_str(answer.trim()).unwrap();
    let both = Both {
        test,
        cases,
        theirs,
    };
    the_last_session_is_read_alike(&both);
    a_pc_gets_the_same_card_and_the_same_detail(&both);
    discord_gets_the_same_lines(&both);
    the_cache_is_measured_and_mods_are_counted_alike(&both);
    setups_are_saved_and_loaded_alike(&both);
    picking_a_card_changes_the_same_settings(&both);
}

/// Each case with PowerShell's answer.
fn each<'a>(both: &'a Both, kind: &str) -> impl Iterator<Item = (&'a Value, &'a Value)> {
    let Both { cases, theirs, .. } = both;
    let (cases, theirs) = (
        cases[kind].as_array().unwrap(),
        theirs[kind].as_array().unwrap(),
    );
    assert!(!cases.is_empty());
    assert_eq!(cases.len(), theirs.len(), "{kind}");
    cases.iter().zip(theirs)
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

// ---- the last session ----

fn at(second: u32) -> String {
    format!("2026-12-24T18:{:02}:{:02}.250000", second / 60, second % 60)
}

fn fps(second: u32, fps: f64, draws: u32) -> String {
    let at = at(second);
    format!(
        "\u{1b}[2m{at}Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mjaxe_gpu::host\u{1b}[0m: {fps:.1} fps, 16.6 ms, {draws} draws/frame\n"
    )
}

fn gap(second: u32, longest: f64) -> String {
    let at = at(second);
    format!(
        "{at}Z  INFO jaxe_gpu::host: times between presents: usual 16.6, longest {longest:.1}\n"
    )
}

fn sessions(test: &Test) -> Vec<String> {
    let steady: String = (0..60).map(|i| fps(i * 5, 59.5, 3000 + i * 100)).collect();
    let totals =
        "2026-12-24T18:05:00.0Z  INFO jaxe_gpu::host: hitch totals ge100_ms=12 ge500_ms=3\n";
    let cases: Vec<(&str, String)> = vec![
        ("steady", steady.clone()),
        ("counted", gap(40, 900.0) + &steady + totals),
        // Only the gaps after half a minute of play count.
        (
            "gaps",
            fps(10, 60.0, 5000)
                + &gap(20, 700.0)
                + &gap(40, 500.0)
                + &gap(50, 499.9)
                + &gap(60, 1500.0)
                + &fps(100, 30.0, 8000),
        ),
        // Halves are rounded to the even number, and the middle of an even number of values is the upper one.
        (
            "halves",
            [40.5, 41.5, 42.5, 43.5]
                .iter()
                .zip(0..)
                .map(|(f, i)| fps(i * 30, *f, 7000))
                .collect(),
        ),
        ("menu", fps(5, 240.0, 40) + &fps(10, 238.0, 999)),
        (
            "quiet",
            "2026-12-24T18:00:00.1Z  INFO jaxe: started\n".into(),
        ),
        ("empty", String::new()),
        (
            "windows-line-ends",
            steady.replace('\n', "\r\n") + &totals.replace('\n', "\r\n"),
        ),
    ];
    let mut folders = vec![text(&test.dir().join("no-logs")).to_owned()];
    for (name, log) in cases {
        let folder = format!("sessions/{name}");
        test.file(&format!("{folder}/logs/run-20261224-183000.log.err"), log);
        folders.push(text(&test.dir().join(folder)).to_owned());
    }
    folders
}

fn the_last_session_is_read_alike(both: &Both) {
    let mut found = 0;
    for (folder, theirs) in each(both, "sessions") {
        let logs = Path::new(folder.as_str().unwrap()).join("logs");
        let session = session::newest(&logs).and_then(|log| session::read(&log.path));
        found += usize::from(session.is_some());
        let ours = session.map_or(json!("none"), |session| json!(session));
        assert_eq!(&ours, theirs, "{folder}");
    }
    assert_eq!(found, 5);
}

// ---- profiles ----

fn machines() -> Vec<Value> {
    let gpus = [
        ("AMD Radeon RX 9070 XT", "RDNA4"),
        ("AMD Radeon RX 7900M", "RDNA3"),
        ("AMD Radeon RX 7700S", "RDNA3"),
        ("AMD Radeon 780M Graphics", "RDNA3"),
        ("AMD Radeon 890M Graphics", "RDNA3.5"),
        ("AMD Radeon RX 6800 M", "RDNA2"),
        ("AMD Radeon RX 580 2048SP", "Polaris"),
        // The name alone does not say it, and no name.
        ("AMD Radeon RX 580", "Other"),
        ("", "Polaris"),
        ("NVIDIA GeForce RTX 5080 Laptop GPU", "Other"),
        ("NVIDIA GeForce RTX 4070", "Other"),
        ("", "Other"),
    ];
    let mut cases = vec![];
    for (gpu, generation) in gpus {
        for (vram, ram) in [(16, 32), (9, 32), (10, 15), (12, 14), (0, 0)] {
            for (rules, profile) in [
                ("Classic", "Auto"),
                ("Updated", "rx 7000"),
                ("Updated", "Other"),
                ("Updated", "Ultra"),
            ] {
                let hw = json!({ "Gpu": gpu, "Gen": generation, "VramGB": vram, "RamGB": ram });
                cases.push(json!({ "hw": hw, "rules": rules, "profile": profile }));
            }
        }
    }
    cases
}

fn settings(test: &Test, changes: &[(&str, &str)]) -> Settings {
    let mut settings = test.settings();
    for (key, value) in changes {
        settings.set(key, value);
    }
    settings
}

fn a_pc_gets_the_same_card_and_the_same_detail(both: &Both) {
    let mut polaris = 0;
    for (case, theirs) in each(both, "profiles") {
        let number = |name: &str| case["hw"][name].as_u64().unwrap() as u32;
        let hardware = Hardware {
            gpu: case["hw"]["Gpu"].as_str().unwrap().to_owned(),
            generation: match case["hw"]["Gen"].as_str().unwrap() {
                "RDNA4" => Gen::Rdna4,
                "RDNA3.5" => Gen::Rdna35,
                "RDNA3" => Gen::Rdna3,
                "RDNA2" => Gen::Rdna2,
                "Polaris" => Gen::Polaris,
                _ => Gen::Other,
            },
            vram_gb: number("VramGB"),
            ram_gb: number("RamGB"),
            ..Hardware::default()
        };
        let own = |name: &str| case[name].as_str().unwrap();
        let settings = settings(
            &both.test,
            &[("ProfileRules", own("rules")), ("Profile", own("profile"))],
        );
        let ours = profiles::read(&hardware, &settings);
        // The window has the names of the cards. Only *Other* gets another one, on a Polaris PC.
        let named = if ours.polaris {
            "RX 400/500: Polaris. Automatic legacy compatibility (experimental)."
        } else {
            "Other: about"
        };
        let ours = json!([
            profiles::series(&hardware),
            [ours.picked],
            profiles::tier(&hardware, &settings),
            ours.own.map_or(vec![], |own| vec![own]),
            named,
        ]);
        // PowerShell gives a picked name back as the file has it.
        assert_eq!(
            ours.to_string().to_lowercase(),
            theirs.to_string().to_lowercase(),
            "{case}"
        );
        polaris += usize::from(named.starts_with("RX 400/500"));
    }
    assert!(polaris > 20, "{polaris}");
}

// ---- Discord ----

fn presences(test: &Test) -> Vec<Value> {
    let long = "A very long name ".repeat(12);
    let names = [
        (
            "named",
            Some("Night Drive &amp; Co. &#8211; Caf\u{e9} &quot;S&quot;"),
        ),
        ("long", Some(&*long)),
        ("unnamed", None),
    ];
    let mut cases = vec![];
    for (name, display) in names {
        let display = display.map(|d| format!("<DisplayName> {d}\n</DisplayName>"));
        let config = format!(
            "\u{feff}<Game><Executable Name=\"Game.exe\"/>{}</Game>",
            display.unwrap_or_default()
        );
        let file = test.file(&format!("games/{name}/MicrosoftGame.Config"), config);
        let folder = text(file.parent().unwrap()).to_owned();
        for state in ["Waiting", "Playing", "Crashed"] {
            for vram in [16, 8] {
                cases.push(json!({
                    "setting": "On", "folder": folder, "state": state, "running": state == "Playing",
                    "since": 1_798_000_000 + vram, "vram": vram,
                }));
            }
        }
    }
    let mut off = cases[0].clone();
    off["setting"] = "Off".into();
    cases.push(off);
    cases
}

fn discord_gets_the_same_lines(both: &Both) {
    for (case, theirs) in each(both, "presence") {
        if case["setting"] == "Off" {
            assert_eq!(theirs, "");
            both.test.change(&[("DiscordPresence", "Off")]).unwrap();
            presence::sync(&both.test);
            assert_eq!(both.test.play.presence.wanted(), None);
            continue;
        }
        let state = match case["state"].as_str().unwrap() {
            "Waiting" => State::Waiting,
            "Playing" => State::Playing,
            _ => State::Crashed,
        };
        let name = presence::display_name(Path::new(case["folder"].as_str().unwrap()));
        let tier = if case["vram"] == 16 {
            "High end"
        } else {
            "Low end"
        };
        let since = case["since"].as_i64().unwrap();
        let ours = presence::activity(state, since, &name, tier, "2026.12.24.1");
        let theirs: Value = serde_json::from_str(theirs.as_str().unwrap()).unwrap();
        assert_eq!(ours, theirs, "{case}");
    }
}

// ---- the cache and the mods ----

fn scans(test: &Test) -> Vec<Value> {
    let files = [
        ("cache/Shaders/a/b/one.bin", 1000),
        ("cache/pipelines/two.bin", 200),
        ("cache/DSTORAGE/three.bin", 30),
        ("cache/keep/four.bin", 4),
        ("cache/five.bin", 5),
        ("mods/one.dll", 1),
        ("mods/two.ASI", 1),
        ("mods/three.dll.off", 1),
        ("mods/sub/four.dll", 1),
        ("bin/scripts/one.luau", 1),
        ("bin/scripts/sub/two.LUAU", 1),
        ("bin/scripts/three.lua", 1),
    ];
    for (name, length) in files {
        test.file(&format!("scan/{name}"), vec![0; length]);
    }
    let root = test.dir().join("scan");
    // Parts of the cache, mods and scripts that lie elsewhere.
    for (to, at) in [
        ("moved", "scan/cache/pipelines/moved"),
        ("moved", "scan/cache/linked"),
        ("moved/six.dll", "scan/mods/linked.dll"),
        ("moved", "scan/mods/folder.dll"),
        ("moved/six.luau", "scan/bin/scripts/linked.luau"),
        ("moved", "scan/bin/scripts/more"),
    ] {
        test.file("moved/deep/five.bin", vec![0; 50_000]);
        test.file("moved/six.dll", "123456");
        test.file("moved/six.luau", "123456");
        testing::link(&test.dir().join(to), &test.dir().join(at));
    }
    let case = |cache: &str| json!({ "cache": text(&root.join(cache)), "root": text(&root), "bin": text(&root.join("bin")) });
    vec![case("cache"), case("not-there")]
}

fn the_cache_is_measured_and_mods_are_counted_alike(both: &Both) {
    for (case, theirs) in each(both, "scans") {
        let path = |name: &str| Path::new(case[name].as_str().unwrap()).to_owned();
        let ours = status::find(&path("cache"), &path("root"), &path("bin"));
        let ours = json!({ "cache": ours.cache, "dll": ours.dll, "luau": ours.luau });
        // -Filter takes the name's case into account on Linux, which leaves TWO.LUAU out.
        let mut theirs = theirs.clone();
        let found = theirs["luau"].as_u64().unwrap();
        theirs["luau"] = (found + u64::from(cfg!(target_os = "linux"))).into();
        assert_eq!(ours, theirs, "{case}");
    }
}

// ---- saved setups and picking a profile ----

const PICKED: &str = "Theme=Gold\r\nProfile=RX 7000\r\nProfileRules=Updated\r\nResolution=1440P\r\nConsole=Series X\r\n\
    D_texture_detail=full\r\nD_lod_scale=\u{2605} 1.5\r\nStreamBudget=1650\r\nUpscaler=Nonsense\r\nCrashData=Next game\r\n\
    Extra=JAXE_A=1;;JAXE_INPUT_SCRIPT=x;JAXE_B=2\r\nFrameGen=xess 2x\r\nOverlay=On\r\nShaderOptimizer=PLACE\r\n\
    AmdNrQuickNr=native mochi\r\nAmdNrEnabled=On\r\n";

const STORED: &str = r#"{
    "Slot1": { "Profile": "RX 6000", "Extra": "JAXE_C=3;;JAXE_INPUT_SCRIPT=y", "Saved": "2026-11-01T10:00:00",
        "Settings": { "Resolution": "4K", "Theme": "Synth", "Language": "Deutsch", "AutoHideHelp": "On", "console": "\u2605 Series S",
            "D_texture_detail": "FULL", "StreamBudget": "1750 mb", "Upscaler": "DLSS", "Overlay": "Off", "Newer": "1", "ProfileRules": "Updated" } },
    "slot2": { "Profile": "Ultra", "Settings": { "StreamBudget": "0", "ShaderOptimizer": "Combined", "AmdNrQuickNr": "On" }, "Name": "Old one" },
    "Slot3": { "Profile": "auto", "Extra": null, "Settings": { "AmdNrQuickNr": "Native mochi", "AmdNrEnabled": "On" } },
    "Slot4": null,
    "Other": { "kept": [1, 2.5, "x"] }
}"#;

/// For the installs with `wide` in their name.
const WIDE: &str = "Ultrawide=3440x1440 (21:9)\r\n";

const STORED_WIDE: &str = r#"{
    "Slot1": { "Settings": { "Resolution": "4K" } },
    "Slot2": { "Settings": { "Resolution": "5120x1440 (32:9)" } },
    "Slot3": { "Settings": { "Resolution": "Auto (this monitor)", "Console": "PS5 Pro" } },
    "Slot4": { "Settings": { "Console": "PS5 Pro" } }
}"#;

/// Two copies of an install, one for each launcher.
fn twins(test: &Test, name: &str, setups: Option<&str>) -> PathBuf {
    let more = if name.contains("wide") { WIDE } else { "" };
    for side in ["", "-ours"] {
        test.file(
            &format!("installs/{name}{side}/jaxe.ini"),
            format!("\u{feff}{PICKED}{more}"),
        );
        if let Some(setups) = setups {
            test.file(&format!("installs/{name}{side}/profiles.json"), setups);
        }
    }
    test.dir().join("installs").join(name)
}

fn setups(test: &Test) -> Vec<Value> {
    let cases = [
        ("save-first", None, "save", 1),
        ("save-over", Some(STORED), "save", 2),
        ("save-damaged", Some("{ \"Slot1\": "), "save", 1),
        ("load-1", Some(STORED), "load", 1),
        ("load-2", Some(STORED), "load", 2),
        ("load-3", Some(STORED), "load", 3),
        ("load-4", Some(STORED), "load", 4),
        ("load-5", Some(STORED), "load", 5),
        ("load-none", None, "load", 1),
        ("load-damaged", Some("{"), "load", 1),
        ("save-wide", None, "save", 1),
        ("load-size", Some(STORED_WIDE), "load", 2),
        ("load-auto", Some(STORED_WIDE), "load", 3),
        ("wide-to-4k", Some(STORED_WIDE), "load", 1),
        ("wide-to-another", Some(STORED_WIDE), "load", 2),
        ("wide-to-none", Some(STORED_WIDE), "load", 4),
    ];
    let case = |(name, stored, act, slot): (&str, Option<&str>, &str, u8)| json!({ "root": text(&twins(test, name, stored)), "act": act, "slot": slot });
    cases.map(case).to_vec()
}

fn picks(test: &Test) -> Vec<Value> {
    let case = |(name, series, generation): (&str, &str, &str)| json!({ "root": text(&twins(test, name, None)), "series": series, "gen": generation });
    let cases = [
        ("pick-new", "RX 9000", "RDNA2"),
        ("pick-other", "Other", "RDNA4"),
        ("pick-wide", "RX 6000", "Other"),
        ("pick-polaris", "Other", "Polaris"),
        ("pick-past-polaris", "RX 6000", "Polaris"),
    ];
    cases.map(case).to_vec()
}

/// A launcher over the second copy.
fn ours(both: &Both, root: &Value) -> (PathBuf, Arc<Ctx>) {
    let theirs = PathBuf::from(root.as_str().unwrap());
    let own = PathBuf::from(format!("{}-ours", root.as_str().unwrap()));
    let install = Install::new(own, both.test.dir().join("local"));
    let options = Options::default();
    (theirs, Ctx::new(install, options, Box::new(NoWindow)))
}

fn ini(root: &Path) -> Document {
    Document::decode(&fs::read(root.join("jaxe.ini")).unwrap())
}

/// What is written must be what PowerShell writes, to the letter. It writes every value, normalized to a row's choices,
/// so one that was left alone has to mean the same.
fn compare_settings(theirs: &Path, ctx: &Ctx, before: &Document, name: &Value) {
    let after = ini(&ctx.install.root);
    let (ours, theirs) = (Settings::read(&after), Settings::read(&ini(theirs)));
    let mean = |settings: &Settings, key: &str| {
        if schema().choices(key).is_empty() || key == "Language" {
            settings.get(key).to_owned()
        } else {
            slots::shown(settings, key)
        }
    };
    for (key, their) in theirs.iter() {
        if after.get(key) != before.get(key) {
            assert_eq!(after.get(key), Some(their), "{name}: {key}");
        }
        assert_eq!(mean(&ours, key), mean(&theirs, key), "{name}: {key}");
    }
}

/// `profiles.json` without the time of the setup just saved, which must be there.
fn stored(root: &Path, saved: Option<u8>) -> Value {
    let text = fs::read_to_string(root.join("profiles.json")).unwrap_or_default();
    let Ok(Value::Object(slots)) = serde_json::from_str(text.trim_start_matches('\u{feff}')) else {
        return text.into();
    };
    // PowerShell writes the name of a slot it replaces anew.
    let mut slots: serde_json::Map<_, _> = slots
        .into_iter()
        .map(|(key, slot)| (key.to_lowercase(), slot))
        .collect();
    if let Some(slot) = saved.and_then(|slot| slots.get_mut(&format!("slot{slot}"))) {
        let time = slot["Saved"].take();
        assert_eq!(
            time.as_str().map(str::len),
            Some("2026-12-24T18:30:00".len())
        );
    }
    slots.into()
}

fn setups_are_saved_and_loaded_alike(both: &Both) {
    for (case, said) in each(both, "slots") {
        let (theirs, ctx) = ours(both, &case["root"]);
        let slot = case["slot"].as_u64().unwrap() as u8;
        let before = ini(&ctx.install.root);
        let reply = match case["act"].as_str().unwrap() {
            "save" => slots::save(&ctx, slot),
            _ => slots::load(&ctx, slot),
        };
        let kind = reply.unwrap()["kind"].as_str().unwrap_or("none").to_owned();
        // A toast begins with its icon, a message with its kind.
        let word = said.as_str().unwrap().split(' ').next().unwrap();
        let expected = match word {
            "Information" => "info",
            "Warning" => "warning",
            _ => "none",
        };
        assert_eq!(kind, expected, "{case}: {said}");
        if case["act"] == "load" && expected == "none" {
            compare_settings(&theirs, &ctx, &before, &case["root"]);
        }
        let file = |root: &Path| stored(root, (case["act"] == "save").then_some(slot));
        assert_eq!(file(&ctx.install.root), file(&theirs), "{case}");
    }
}

fn picking_a_card_changes_the_same_settings(both: &Both) {
    for (case, said) in each(both, "picks") {
        let (theirs, ctx) = ours(both, &case["root"]);
        let series = case["series"].as_str().unwrap();
        let polaris = case["gen"] == "Polaris";
        ctx.machine.set(Hardware {
            generation: if polaris { Gen::Polaris } else { Gen::Other },
            ..Hardware::default()
        });
        let before = ini(&ctx.install.root);
        profiles::pick(&ctx, series).unwrap();
        assert!(
            said.as_str()
                .unwrap()
                .ends_with(&format!("Profile: {series}"))
        );
        let follows = polaris && series == "Other";
        let saved = if follows { "Auto" } else { series };
        assert_eq!(ini(&theirs).get("Profile"), Some(saved));
        compare_settings(&theirs, &ctx, &before, &case["root"]);
    }
}
