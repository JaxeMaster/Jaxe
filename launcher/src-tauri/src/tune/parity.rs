//! Tune and the benchmark beside the PowerShell launcher's own functions, on made-up logs with a simulated clock.
//! `tools/tune.ps1` runs those, once for all of these tests.

mod cases;
mod only_here;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cases::{
    Cases, Folder, List, OWN, Reading, Results, Run, Tune, Tuned, laps, list, logs, presets, tunes,
    write_lap,
};

use super::game::{Game, Launcher};
use super::steps::{Display, Steps};
use super::{agrees, auto, bench, display, measure, offered};
use crate::ctx::Ctx;
use crate::files::TempDir;
use crate::pairs::Pairs;
use crate::settings::Settings;
use crate::testing;
use crate::text;
use crate::ui::{Done, Script, Stop, Ui};

/// The cases and what PowerShell made of them. Their files are gone by then.
struct Compared {
    cases: Cases,
    results: Results,
}

/// One that is missing, and all the others.
fn write_logs(folder: &Path) -> Vec<PathBuf> {
    let mut paths = vec![folder.join("missing.log.err")];
    for (i, text) in logs().iter().enumerate() {
        let path = folder.join(format!("run-{i}.log.err"));
        fs::write(&path, text).unwrap();
        paths.push(path);
    }
    paths
}

fn write_laps(folder: &Path) -> Vec<Folder> {
    let laps = laps();
    let laps = laps.iter().enumerate();
    laps.map(|(i, lap)| write_lap(lap, folder.join(i.to_string())))
        .collect()
}

fn compared() -> &'static Compared {
    static ONCE: OnceLock<Compared> = OnceLock::new();
    ONCE.get_or_init(|| {
        let dir = TempDir::new("tune-parity").unwrap();
        let folder = |name: &str| {
            let path = dir.path().join(name);
            fs::create_dir(&path).unwrap();
            path
        };
        let work = folder("work");
        let cases = Cases {
            logs: write_logs(&folder("logs")),
            tunes: tunes(),
            presets: presets(),
            laps: write_laps(&folder("laps")),
        };
        let (input, output) = (dir.path().join("in.json"), dir.path().join("out.json"));
        fs::write(&input, serde_json::to_vec(&cases).unwrap()).unwrap();
        let path = |path: &Path| path.to_str().unwrap().to_owned();
        let args = [
            "-In",
            &path(&input),
            "-Out",
            &path(&output),
            "-Work",
            &path(&work),
        ];
        testing::script("tune.ps1", &args);
        let results = serde_json::from_slice(&fs::read(output).unwrap()).unwrap();
        Compared { cases, results }
    })
}

// ---- The same here ----

/// What the stand-in for the game did.
#[derive(Default)]
struct Seen {
    settings: Vec<List>,
    killed: Vec<Cell<bool>>,
    time: Cell<Duration>,
}

struct Played {
    run: Run,
    log: PathBuf,
    at: Duration,
    late: bool,
    closed: bool,
    number: usize,
    seen: Rc<RefCell<Seen>>,
}

impl Game for Played {
    fn ended(&mut self) -> bool {
        let exits = self.run.exits_at.map(Duration::from_secs);
        self.closed || exits.is_some_and(|at| self.elapsed() >= at)
    }

    fn ask_to_close(&mut self) {
        self.closed = !self.run.deaf;
    }

    fn kill(&mut self) {
        self.closed = true;
        self.seen.borrow().killed[self.number].set(true);
    }

    fn elapsed(&self) -> Duration {
        self.seen.borrow().time.get() - self.at
    }

    fn sleep(&mut self, time: Duration) {
        let now = self.seen.borrow().time.get() + time;
        self.seen.borrow().time.set(now);
        if !self.late && self.elapsed() >= Duration::from_secs(self.run.late_at) {
            self.late = true;
            if let Some(late) = &self.run.late {
                let log = fs::read_to_string(&self.log).unwrap();
                fs::write(&self.log, log + late).unwrap();
            }
        }
    }
}

struct Stand<'a> {
    case: &'a Tune,
    detail: Vec<String>,
    quality: String,
    dir: TempDir,
    seen: Rc<RefCell<Seen>>,
    /// Runs when the game starts, for what the player does meanwhile.
    meanwhile: Box<dyn Fn() + 'a>,
}

impl Launcher for Stand<'_> {
    /// As `Get-Launch` in tools/tune.ps1.
    fn plan(&self, settings: &Settings) -> Pairs {
        let quality = match settings.get("UpscaleQuality") {
            q if q.eq_ignore_ascii_case("Profile") => &self.quality,
            q => q,
        };
        let quality = match quality {
            "Monitor" | "" => "default".to_owned(),
            q => q.to_lowercase(),
        };
        let fsr = if settings.get("FsrVersion").starts_with("3.1") {
            "3.1"
        } else {
            "4.1"
        };
        let mut game =
            Pairs::from_iter([("upscaler_mode", quality.as_str()), ("fsr_version", fsr)]);
        for (name, profile) in ["lod_scale", "grass_lod", "small_cull_threshold"]
            .iter()
            .zip(&self.detail)
        {
            let own = settings.get(&format!("D_{name}"));
            game.set(
                name,
                if own.eq_ignore_ascii_case("Profile") {
                    profile
                } else {
                    own
                },
            );
        }
        game
    }

    fn start(&self, settings: &Settings) -> Done<Option<(PathBuf, Box<dyn Game>)>> {
        (self.meanwhile)();
        let number = self.seen.borrow().settings.len();
        let run = self
            .case
            .runs
            .get(number)
            .expect("one run more than expected")
            .clone();
        {
            let mut seen = self.seen.borrow_mut();
            seen.settings.push(list(settings));
            seen.killed.push(Cell::new(false));
        }
        match run.start {
            Some("fails") => return Err(text!("app.actionFailed").into()),
            Some(_) => return Ok(None),
            None => {}
        }
        let log = self.dir.path().join(format!("run-{}.log.err", number + 1));
        if let Some(text) = &run.log {
            fs::write(&log, text).unwrap();
        }
        let at = self.seen.borrow().time.get();
        let game = Played {
            run,
            log: log.clone(),
            at,
            late: false,
            closed: false,
            number,
            seen: self.seen.clone(),
        };
        Ok(Some((log, Box::new(game))))
    }
}

fn stand<'a>(
    case: &'a Tune,
    expected: &'a Tuned,
    meanwhile: Box<dyn Fn() + 'a>,
) -> (Stand<'a>, Display<'a>) {
    // PowerShell's own `Get-ProfileDisplay`, through what `tune` uses for it.
    let display = display(&expected.quality, expected.above);
    let stand = Stand {
        case,
        detail: expected
            .detail
            .iter()
            .map(|v| v.clone().unwrap_or_default())
            .collect(),
        quality: expected.quality.clone(),
        dir: TempDir::new("tune-stand").unwrap(),
        seen: Rc::default(),
        meanwhile,
    };
    (stand, display)
}

fn install(name: &str, settings: &List) -> testing::Test {
    let test = testing::ctx(name);
    let settings: Vec<_> = settings
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    test.ctx.change(&settings).unwrap();
    test
}

fn differences<'a>(a: &'a List, b: &'a List) -> BTreeMap<&'a str, (&'a str, &'a str)> {
    let b: BTreeMap<_, _> = b.iter().map(|(k, v)| (k.to_lowercase(), v)).collect();
    let pairs = a
        .iter()
        .filter(|(k, v)| b.get(&k.to_lowercase()) != Some(&v));
    pairs
        .map(|(k, v)| {
            (
                k.as_str(),
                (v.as_str(), b.get(&k.to_lowercase()).map_or("(none)", |v| v)),
            )
        })
        .collect()
}

/// The report without the time in its file's name.
fn untimed(report: &str) -> String {
    let stamp = regex::Regex::new(r"tune-\d{8}-\d{6}\.txt").unwrap();
    let report = stamp.replace_all(report, "tune-*.txt");
    report.replace("\r\n", "\n").trim_end().to_owned()
}

#[test]
fn a_log_has_the_reading_that_powershell_finds() {
    let results = &compared().results;
    let dir = TempDir::new("tune-logs").unwrap();
    let logs = write_logs(dir.path());
    assert_eq!(logs.len(), results.logs.len());
    for (path, expected) in logs.iter().zip(&results.logs) {
        let here = Reading {
            started: measure::started(path),
            fps: measure::fps(path),
        };
        assert_eq!(here, *expected, "{}", path.file_name().unwrap().display());
    }
    // Both sides could agree on nothing.
    assert!(results.logs.iter().filter(|log| log.fps.is_some()).count() > 10);
}

#[test]
fn tune_runs_saves_and_reports_what_powershell_does() {
    let Compared { cases, results } = compared();
    assert_eq!(cases.tunes.len(), results.tunes.len());
    // Every answer of `Get-ProfileDisplay` that Tune tells apart, or a mix-up would go unnoticed.
    let suits = results.tunes.iter();
    let suits: BTreeSet<_> = suits.map(|t| (t.quality.as_str(), t.above)).collect();
    for (quality, above) in [
        ("Monitor", true),
        ("Monitor", false),
        ("Quality", true),
        ("Performance", false),
    ] {
        assert!(suits.contains(&(quality, above)), "{suits:?}");
    }
    for (case, expected) in cases.tunes.iter().zip(&results.tunes) {
        let name = case.name;
        let test = install(
            &format!("tune-parity-{}", name.replace(' ', "-")),
            &case.settings,
        );
        let (stand, display) = stand(case, expected, Box::new(|| {}));
        let ui = Script::answering(&[Some(0)]);
        assert!(agrees(&ui, case.target));
        let settings = test.settings();
        let steps = Steps::new(&settings, case.generation, &display);
        let runs = auto::run(&ui, &stand, steps, case.target);
        let seen = stand.seen.borrow();

        assert_eq!(seen.settings.len(), expected.runs.len(), "{name}: runs");
        for (i, (here, there)) in seen.settings.iter().zip(&expected.runs).enumerate() {
            assert_eq!(
                differences(here, &there.settings),
                BTreeMap::new(),
                "{name}: run {}",
                i + 1
            );
            assert_eq!(there.input, auto::INPUT.lines().collect::<Vec<_>>());
            assert_eq!(
                seen.killed[i].get(),
                there.killed,
                "{name}: killed {}",
                i + 1
            );
            assert!(!there.left_input);
        }
        assert_eq!(
            seen.time.get().as_secs_f64(),
            expected.seconds,
            "{name}: seconds"
        );
        if OWN.contains(&name) {
            // The same runs for the same time. What comes of them is different on purpose.
            continue;
        }
        let stays = |run: &Run| run.exits_at.is_none();
        assert!(case.runs.iter().all(stays), "{name} belongs to OWN");
        if expected.problem.is_some() {
            assert!(runs.is_err() && expected.files.is_empty(), "{name}");
            assert_eq!(list(&test.settings()), case.settings, "{name}");
            continue;
        }

        let report = auto::finish(&test.ctx, runs.unwrap(), case.target);
        assert_eq!(
            untimed(&report.english),
            untimed(&expected.told[1]),
            "{name}: report"
        );
        assert_eq!(
            ui.told()[0].replace('\n', "\n\n"),
            expected.told[0],
            "{name}: question"
        );
        let shown: Vec<_> = report.lines.iter().map(|line| line.english()).collect();
        let paragraphs = report.english.split('\n').filter(|line| !line.is_empty());
        assert_eq!(shown, paragraphs.collect::<Vec<_>>(), "{name}: shown");
        let files = fs::read_dir(test.install.logs()).unwrap().flatten();
        let files: Vec<_> = files
            .map(|file| fs::read_to_string(file.path()).unwrap())
            .collect();
        assert_eq!(files.len(), 1, "{name}");
        assert_eq!(
            untimed(&files[0]),
            untimed(&expected.files[0]),
            "{name}: file"
        );
        assert_eq!(
            differences(&list(&test.settings()), &expected.settings),
            BTreeMap::new(),
            "{name}: saved"
        );
        let changed = differences(&case.settings, &expected.settings).len();
        assert_eq!(expected.saves > 0, changed > 0, "{name}");
        let known = test.facts()["tune"]["changes"].as_array().unwrap().len();
        assert_eq!(known, changed, "{name}: undo");
    }
}

#[test]
fn every_cap_of_powershell_can_be_a_target_and_nothing_else() {
    let rates = &compared().results.rates;
    let targets: Vec<u32> = rates.iter().filter_map(|rate| rate.parse().ok()).collect();
    assert_eq!(targets.len(), 9);
    for target in 0..=1000 {
        assert_eq!(offered(target), targets.contains(&target), "{target}");
    }
}

#[test]
fn the_benchmark_runs_with_the_settings_of_powershell() {
    let Compared { cases, results } = compared();
    let preset: List = bench::PRESET
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    assert_eq!(preset, results.preset);
    for (case, expected) in cases.presets.iter().zip(&results.presets) {
        let test = install(&format!("tune-preset-{}", case.own.len()), &case.settings);
        let (settings, run) = bench::settings(&test.settings(), case.own);
        assert_eq!(
            differences(&list(&settings), expected),
            BTreeMap::new(),
            "{}",
            case.own
        );
        let kind = &expected.iter().find(|(key, _)| key == "_Bench").unwrap().1;
        assert_eq!(
            run,
            crate::launch::Run::Bench {
                custom: kind == "custom"
            },
            "{}",
            case.own
        );
    }
}

#[test]
fn a_lap_is_scored_as_bench_watch_does() {
    let Compared { cases, results } = compared();
    let dir = TempDir::new("tune-laps").unwrap();
    let folders = write_laps(dir.path());
    assert_eq!(folders.len(), results.laps.len());
    for (i, (folder, expected)) in folders.iter().zip(&results.laps).enumerate() {
        let name = laps()[i].name;
        let logs = folder.root.join("logs");
        // The lines name files, and PowerShell had its own copy of them.
        let there = cases.laps[i].root.to_str().unwrap();
        let here = folder.root.to_str().unwrap();
        let expected_lines: Vec<_> = expected
            .result
            .iter()
            .map(|line| line.replace(there, here))
            .collect();
        let seen = Rc::<RefCell<Seen>>::default();
        seen.borrow_mut().killed.push(Cell::new(false));
        let mut game = Played {
            run: Run {
                exits_at: Some(0),
                ..Run::default()
            },
            log: PathBuf::new(),
            at: Duration::ZERO,
            late: true,
            closed: false,
            number: 0,
            seen: seen.clone(),
        };
        bench::watch(&Script::default(), &mut game, &folder.dir).unwrap();
        assert_eq!(
            game.elapsed().as_secs_f64(),
            expected.seconds,
            "{name}: seconds"
        );
        assert!(seen.borrow().killed[0].get());

        let lines: Vec<_> = bench::result(&logs, &folder.dir)
            .iter()
            .map(|line| line.english())
            .collect();
        assert_eq!(lines, expected_lines, "{name}");
        let written = fs::read_to_string(folder.dir.join("result.txt")).unwrap();
        let written: Vec<_> = written.trim_start_matches('\u{feff}').lines().collect();
        assert_eq!(written, expected_lines, "{name}: result.txt");
        // Windows PowerShell writes 40 where the others write 40.0.
        let number = |value: serde_json::Value| value.as_f64().map_or(value, |n| n.into());
        let json = |text: &str| -> BTreeMap<String, serde_json::Value> {
            let read: BTreeMap<_, _> =
                serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap();
            read.into_iter().map(|(k, v)| (k, number(v))).collect()
        };
        let balance = fs::read_to_string(logs.join("cpu-balance.json")).ok();
        assert_eq!(
            balance.as_deref().map(json),
            expected.balance.as_deref().map(json),
            "{name}: balance"
        );
    }
}
