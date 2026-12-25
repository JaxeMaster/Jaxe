//! What a start gives the engine and writes for it.

use std::collections::BTreeMap;

use regex::Regex;
use serde_json::{Value, json};

use super::*;
use crate::addons::Prepared;
use crate::files;
use crate::launch::policy::LIGHTING;
use crate::launch::{Menus, Plan};
use crate::saves::tests::slot;
use crate::start::irradiance;
use crate::start::run::{Basis, How};
use crate::title::Title;
use crate::ui::Script;

#[test]
fn the_irradiance_test_starts_with_the_switches_of_jaxe_ps1() {
    let place = Place::new("start-irradiance");
    let ctx = place.ctx(Options::default());
    let plan = Plan {
        env: [
            ("JAXE_SHADER_REPLACE", "x"),
            ("JAXE_LIGHTING_TAA", "1"),
            ("JAXE_SMART_TRIM", "1"),
            ("JAXE_RT_FAST_TRACE", "1"),
            ("JAXE_OTHER", "kept"),
            ("JAXE_UPSCALER", "fsr"),
        ]
        .into_iter()
        .collect(),
        game: [
            ("frame_rate", "60"),
            ("local_shadow_quality", "low"),
            ("fov_scale", "1.1"),
        ]
        .into_iter()
        .collect(),
        summary: "High, 60 fps, FSR 4".to_owned(),
        ..Plan::default()
    };
    let more = json!({ "env": pairs(plan.env.iter()), "game": pairs(plan.game.iter()), "summary": plan.summary });
    let answer = &ask(&[case(&ctx, "Irradiance", &defaults(&[]), more)])[0]["answer"];
    let mut ours = plan;
    irradiance::apply(&mut ours);
    let sorted = |list: Pairs| -> BTreeMap<_, _> {
        list.iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    };
    assert_eq!(sorted(from(&answer["env"])), sorted(ours.env));
    assert_eq!(sorted(from(&answer["game"])), sorted(ours.game));
    assert_eq!(answer["summary"], ours.summary);
}

/// A start with a plan made up here. `{at}` stands for the folder that holds the install and the game.
struct Given {
    settings: &'static [(&'static str, &'static str)],
    run: Run,
    env: &'static [(&'static str, &'static str)],
    game: &'static [(&'static str, &'static str)],
    cmd: &'static [&'static str],
    options: fn(&mut Options),
    change: fn(&mut Plan),
    old: bool,
    input: bool,
}

impl Default for Given {
    fn default() -> Self {
        Self {
            settings: &[],
            run: Run::Play,
            env: &[],
            game: &[
                ("frame_gen", "off"),
                ("frame_rate", "60"),
                ("lens_flare_intensity", "0.5"),
            ],
            cmd: &["--gpu", "--window", "1920x1080"],
            options: |_| {},
            change: |_| {},
            old: false,
            input: false,
        }
    }
}

const BENCH: Run = Run::Bench { custom: false };

fn starts() -> Vec<Given> {
    let play = Given::default;
    let without_window = |options: &mut Options| options.no_gui = true;
    vec![
        play(),
        Given {
            options: without_window,
            env: &[
                ("JAXE_LOG", "info"),
                ("JAXE_FRAME_RATE", "60"),
                ("JAXE_EMPTY", ""),
            ],
            ..play()
        },
        Given {
            settings: &[
                ("Intro", "Skip"),
                ("Extra", "JAXE_SHADER_REPLACE={at}/own; JAXE_LOG=debug"),
            ],
            env: &[("JAXE_SHADER_REPLACE", "{at}/own"), ("JAXE_LOG", "debug")],
            game: &[
                ("frame_gen", "fsr 3.1 2x"),
                ("reflection_quality", "★ high"),
            ],
            change: |plan| {
                plan.env.set("JAXE_FRAME_GENERATOR", "fsr");
                plan.env.set("JAXE_FRAME_GENERATION", "2x");
            },
            ..play()
        },
        Given {
            settings: &[("Extra", "JAXE_DATA_DIR={at}/own")],
            env: &[
                ("JAXE_DATA_DIR", "{at}/own"),
                ("JAXE_CACHE_DIR", "{at}/own cache"),
            ],
            ..play()
        },
        Given {
            settings: &[("DebugMode", "On")],
            env: &[
                ("JAXE_CULL_TRACE", "{at}/mine.bin"),
                ("JAXE_LINES", "a\r\nb"),
            ],
            change: |plan| plan.release = "2026.01.02.3".to_owned(),
            ..play()
        },
        Given {
            settings: &[("CrashData", "On")],
            env: &[
                ("JAXE_ULTRAWIDE", "auto"),
                ("JAXE_INPUT_SCRIPT", "{at}/keys.txt"),
            ],
            change: |plan| plan.capture_once = true,
            ..play()
        },
        Given {
            old: true,
            env: &[("JAXE_SHADER_REPLACE", "{at}/jaxe/bin/shader-replace-rx6000")],
            ..play()
        },
        Given {
            run: BENCH,
            settings: &[("Intro", "Skip")],
            env: &[
                ("JAXE_DATA_DIR", "{at}/bench/data"),
                ("JAXE_DRIVE_DIR", "{at}/bench"),
            ],
            ..play()
        },
        Given {
            run: Run::Tune,
            input: true,
            settings: &[("Intro", "Skip")],
            env: &[
                ("JAXE_STARTUP_PROFILE", "old"),
                ("JAXE_SAVE_IDENTITIES", "old"),
            ],
            game: &[("frame_gen", "off"), ("reflection_quality", "low")],
            ..play()
        },
        Given {
            options: |options| {
                options.no_gui = true;
                options.irradiance_limit = true;
            },
            env: &[("JAXE_SHADER_REPLACE", "old")],
            change: |plan| plan.summary = "High, 60 fps".to_owned(),
            ..play()
        },
    ]
}

/// The game's settings before a start.
const OWN: &str = "[a]\r\nkept = 1\r\nfov_scale = 1.1\r\n";

/// The two installs, the times and the log's own time are not the same.
fn plain(text: &str, place: &Place) -> String {
    let stamp = Regex::new(r"[0-9]{8}-[0-9]{6}").unwrap();
    let time = Regex::new(r"startedUtc=\S+").unwrap();
    let text = text.replace(place.dir.path().to_str().unwrap(), "{at}");
    let text = stamp.replace_all(&text, "{stamp}").into_owned();
    time.replace_all(&text, "startedUtc=").into_owned()
}

#[test]
fn the_engine_gets_the_environment_and_arguments_that_jaxe_ps1_gives_it() {
    let mut cases = vec![];
    let mut ours = vec![];
    for (n, start) in starts().into_iter().enumerate() {
        let places = ["", "-ps"].map(|end| Place::new(&format!("start-start-{n}{end}")));
        for place in &places {
            place.file("jaxe/bin/jaxe-rx6000.exe", "older");
            place.file("jaxe/bin/jaxe-rx6000.ver", "2\r\n");
            place.file("local/jaxe/data/AB12/settings.ini", OWN);
            place.file("own/AB12/settings.ini", "before");
            // `Test-RadeonLightingFiles` is not part of this comparison.
            for name in LIGHTING {
                place.file(&format!("jaxe/bin/shader-replace/{name}.compute.dxil"), "");
            }
        }
        let [place, theirs] = &places;
        let mut options = Options::default();
        (start.options)(&mut options);
        let filled =
            |place: &Place, text: &str| text.replace("{at}", place.dir.path().to_str().unwrap());
        let made = |place: &Place| {
            let ctx = place.ctx(options.clone());
            let mut settings = at_game(place, &[]);
            for (key, value) in start.settings {
                settings.set(key, &filled(place, value));
            }
            let mut plan = Plan {
                env: start
                    .env
                    .iter()
                    .map(|(k, v)| (*k, filled(place, v)))
                    .collect(),
                game: start.game.iter().copied().collect(),
                cmd: start.cmd.iter().map(|&word| word.to_owned()).collect(),
                summary: "Balanced, FSR 4".to_owned(),
                cpu_policy: "auto".to_owned(),
                ..Plan::default()
            };
            (start.change)(&mut plan);
            let engine = match start.old {
                true => ctx.install.rx6000_engine(),
                false => ctx.install.engine(),
            };
            (ctx, settings, plan, engine)
        };

        let (ctx, settings, plan, engine) = made(theirs);
        if start.run.is_bench() {
            // As `Initialize-BenchmarkSave` leaves it. The saves area compares that itself.
            theirs.file("bench/data/AB12/settings.ini", OWN);
        }
        let input = theirs.at("jaxe/tune.txt");
        let more = json!({
            "engine": engine, "env": pairs(plan.env.iter()), "cmd": plan.cmd, "game": pairs(plan.game.iter()),
            "summary": plan.summary, "release": plan.release, "policy": plan.cpu_policy, "capture": plan.capture_once,
            "window": !options.no_gui, "bench": start.run.is_bench(), "input": start.input.then_some(input), "irradiance": options.irradiance_limit,
            "inherited": [["JAXE_STALE", "1"], ["jaxe_lower", "1"], ["JAXE_LOG", "trace"]],
        });
        cases.push(case(&ctx, "Start", &settings, more));

        let (ctx, settings, plan, engine) = made(place);
        if start.run.is_bench() {
            let account: PathBuf = saves::account(&ctx).split('\\').collect();
            slot(
                &place.at("jaxe/bench/save").join(account),
                "SARC0015",
                4,
                "bench",
            );
        }
        let basis = Basis {
            dir: place.at("game"),
            title: Title {
                exe: "Game.exe".to_owned(),
                id: "AB12".to_owned(),
            },
            settings: settings.clone(),
            hardware: Hardware::clone(&ctx.machine.get()),
            addons: Prepared {
                menus: Menus {
                    vise: false,
                    kerosene: false,
                },
                vise_wanted: false,
            },
            engine_hash: files::sha256(&engine).unwrap(),
            engine,
            recovery: None,
            unsaved: vec![],
        };
        let how = How {
            input: start.input.then(|| place.at("jaxe/tune.txt")),
            ..How::new(start.run)
        };
        let launch = basis
            .launch(&ctx, &Script::default(), &how, plan)
            .unwrap()
            .unwrap();
        ours.push((places, options, launch));
    }
    for (n, (theirs, ([place, twin], options, launch))) in ask(&cases).iter().zip(ours).enumerate()
    {
        assert_eq!(theirs["error"], Value::Null, "case {n}");
        let begun = &theirs["answer"]["started"];
        let env = |list: Pairs, place: &Place| -> BTreeMap<_, _> {
            // An empty variable is one that is not set.
            list.iter()
                .filter(|(_, value)| !value.is_empty())
                .map(|(name, value)| (name.to_owned(), plain(value, place)))
                .collect()
        };
        let mut expected = env(from(&begun["env"]), &twin);
        let rust = expected.remove("RUST_LOG");
        assert_eq!(
            rust.as_deref() == Some("info"),
            options.irradiance_limit,
            "case {n}"
        );
        assert_eq!(env(launch.env.clone(), &place), expected, "case {n}");
        let words: Vec<_> = begun["arguments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|word| plain(word.as_str().unwrap(), &twin))
            .collect();
        let own: Vec<_> = launch
            .arguments
            .iter()
            .map(|word| plain(word, &place))
            .collect();
        assert_eq!(own, words, "case {n}");
        let same = |path: &Path, name: &str| {
            assert_eq!(
                plain(path.to_str().unwrap(), &place),
                plain(begun[name].as_str().unwrap(), &twin),
                "case {n}"
            )
        };
        same(&launch.engine, "file");
        same(&launch.log.with_added_extension("err"), "log");
        same(&place.at("jaxe"), "folder");

        let notes = |place: &Place| {
            let logs = fs::read_dir(place.at("jaxe/logs")).unwrap();
            let mut found = logs
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|e| e == "txt"));
            plain(&text(&found.next().unwrap()).unwrap(), place)
        };
        let hidden = |ours: &str, theirs: &str| {
            // MERGE: goes with `protect_secrets` of the reports area.
            let end = theirs.strip_suffix("<redacted>");
            match end.filter(|name| ours.starts_with(name)) {
                Some(_) => theirs.to_owned(),
                None => ours.to_owned(),
            }
        };
        let (own, mut other) = (notes(&place), notes(&twin));
        // Only outside Windows an empty variable is one.
        other = other.replace("JAXE_EMPTY=<redacted>\n", "");
        let own: Vec<_> = own
            .lines()
            .zip(other.lines())
            .map(|(a, b)| hidden(a, b))
            .collect();
        assert_eq!(own, other.lines().collect::<Vec<_>>(), "case {n}");
        for file in [
            "local/jaxe/data/AB12/settings.ini",
            "local/jaxe/data/AB12/launcher-wrote.ini",
            "local/jaxe/data/AB12/settings-recovery.ini",
            "own/AB12/settings.ini",
            "bench/data/AB12/settings.ini",
            "bench/data/AB12/launcher-wrote.ini",
        ] {
            assert_eq!(
                text(&place.at(file)),
                text(&twin.at(file)),
                "case {n}: {file}"
            );
        }
        assert_eq!(
            place.at("jaxe/ultrawide").is_dir(),
            twin.at("jaxe/ultrawide").is_dir(),
            "case {n}"
        );
    }
}
