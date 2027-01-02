//! The made-up logs, settings and laps, and the form in which `tools/tune.ps1` takes and answers them.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::hardware::Gen;
use crate::settings::Settings;
use crate::testing;

pub type List = Vec<(String, String)>;

// ---- What goes to PowerShell ----

#[derive(Serialize)]
pub struct Cases {
    pub logs: Vec<PathBuf>,
    pub tunes: Vec<Tune>,
    pub presets: Vec<Preset>,
    pub laps: Vec<Folder>,
}

#[derive(Clone, Serialize)]
pub struct Tune {
    pub name: &'static str,
    #[serde(rename = "gen")]
    pub generation: Gen,
    pub gpu: &'static str,
    pub vram: u32,
    pub width: i32,
    pub target: u32,
    pub settings: List,
    pub runs: Vec<Run>,
}

/// How the stand-in for the game behaves when it is started.
#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    /// `fails` or `refused`, when the game does not start.
    pub start: Option<&'static str>,
    pub log: Option<String>,
    /// Written to the log after this many seconds.
    pub late: Option<String>,
    pub late_at: u64,
    /// Ends by itself after this many seconds.
    pub exits_at: Option<u64>,
    /// Does not close when asked.
    pub deaf: bool,
}

#[derive(Serialize)]
pub struct Preset {
    pub settings: List,
    pub own: &'static str,
}

#[derive(Serialize)]
pub struct Folder {
    pub root: PathBuf,
    pub dir: PathBuf,
}

// ---- What comes back ----

#[derive(Deserialize)]
pub struct Results {
    pub rates: Vec<String>,
    pub preset: List,
    pub logs: Vec<Reading>,
    pub tunes: Vec<Tuned>,
    pub presets: Vec<List>,
    pub laps: Vec<Scored>,
}

#[derive(Debug, Deserialize, PartialEq)]
pub struct Reading {
    pub started: bool,
    pub fps: Option<f64>,
}

#[derive(Deserialize)]
pub struct Tuned {
    pub quality: String,
    pub above: bool,
    pub detail: Vec<Option<String>>,
    pub problem: Option<String>,
    pub told: Vec<String>,
    pub saves: u32,
    pub settings: List,
    pub seconds: f64,
    pub runs: Vec<Ran>,
    pub files: Vec<String>,
}

#[derive(Deserialize)]
pub struct Ran {
    pub settings: List,
    pub input: Vec<String>,
    pub killed: bool,
    #[serde(rename = "leftInput")]
    pub left_input: bool,
}

#[derive(Deserialize)]
pub struct Scored {
    pub seconds: f64,
    pub result: Vec<String>,
    pub balance: Option<String>,
}

// ---- The cases ----

/// Lines as the engine writes them, one a second from `at` on, in seconds of the 19th of December.
fn log(at: u32, fps: f64, draws: u32, count: u32) -> String {
    let line = |second: u32| {
        let (day, second) = (19 + second / 86400, second % 86400);
        let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
        format!(
            "2026-12-{day}T{hour:02}:{minute:02}:{second:02}.123456Z  INFO jaxe_gpu::host: {fps:.1} fps, \
             15.0 ms/frame (test), {draws} draws/frame\n"
        )
    };
    (at..at + count).map(line).collect()
}

const NOON: u32 = 12 * 3600;

pub fn logs() -> Vec<String> {
    let world = |fps, count| log(NOON, fps, 1500, count);
    let split =
        |slow, fast| log(NOON, 20.0, 1500, 40 + slow) + &log(NOON + 40 + slow, 40.1, 1500, fast);
    let plain = world(62.5, 48);
    vec![
        String::new(),
        plain.clone(),
        world(62.5, 47),
        split(6, 5),
        split(5, 4),
        split(4, 4),
        split(4, 5),
        // A menu, and one before the world.
        log(NOON, 900.0, 1499, 60),
        log(NOON, 900.0, 1499, 60) + &log(NOON + 60, 50.0, 5000, 48),
        // Over midnight, and a clock that was set back.
        log(86380, 45.0, 1500, 48),
        log(NOON + 100, 45.0, 1500, 48) + &log(NOON, 90.0, 1500, 60),
        // Colours, other line ends, upper case and older engines without the colon.
        plain
            .replace("INFO", "\u{1b}[32mINFO\u{1b}[0m")
            .replace(" jaxe_gpu", " \u{1b}[2mjaxe_gpu"),
        plain.replace('\n', "\r\n"),
        plain.replace('\n', "\r"),
        plain.replace("fps", "FPS").replace("host:", "host"),
        plain.replace("draws/frame", "Draws/Frame"),
        format!("\u{feff}{plain}"),
        // Not a line of the engine, or not a time there is.
        plain.replace("2026-12-19T", "at 2026-12-19T"),
        plain.replace("2026-12-19T", "2026-13-19T"),
        plain.replace(":00.1", ":60.1"),
        plain.replace("62.5 fps", "- fps"),
        plain.replace("62.5", "0.0"),
        plain.replace(".123456Z", "Z"),
        // Whole numbers, and a last line that is not finished.
        plain.replace("62.5", "62") + "2026-12-19T12:00:48.1Z  INFO jaxe_gpu::host: 9",
        format!("x\u{fffd}\0\n{plain}panicked at 12 draws/frame\n"),
    ]
}

/// A run that reads this frame rate, and stands in the world until it is closed.
fn at(fps: f64) -> Run {
    Run {
        log: Some(log(NOON, fps, 1500, 48)),
        ..Run::default()
    }
}

/// The cases in which a game ended by itself or never got into the world. `jaxe.ps1` scores what their logs have by
/// then, and keeps the settings of a game that crashed. Here such a step cannot win, and `only_here` has what it says.
pub const OWN: [&str; 6] = [
    "no log",
    "crashed on the way",
    "crashed after a good reading",
    "crashed in a later step",
    "crashed on the last stretch",
    "only the menu",
];

fn defaults(changes: &[(&str, &str)]) -> List {
    let mut settings = testing::ctx("tune-parity-defaults").settings();
    // A file without it is an old one, which keeps the Classic rules.
    settings.set("ProfileRules", "Updated");
    for (key, value) in changes {
        settings.set(key, value);
    }
    list(&settings)
}

pub fn list(settings: &Settings) -> List {
    let pair = |(k, v): (&str, &str)| (k.to_owned(), v.to_owned());
    settings.iter().map(pair).collect()
}

pub fn tunes() -> Vec<Tune> {
    let rx7000 = |name, settings: &[(&str, &str)], runs| Tune {
        name,
        generation: Gen::Rdna3,
        gpu: "AMD Radeon RX 7800 XT",
        vram: 16,
        width: 2560,
        target: 60,
        settings: defaults(settings),
        runs,
    };
    let rx6000 = |name, settings: &[(&str, &str)], runs| Tune {
        generation: Gen::Rdna2,
        gpu: "AMD Radeon RX 6600",
        vram: 8,
        width: 1920,
        ..rx7000(name, settings, runs)
    };
    let all = |fps: &[f64]| fps.iter().map(|fps| at(*fps)).collect::<Vec<_>>();
    let running = |log: String| Run {
        log: Some(log),
        ..Run::default()
    };
    let own = [
        ("UpscaleQuality", "Quality"),
        ("Resolution", "1440p"),
        ("FrameRate", "30"),
        ("FrameGen", "FSR 2x"),
        ("AmdNrFgMode", "XeFG 3x"),
        ("D_lod_scale", "2"),
        ("D_reflection_quality", "ultra"),
        ("Taa", "Off"),
        ("Ultrawide", "3440x1440 (21:9)"),
    ];
    vec![
        rx7000("fast at once", &own, all(&[60.0])),
        rx7000("FSR 3.1 is enough", &own, all(&[45.0, 60.5])),
        rx7000("FSR 3.1 is slower", &own, all(&[45.0, 40.0, 65.0])),
        rx7000("FSR 3.1 is faster", &own, all(&[45.0, 52.0, 65.0])),
        rx7000(
            "FSR 3.1 is as fast",
            &own,
            all(&[45.0, 45.0, 44.0, 43.0, 42.0]),
        ),
        rx7000(
            "never fast enough",
            &own,
            all(&[45.0, 52.3, 53.0, 59.9, 50.0]),
        ),
        rx7000(
            "a version picked",
            &[("FsrVersion", "4.1 (FSR 4)")],
            all(&[45.0, 46.0, 65.0]),
        ),
        rx7000(
            "the older engine",
            &[("Engine", "RX 6000 build")],
            all(&[45.0, 46.0, 65.0]),
        ),
        rx7000(
            "native",
            &[("UpscaleQuality", "Native")],
            all(&[20.0, 25.0, 30.0, 65.0]),
        ),
        rx7000(
            "ultra quality",
            &[("UpscaleQuality", "ultra quality")],
            all(&[20.0, 19.0, 30.0, 40.0, 41.0, 42.0]),
        ),
        rx7000(
            "no quality",
            &[("UpscaleQuality", "")],
            all(&[20.0, 25.0, 30.0, 40.0, 41.0, 42.0]),
        ),
        Tune {
            width: 3840,
            ..rx7000("a wide monitor", &[], all(&[20.0, 25.0, 30.0, 40.0, 41.0]))
        },
        Tune {
            width: 3840,
            vram: 8,
            ..rx7000(
                "low end on a wide monitor",
                &[],
                all(&[20.0, 25.0, 30.0, 40.0]),
            )
        },
        Tune {
            generation: Gen::Polaris,
            gpu: "AMD Radeon RX 580 2048SP",
            vram: 8,
            ..rx7000("RX 500", &[], all(&[20.0, 25.0, 30.0, 40.0]))
        },
        Tune {
            generation: Gen::Rdna4,
            gpu: "AMD Radeon RX 9070 XT",
            target: 120,
            ..rx7000("RX 9000", &[], all(&[100.0, 110.0, 119.9, 90.0, 80.0]))
        },
        rx6000("low end has the first step", &[], all(&[25.0, 27.0, 29.0])),
        rx6000("the best is not the last", &[], all(&[25.0, 29.0, 27.0])),
        rx6000(
            "classic rules",
            &[("ProfileRules", "Classic")],
            all(&[25.0, 27.0, 29.0]),
        ),
        rx6000(
            "balanced",
            &[("UpscaleQuality", "Balanced")],
            all(&[25.0, 60.0]),
        ),
        rx6000(
            "a later one has no reading",
            &[],
            vec![at(45.0), running(log(NOON, 95.0, 1500, 47))],
        ),
        rx6000("no speed", &[], all(&[0.0])),
        rx6000(
            "no log",
            &[],
            vec![Run {
                exits_at: Some(0),
                ..Run::default()
            }],
        ),
        rx6000(
            "only the menu",
            &[],
            vec![running(log(NOON, 100.0, 1499, 60))],
        ),
        rx6000(
            "late in the world",
            &[],
            vec![Run {
                late: Some(log(NOON + 120, 62.0, 1500, 48)),
                late_at: 123,
                ..running(log(NOON, 100.0, 1499, 60))
            }],
        ),
        rx6000(
            "crashed on the way",
            &[],
            vec![Run {
                exits_at: Some(31),
                ..running(log(NOON, 70.0, 3000, 20))
            }],
        ),
        rx6000(
            "crashed after a good reading",
            &[],
            vec![Run {
                exits_at: Some(60),
                ..running(log(NOON, 70.0, 3000, 60))
            }],
        ),
        rx6000(
            "crashed in a later step",
            &[],
            vec![
                at(45.0),
                Run {
                    exits_at: Some(60),
                    ..running(log(NOON, 70.0, 3000, 60))
                },
            ],
        ),
        // In the world from the 8th second, gone in the 5 seconds before the 108th.
        rx6000(
            "crashed on the last stretch",
            &[],
            vec![Run {
                exits_at: Some(105),
                ..running(log(NOON, 70.0, 3000, 100))
            }],
        ),
        rx6000(
            "does not close",
            &[],
            vec![Run {
                deaf: true,
                ..running(log(NOON, 70.0, 3000, 90))
            }],
        ),
        rx6000(
            "not started",
            &[],
            vec![
                at(45.0),
                Run {
                    start: Some("refused"),
                    ..Run::default()
                },
            ],
        ),
        rx6000(
            "start fails",
            &[],
            vec![
                at(45.0),
                Run {
                    start: Some("fails"),
                    ..Run::default()
                },
            ],
        ),
    ]
}

pub fn presets() -> Vec<Preset> {
    let own = [
        "",
        "D_lod_scale= 0.5 ;d_grass_lod=1;Nope=3;FrameRate",
        ";;",
        " VSync=On;Extra=JAXE_A=1",
    ];
    let settings = [
        ("Resolution", "4K"),
        ("FrameGen", "FSR 2x"),
        ("D_motion_blur", "high"),
        ("Mods", "On"),
    ];
    let preset = |own| Preset {
        settings: defaults(&settings),
        own,
    };
    own.into_iter().map(preset).collect()
}

/// A benchmark folder and its performance log.
pub struct Lap {
    pub name: &'static str,
    pub lines: Vec<&'static str>,
    pub done: Option<&'static str>,
    /// `None`: the engine wrote no performance log.
    pub rows: Option<Vec<[f64; 6]>>,
    /// The processor's samples in turn, instead of the ones in `rows`.
    pub cpu: &'static [&'static str],
    pub trial: Option<&'static str>,
}

const CLEAN: [&str; 5] = [
    "lap 1 start unix=100.0 utc=2026-12-19",
    "detached camera v2, route heading",
    "viewport check pass tracked=195 samples=195",
    "detached=true camera mismatches=0",
    "fly: finished unix=125.0 frame 9",
];

/// Second, frame rate, slowest frame, processor, preparing and waiting for the card. No average ends in a 5 that is
/// rounded away: PowerShell 7 rounds that to even, Windows PowerShell up.
fn rows(low: f64, fps: f64) -> Vec<[f64; 6]> {
    let row = |second: i32| {
        let speed = match second {
            ..105 => 1.0,
            105 => low,
            _ => fps,
        };
        [f64::from(second) * 1000.0, speed, 24.5, 80.0, 10.24, 5.0]
    };
    (100..=130).map(row).collect()
}

pub fn laps() -> Vec<Lap> {
    let lap = |name, lines: &[&'static str]| Lap {
        name,
        lines: lines.to_vec(),
        done: Some("drive benchmark done\r\n"),
        rows: Some(rows(40.0, 60.0)),
        cpu: &[],
        trial: Some(r#"{"Key":"a|b"}"#),
    };
    let without = |at: usize| {
        let mut lines = CLEAN.to_vec();
        lines.remove(at);
        lines
    };
    let with = |at: usize, line| {
        let mut lines = CLEAN.to_vec();
        lines[at] = line;
        lines
    };
    let more = |line| [&CLEAN[..], &[line]].concat();
    let sampled = |name, cpu| Lap {
        cpu,
        ..lap(name, &CLEAN)
    };
    let trial = |name, trial| Lap {
        trial: Some(trial),
        ..lap(name, &CLEAN)
    };
    vec![
        lap("first lap", &CLEAN),
        trial(
            "balancing stays on",
            r#"{"Key":"a|b","Fps":70.26,"Low":42}"#,
        ),
        trial(
            "balancing is not faster",
            r#"{"Key":"a|b","Fps":60.0,"Low":42}"#,
        ),
        trial(
            "balancing has a lower low",
            r#"{"Key":"a|b","Fps":70.26,"Low":39.9}"#,
        ),
        trial("a trial without a key", "{}"),
        trial("a broken trial", "{ no"),
        Lap {
            trial: None,
            ..lap("no trial", &CLEAN)
        },
        Lap {
            rows: Some(rows(1234.5, 1234.56)),
            ..lap("thousands", &CLEAN)
        },
        lap(
            "the engine's own words",
            &with(0, "Lap 1 started unix=100.0"),
        ),
        lap("no start", &without(0)),
        lap("no detached camera", &without(1)),
        lap(
            "an older camera",
            &with(1, "detached camera v1, route heading"),
        ),
        lap("no view check", &without(2)),
        lap("two view checks", &more(CLEAN[2])),
        lap(
            "a wrong view",
            &with(2, "viewport check invalid stalled=true"),
        ),
        lap("a cut", &with(3, "detached=true camera mismatches=10")),
        lap("no camera check", &without(3)),
        lap("no end", &without(4)),
        lap("an early end", &with(4, "fly: failed unix=108.0")),
        lap("stopped before", &more("fly: stopped unix=126.0")),
        lap(
            "a camera that says when it is ready",
            &more("fly: detached camera ready recorded=1 presented=3 after 48 ms"),
        ),
        // 21 seconds count, from 105 on.
        sampled("a few samples", &["", "0", "", "42", ""]),
        sampled("zeros are samples", &["0.0"]),
        sampled("no samples", &[""]),
        sampled(
            "samples that are none",
            &["NaN", "-1", "100.1", "n/a", "1e3", "Infinity", "4 2"],
        ),
        sampled(
            "samples at the limits",
            &["100", "0", "-0.01", "100.01", " 50 ", "\"60\"", "2e1", "7."],
        ),
        lap("a death", &more("DEATH/RESPAWN 1 seen: x; unix=110.0")),
        Lap {
            done: Some("STOP: camera release failed"),
            ..lap("not done well", &CLEAN)
        },
        Lap {
            done: None,
            ..lap("not done", &CLEAN)
        },
        Lap {
            rows: None,
            ..lap("no performance log", &CLEAN)
        },
        Lap {
            rows: Some(vec![]),
            ..lap("an empty performance log", &CLEAN)
        },
        Lap {
            done: None,
            rows: None,
            trial: None,
            ..lap("nothing", &[])
        },
    ]
}

pub fn write_lap(lap: &Lap, root: PathBuf) -> Folder {
    let dir = root.join("logs").join("bench-20261219-120000");
    fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, text: &str| fs::write(dir.join(name), text).unwrap();
    if !lap.lines.is_empty() {
        write("tp-log.txt", &(lap.lines.join("\r\n") + "\r\n"));
    }
    if let Some(done) = lap.done {
        write("done.txt", done);
    }
    if let Some(trial) = lap.trial {
        write("cpu-trial.json", trial);
    }
    if let Some(rows) = &lap.rows {
        let mut csv =
            "unix_ms,seconds,fps,present_p99_ms,process_cpu_pct,preparing_ms,gpu_wait_ms,thread1\n"
                .to_owned();
        for (n, [at, fps, slowest, cpu, preparing, waiting]) in rows.iter().enumerate() {
            let cpu = match lap.cpu.len() {
                0 => cpu.to_string(),
                count => lap.cpu[n % count].to_owned(),
            };
            csv += &format!("{at},0.0,{fps},{slowest},{cpu},{preparing},{waiting},main;x\n");
        }
        fs::write(root.join("logs").join("perf-20261219-120000.csv"), csv).unwrap();
    }
    Folder { root, dir }
}
