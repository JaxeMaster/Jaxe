//! The files that remember the last starts: recovery, the last Play's settings and the history. Each launcher reads what
//! the other wrote.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;
use crate::files;
use crate::launch::Plan;
use crate::start::{history, recipe, recovery};
use crate::ui::{Script, Stop};

const BOOT: &str =
    "2026-01-01T10:00:00.1Z  INFO jaxe_gpu::session: boot stage=device elapsed_ms=1200\n";

/// A log with a full picture drawn at so many different times.
fn drew(times: usize) -> String {
    let line = |n| {
        format!(
            "2026-01-01T10:00:0{n}.5Z  INFO jaxe_gpu::host: 61.5 fps, 16.2 ms, x, 2100 draws/frame\n"
        )
    };
    BOOT.to_owned()
        + "2026-01-01T10:00:00Z INFO jaxe_hle::benchfly: play world confirmed\n"
        + &(0..times).map(line).collect::<String>()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// The only file of this kind, which is the one of these settings.
fn play_file(place: &Place) -> Option<PathBuf> {
    let logs = fs::read_dir(place.at("jaxe/logs/launcher")).ok()?;
    let mut found = logs.map(|e| e.unwrap().path()).filter(|path| {
        let name = path.file_name().unwrap().to_str().unwrap();
        name.starts_with("play-") && name.ends_with(".json")
    });
    let first = found.next();
    assert_eq!(found.next(), None);
    first
}

#[test]
fn a_failed_start_is_offered_the_same_settings_from_either_launchers_file() {
    let good = [("Upscaler", "FSR"), ("UpscaleQuality", "Quality")];
    let bad = [("Upscaler", "Off"), ("UpscaleQuality", "Native")];
    // The file before, the run's settings, its log and its exit code.
    let picks = |place: &Place, changes: &[(&str, &str)]| -> Value {
        let ctx = place.ctx(Options::default());
        let (settings, engine) = (at_game(place, changes), ctx.install.engine());
        let hash = files::sha256(&engine).unwrap();
        let hw = ctx.machine.get();
        let found =
            recovery::look(&ctx, &Script::default(), &settings, &hw, &engine, &hash).unwrap();
        found.complete(&drew(3), Some(0));
        let path = play_file(place).unwrap();
        let picks = read_json(&path).unwrap()["Good"].clone();
        fs::remove_file(path).unwrap();
        picks
    };
    let some = Place::new("start-recovery-picks");
    let (works, fails) = (picks(&some, &good), picks(&some, &bad));
    let mut foreign = works.clone();
    foreign["Upscaler"] = "Odd".into();
    let mut short = works.clone();
    short.as_object_mut().unwrap().remove("Window");
    let long = "x".repeat(17_000);
    let befores = [
        None,
        Some(json!({ "Good": works, "Failed": null }).to_string()),
        Some(json!({ "Good": works, "Failed": fails }).to_string()),
        Some(json!({ "Good": fails, "Failed": fails }).to_string()),
        Some(json!({ "Good": works, "Failed": works }).to_string()),
        Some(json!({ "Good": foreign, "Failed": fails }).to_string()),
        Some(json!({ "Good": short, "Failed": fails }).to_string()),
        Some(json!({ "Good": null, "Failed": null }).to_string()),
        Some(json!({ "Good": works, "Failed": fails, "x": long }).to_string()),
        Some("{ \"Good\": {".to_owned()),
        Some(String::new()),
    ];
    let runs = [
        (drew(3), Some(0)),
        (drew(3), Some(-1_073_741_819)),
        (drew(2), Some(1)),
        (BOOT.to_owned(), Some(1)),
        (BOOT.to_owned(), Some(0)),
        (BOOT.to_owned(), None),
        ("nothing".to_owned(), Some(1)),
        (drew(1).repeat(4), Some(1)),
        (drew(4).replace("2100", "1499"), Some(1)),
    ];
    let mut cases = vec![];
    let mut ours = vec![];
    for (n, before) in befores.iter().enumerate() {
        for (m, (log, code)) in runs.iter().enumerate() {
            // The rest of the choices says the same for every file.
            if n > 2 && m > 3 {
                continue;
            }
            let place = Place::new(&format!("start-recovery-{n}-{m}"));
            let ctx = place.ctx(Options::default());
            let settings = at_game(&place, &bad);
            let (engine, hw) = (ctx.install.engine(), ctx.machine.get());
            let hash = files::sha256(&engine).unwrap();
            let look = |ui: &Script| {
                recovery::look(&ctx, ui, &settings, &hw, &engine, &hash).expect("an ordinary Play")
            };
            // The name of the file has all that it belongs to.
            look(&Script::default()).complete(&drew(3), Some(0));
            let path = play_file(&place).unwrap();
            let put = || match before {
                Some(text) => fs::write(&path, text).unwrap(),
                None => drop(fs::remove_file(&path)),
            };
            put();
            let ui = Script::answering(&[Some(0)]);
            let found = look(&ui);
            let retry = found.retry.as_ref().map(|s| pairs(s.iter()));
            found.complete(log, *code);
            // As a launch after it, which PowerShell's case does too.
            look(&Script::answering(&[Some(0)]));
            ours.push((path.clone(), read_json(&path), retry, ui.told().len()));
            put();
            let more = json!({ "hash": hash, "runs": [{ "log": log, "code": code }] });
            cases.push((place, case(&ctx, "Recovery", &settings, more)));
        }
    }
    let list: Vec<_> = cases.iter().map(|(_, case)| case.clone()).collect();
    let mut offered = 0;
    for ((theirs, (path, left, retry, asked)), (place, _)) in
        ask(&list).iter().zip(ours).zip(&cases)
    {
        let name = place.dir.path().display();
        let answer = &theirs["answer"];
        assert_eq!(theirs["error"], Value::Null, "{name}");
        assert_eq!(answer["none"], false, "{name}");
        let same = |value: &Value| -> BTreeMap<String, String> {
            let list = from(value);
            list.iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect()
        };
        let theirs_retry = Some(&answer["retry"]).filter(|r| !r.is_null()).map(same);
        assert_eq!(theirs_retry, retry.as_ref().map(same), "{name}");
        assert!(theirs["told"].as_array().unwrap().len() >= asked, "{name}");
        assert_eq!(read_json(&path), left, "{name}");
        offered += asked;
    }
    assert_eq!(offered, runs.len());
}

#[test]
fn a_previous_launch_is_resumed_from_either_launchers_file() {
    let addons = [
        ("AddProne", "Off"),
        ("AddEmotes", "On"),
        ("AddContractor", "On"),
        ("AddGarage", "Off"),
    ];
    let picks = [("Upscaler", "XeSS"), ("FrameRate", "60"), ("Hdr", "On")];
    let changed = |place: &Place, more: &[(&str, &str)]| {
        at_game(place, &[&addons[..], &picks[..], more].concat())
    };
    // The settings now, and what somebody did to the file.
    type Edit = fn(&mut Value);
    let cases: [(&[(&str, &str)], Edit); 12] = [
        (&[], |_| {}),
        (&[("Upscaler", "FSR"), ("Resolution", "1920x1080")], |_| {}),
        (&[("Extra", "JAXE_LOG=debug")], |_| {}),
        (&[("AddEmotes", "Off")], |_| {}),
        (&[("Multiplayer", "On")], |_| {}),
        (&[], |r| r["Values"]["Upscaler"] = "Odd".into()),
        (&[], |r| r["Values"]["Extra"] = "JAXE_LOG=debug".into()),
        (&[], |r| r["Values"]["FrameRate"] = 60.into()),
        (&[], |r| r["Values"] = json!({})),
        (&[], |r| r["Version"] = 2.into()),
        (&[], |r| r["Identity"] = Value::Null),
        (&[("Upscaler", "Odd")], |_| {}),
    ];
    let mut list = vec![];
    let mut ours = vec![];
    for (n, (now, edit)) in cases.iter().enumerate() {
        let place = Place::new(&format!("start-recipe-{n}"));
        let ctx = place.ctx(Options::default());
        let hw = ctx.machine.get();
        let before = changed(&place, &[]);
        fs::create_dir_all(saves::data_root(&ctx)).unwrap();
        fs::create_dir_all(ctx.install.cache(&before)).unwrap();
        let hash = files::sha256(&ctx.install.engine()).unwrap();
        recipe::save(&ctx, &before, &hw, &hash).unwrap();
        let path = place.at("jaxe/logs/launcher/last-play.json");
        let mut record = read_json(&path).unwrap();
        edit(&mut record);
        fs::write(&path, record.to_string()).unwrap();
        let settings = changed(&place, now);
        list.push(case(&ctx, "Recipe", &settings, json!({ "save": false })));
        let restored = recipe::restore(&ctx, &settings, &hw).map(|s| pairs(s.iter()));
        ours.push((place, restored));
    }
    // And the other way round.
    let other = Place::new("start-recipe-theirs");
    let ctx = other.ctx(Options::default());
    let before = changed(&other, &[]);
    fs::create_dir_all(saves::data_root(&ctx)).unwrap();
    fs::create_dir_all(ctx.install.cache(&before)).unwrap();
    let hash = files::sha256(&ctx.install.engine()).unwrap();
    let more = json!({ "save": true, "hash": hash });
    list.push(case(&ctx, "Recipe", &before, more));

    let answers = ask(&list);
    let mut resumed = 0;
    for (n, (theirs, (_, ours))) in answers.iter().zip(&ours).enumerate() {
        match ours {
            Ok(settings) => {
                assert_eq!(
                    &theirs["answer"]["settings"], settings,
                    "case {n}: {theirs}"
                );
                resumed += 1;
            }
            Err(Stop::Failed(lines)) => {
                assert_eq!(theirs["error"], lines[0].english(), "case {n}");
            }
            Err(Stop::Cancelled) => panic!("case {n}"),
        }
    }
    assert!((2..6).contains(&resumed), "{resumed}");
    let now = changed(&other, &[("Upscaler", "FSR")]);
    let hw = ctx.machine.get();
    let restored = recipe::restore(&ctx, &now, &hw).unwrap();
    assert_eq!(pairs(restored.iter()), pairs(before.iter()));
    let theirs = read_json(&other.at("jaxe/logs/launcher/last-play.json")).unwrap();
    recipe::save(&ctx, &before, &hw, &hash).unwrap();
    let ours = read_json(&other.at("jaxe/logs/launcher/last-play.json")).unwrap();
    assert_eq!(ours, theirs);
}

#[test]
fn the_history_of_starts_is_the_one_jaxe_ps1_writes() {
    let (ours, theirs) = (Place::new("start-history"), Place::new("start-history-ps"));
    let ctx = ours.ctx(Options::default());
    let mut dice = Dice(3);
    let mut steps = vec![];
    let noise = "2026-01-01T10:00:00.1Z  INFO jaxe_gpu::device: a report about a device\n";
    let logs = [
        BOOT.to_owned(),
        drew(4) + "jaxe_gpu::host: hitch totals ge100_ms=12 ge500_ms=3\n",
        format!("{BOOT}{}{}", noise.repeat(9000), drew(5)),
        format!(
            "\u{1b}[32m{}\u{1b}[0mjaxe_gpu::session: boot stage=first_scene elapsed_ms=\u{1b}[1m9000",
            noise.repeat(9000)
        ),
        "nothing \"quoted\", here".to_owned(),
    ];
    let env = |dice: &mut Dice| {
        [
            (
                "JAXE_UPSCALER",
                dice.one(&["fsr", "FSR", "xess", "off", "dlss", "own", ""]),
            ),
            ("JAXE_XESS_FG", dice.one(&["", "", "", "2", "4", "10"])),
            (
                "JAXE_FRAME_GENERATOR",
                dice.one(&["", "fsr", "dlss", "own"]),
            ),
            (
                "JAXE_FRAME_GENERATION",
                dice.one(&["", "2x", "4x", "4X", "auto"]),
            ),
        ]
    };
    for n in 0..90_usize {
        let run = dice.next(28);
        let name = match n % 11 {
            10 => format!("run-odd-{run}.log.err"),
            _ => format!("run-20260101-1000{run:02}.log.err"),
        };
        // PowerShell reads them all at the end, so each run keeps its one log.
        let log = run % (logs.len() + 1);
        for place in [&ours, &theirs] {
            if let Some(text) = logs.get(log) {
                place.file(&format!("jaxe/logs/{name}"), text);
            }
        }
        let env = env(&mut dice);
        let game = [("frame_rate", dice.one(&["60", "0", "", "12345", "x"]))];
        let state = dice.one(&["started", "started", "failed", "exited", "exited"]);
        let code = [None, Some(0), Some(-1_073_741_819), Some(3)][dice.next(4)];
        steps.push(json!({
            "log": theirs.at(&format!("jaxe/logs/{name}")), "state": state, "env": pairs(env),
            "game": pairs(game), "code": code,
        }));
        let log = ours.at(&format!("jaxe/logs/{name}"));
        match state {
            "exited" => history::ended(&ctx.install, &log, code, None),
            _ => {
                let plan = Plan {
                    env: env.into_iter().collect(),
                    game: game.into_iter().collect(),
                    ..Plan::default()
                };
                history::began(&ctx.install, &log, state, &plan);
            }
        }
    }
    let their_ctx = theirs.ctx(Options::default());
    let case = case(
        &their_ctx,
        "History",
        &defaults(&[]),
        json!({ "steps": steps }),
    );
    assert_eq!(ask(&[case])[0]["error"], Value::Null);
    let file = |place: &Place| text(&place.at("jaxe/logs/launcher/play-history.csv")).unwrap();
    let found = file(&ours);
    assert_eq!(found, file(&theirs));
    assert_eq!(found.lines().count(), 21, "{found}");
}
