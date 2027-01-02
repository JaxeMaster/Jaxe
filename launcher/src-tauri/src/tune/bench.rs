//! `Start-Benchmark`: one start of the game with fixed settings, scored once its drive is over.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::game::{Engine, Game, wait};
use super::history;
use super::report::{self, End, Report};
use super::score::{self, Scored};
use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::files;
use crate::launch::Run;
use crate::reports::Shield;
use crate::settings::Settings;
use crate::start::{self, How};
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Stop, Ui};

/// `$BenchPreset`: Series X graphics as the profile has them, 1080p with FSR 4 at native size, 60 fps, and nothing
/// that differs from PC to PC. Without the cap the menus ran at about 1000 fps and the driver removed the device.
pub const PRESET: [(&str, &str); 57] = [
    ("GenericProfile", "Off"),
    ("Profile", "High end"),
    ("Console", "Series X"),
    ("Resolution", "1080p"),
    ("Upscaler", "FSR"),
    ("UpscaleQuality", "Native"),
    ("FsrVersion", "4.1 (FSR 4)"),
    ("Taa", "Default"),
    ("FrameRate", "60"),
    ("FrameGen", "Off"),
    ("AntiLag", "Off"),
    ("Hdr", "Off"),
    ("Ultrawide", "Off"),
    ("Window", "Borderless"),
    ("RayTracing", "Profile"),
    ("MemoryManagement", "Auto"),
    ("StreamBudget", "Auto"),
    ("Vignette", "Off"),
    ("DepthOfField", "Off"),
    ("SpeckleFilter", "Off"),
    ("HeatHaze", "Off"),
    ("ModMenu", "Off"),
    ("Kerosene", "Off"),
    ("Multiplayer", "Off"),
    ("Overlay", "Off"),
    ("D_full_size_glass", "Profile"),
    ("D_full_size_water", "Profile"),
    ("D_screen_lighting", "Profile"),
    ("D_texture_detail", "Profile"),
    ("D_texture_streaming_quality", "Profile"),
    ("D_lod_scale", "Profile"),
    ("D_grass_lod", "Profile"),
    ("D_small_cull_threshold", "Profile"),
    ("D_directional_shadow_quality", "Profile"),
    ("D_reflection_quality", "Profile"),
    ("D_global_illumination_quality", "Profile"),
    ("D_volumetrics_quality", "Profile"),
    ("D_particle_quality", "Profile"),
    ("D_hair_gpu_memory_budget", "Profile"),
    ("D_rt_directional_shadows", "Profile"),
    ("D_rt_dynamic_shadows", "Profile"),
    ("D_motion_blur", "off"),
    ("D_upscaler_sharpening", "Profile"),
    ("D_lens_flare_intensity", "Profile"),
    ("D_exposure", "Profile"),
    ("DrawDistance", "100%"),
    ("FastSimulation", "Off"),
    ("CrowdDensity", "100%"),
    ("TrafficDensity", "100%"),
    ("AmdNrEnabled", "Off"),
    ("AmdNrFgMode", "Off"),
    ("AmdNrRuntime", "Off"),
    ("AmdNrRayRegen", "Off"),
    ("AmdNrRtgi", "Off"),
    ("AmdNrGi", "Off"),
    ("AmdNrLook", "Off"),
    ("AmdNrFsr4Fast", "Off (Stock)"),
];

/// How long the drive may take, and how long the engine may take to show up as running.
const LONGEST: Duration = Duration::from_secs(25 * 60);
const STARTING: Duration = Duration::from_secs(60);
const PAUSE: Duration = Duration::from_secs(2);

/// Test runs only: `D_x=v;D_y=w` measures single settings against the preset.
const OWN_SETTINGS: &str = "JAXE_BENCH_SET";

/// Whether `Confirm-Rx6000Bench` asks: the drive needs the newest engine, which is not the one these cards play on.
pub fn needs_consent(settings: &Settings) -> bool {
    settings.is("Engine", "RX 6000 build")
}

/// The settings of the run, which are never saved, and what kind of run they make it.
pub fn settings(saved: &Settings, own: &str) -> (Settings, Run) {
    let mut settings = saved.clone();
    for (key, value) in PRESET {
        settings.set(key, value);
    }
    for (key, value) in own
        .split(';')
        .filter_map(|entry| entry.trim_start().split_once('='))
    {
        let known = settings
            .iter()
            .map(|(k, _)| k)
            .find(|k| k.eq_ignore_ascii_case(key));
        if let Some(key) = known {
            settings.set(key, value.trim());
        }
    }
    let custom = !own.is_empty();
    (settings, Run::Bench { custom })
}

pub fn run(ctx: &Arc<Ctx>, ui: &dyn Ui) -> Done {
    let own = std::env::var(OWN_SETTINGS).unwrap_or_default();
    let (settings, run) = settings(&ctx.settings(), &own);
    let Some(started) = start::start(ctx, ui, &settings, &How::new(run))? else {
        return Ok(());
    };
    let Some(dir) = started.bench else {
        return Ok(());
    };
    let _running = Running::new(&dir);
    ui.step(text!("tune.bench.runs"), None);
    let mut game = Engine::benchmark(started.child);
    let mut end = watch(ui, &mut game, &dir)?;
    if end == End::Gone(None) {
        end = End::Gone(game.code());
    }
    drop(game);
    let notes = notes(&ctx.install.logs(), &started.log);
    let (scored, mut lines) = scored(&ctx.install.logs(), &dir, &notes);
    lines.insert(0, text!("tune.bench.title"));
    let written = write_report(ctx, &settings, &started.log, &notes, &dir, &scored, end);
    match written {
        // The window shows the report, which says more, with what was decided and what could not be written.
        Ok(id) if !ctx.options.no_gui => {
            let notes: Vec<_> = lines.iter().filter(|line| is_note(line)).collect();
            ctx.fact(FACT, &json!({ "id": id, "notes": notes }));
        }
        Ok(_) => ui.say(Kind::Info, lines),
        Err(error) => {
            lines.push(text!("app.fileError", &error));
            ui.say(Kind::Info, lines);
        }
    }
    Ok(())
}

/// The folder's name of the benchmark that this launcher runs, until it is scored or given up.
static RUNNING: Mutex<Option<String>> = Mutex::new(None);

struct Running;

impl Running {
    fn new(dir: &Path) -> Self {
        let name = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) = name;
        Self
    }

    fn name() -> Option<String> {
        RUNNING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// Until the drive wrote that it is done, then ends the game. It would stand there for ever.
pub fn watch(ui: &dyn Ui, game: &mut dyn Game, dir: &Path) -> Done<End> {
    let done = dir.join("done.txt");
    let mut gone = false;
    while !done.exists() && game.elapsed() < LONGEST {
        wait(ui, game, PAUSE)?;
        if game.elapsed() > STARTING && game.ended() {
            gone = true;
            break;
        }
    }
    // What it wrote in its last moment counts.
    let end = match (done.exists(), gone) {
        (true, _) => End::Done,
        (false, true) => End::Gone(None),
        (false, false) => End::Late,
    };
    wait(ui, game, PAUSE)?;
    game.kill();
    ui.check()?;
    Ok(end)
}

/// Scores the lap and writes `result.txt` beside its log.
#[cfg(test)]
pub fn result(logs: &Path, dir: &Path) -> Vec<Text> {
    scored(logs, dir, "").1
}

/// The lap's score, and what the player is told: its lines, and why `result.txt` has them not.
fn scored(logs: &Path, dir: &Path, notes: &str) -> (Scored, Vec<Text>) {
    let scored = score::score(logs, dir, report::has_diagnostics(notes));
    let mut lines = scored.lines.clone();
    let english: Vec<_> = lines.iter().map(|line| line.english() + "\r\n").collect();
    let text = format!("\u{feff}{}", english.concat());
    if let Err(error) = files::write_whole(&dir.join("result.txt"), text.as_bytes()) {
        lines.push(text!("app.fileError", &error));
    }
    (scored, lines)
}

/// Whether the window shows this line of the result with the report: what was decided about CPU balancing, and a
/// file that could not be written. The figures are in the report.
fn is_note(line: &Text) -> bool {
    line.key.starts_with("tune.bench.trial")
        || matches!(
            line.key.as_str(),
            "tune.bench.compiled" | "tune.bench.diagnostics" | "app.fileError"
        )
}

/// The fact that names the run this launcher scored last: `{ id, notes }`.
const FACT: &str = "benchmark";
/// How much of the end of the game's log is looked at for a crash.
const LOG_END: u64 = 256 * 1024;

/// The end of a file as text, empty without it.
fn end_of(path: &Path) -> String {
    let read = || -> io::Result<Vec<u8>> {
        let mut file = fs::File::open(path)?;
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(LOG_END)))?;
        let mut bytes = vec![];
        file.take(LOG_END).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    static COLOUR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*m").expect("a valid pattern"));
    let text = String::from_utf8_lossy(&read().unwrap_or_default()).into_owned();
    COLOUR.replace_all(&text, "").into_owned()
}

/// `settings-<stamp>.txt` of the start with this log, empty without it.
fn notes(logs: &Path, log: &Path) -> String {
    static STAMP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^run-([0-9]{8}-[0-9]{6}(?:-[0-9]+)?)\.").expect("a valid pattern")
    });
    let name = log.file_name().unwrap_or_default().to_string_lossy();
    let stamp = STAMP.captures(&name).map(|found| found[1].to_owned());
    let notes = stamp.and_then(|stamp| fs::read(logs.join(format!("settings-{stamp}.txt"))).ok());
    String::from_utf8_lossy(&notes.unwrap_or_default()).into_owned()
}

/// Writes `report.json` and `report.txt` into the benchmark's folder, and returns the folder's name.
fn write_report(
    ctx: &Ctx,
    settings: &Settings,
    log: &Path,
    notes: &str,
    dir: &Path,
    scored: &Scored,
    end: End,
) -> io::Result<String> {
    let id = dir.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let id = id.to_string_lossy().into_owned();
    // Without the tester's own values nobody knows what to hide.
    let own = ctx.store.private(&["TesterKey", "TesterName"]);
    let own = own.map_err(|_| io::Error::other("jaxe.ini cannot be read"))?;
    let shield = Shield::here().hiding(&own);
    let run = report::Run {
        id: &id,
        made: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        end,
        log: &end_of(log),
        notes,
        settings: PRESET
            .iter()
            .map(|(key, _)| ((*key).to_owned(), settings.get(key).to_owned()))
            .collect(),
        driver: &ctx.machine.for_rules(settings).driver,
    };
    report::write(dir, &report::build(scored, &run, &shield))?;
    Ok(id)
}

/// A run as the window gets it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Shown {
    #[serde(flatten)]
    report: Report,
    /// `report.txt`, to copy.
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

/// What the window asks about benchmarks that ran. Nothing here changes a file.
pub fn action(ctx: &Ctx, name: &str, value: serde_json::Value) -> Reply {
    let logs = ctx.install.logs();
    // Without the tester's own values nobody knows what to hide in an older run's lines.
    let shield = || {
        let own = ctx.store.private(&["TesterKey", "TesterName"]);
        let own = own.map_err(|_| Refusal::from(Stop::from(text!("app.unreadable"))))?;
        Ok::<_, Refusal>(Shield::here().hiding(&own))
    };
    match name {
        "history" => {
            let Nothing {} = input(value)?;
            let running = Running::name();
            let history = history::list(&logs, &shield()?, running.as_deref());
            reply(json!({ "runs": history.runs, "total": history.total }))
        }
        "report" => {
            let Id { id } = input(value)?;
            let shield = shield()?;
            let mut report = history::one(&logs, &id, &shield).ok_or(Refusal::Unknown)?;
            report.frames = vec![];
            // The window asks by the folder's name. The text can be passed on, so it has the cleaned one.
            report.id = report::clean(&shield, &id);
            let text = report::text(&report);
            report.id = id;
            reply(Shown { report, text })
        }
        "frames" => {
            let Id { id } = input(value)?;
            let report = history::one(&logs, &id, &shield()?).ok_or(Refusal::Unknown)?;
            reply(report.frames)
        }
        _ => Err(Refusal::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_told_what_was_decided_and_what_could_not_be_written() {
        let shown = |line: Text| is_note(&line);
        assert!(shown(text!("tune.bench.trialFirst")));
        assert!(shown(text!("tune.bench.trialSet", "on", "1.0")));
        assert!(shown(text!("tune.bench.trialFailed")));
        assert!(shown(text!("tune.bench.compiled")));
        assert!(shown(text!("tune.bench.diagnostics")));
        assert!(shown(text!("app.fileError", "no")));
        // The report has these.
        assert!(!shown(text!("tune.bench.title")));
        assert!(!shown(text!("tune.bench.log", "perf.csv")));
        assert!(!shown(text!("tune.line", "viewport check pass")));
    }
    use crate::testing;
    use crate::ui::Script;
    use std::path::PathBuf;
    use std::time::Duration;

    /// A game by the clock: when it ends by itself, and when its drive is done.
    struct Clock<'a> {
        at: Duration,
        ends: Option<u64>,
        /// The second its drive is done at, and the folder that hears of it.
        done: Option<(u64, &'a Path)>,
        killed: bool,
    }

    impl Game for Clock<'_> {
        fn ended(&mut self) -> bool {
            self.killed || self.ends.is_some_and(|ends| self.at.as_secs() >= ends)
        }

        fn ask_to_close(&mut self) {}

        fn kill(&mut self) {
            self.killed = true;
        }

        fn elapsed(&self) -> Duration {
            self.at
        }

        fn sleep(&mut self, time: Duration) {
            self.at += time;
            if let Some((_, dir)) = self.done.filter(|(at, _)| self.at.as_secs() >= *at) {
                fs::write(dir.join("done.txt"), "drive benchmark done").unwrap();
            }
        }
    }

    #[test]
    fn the_watch_tells_a_drive_that_ended_from_a_game_that_went_and_one_that_hangs() {
        let test = testing::ctx("bench-watch-ends");
        let ends = |ends, done: Option<u64>, name: &str| {
            let dir = test.dir().join(name);
            fs::create_dir_all(&dir).unwrap();
            let mut game = Clock {
                at: Duration::ZERO,
                ends,
                done: done.map(|at| (at, dir.as_path())),
                killed: false,
            };
            let end = watch(&Script::default(), &mut game, &dir).unwrap();
            assert!(game.killed);
            (end, game.at.as_secs())
        };
        assert_eq!(ends(None, Some(200), "done"), (End::Done, 202));
        // In its first minute the engine is not there yet.
        assert_eq!(ends(Some(10), None, "gone"), (End::Gone(None), 64));
        assert_eq!(ends(Some(300), None, "later"), (End::Gone(None), 302));
        assert_eq!(ends(None, None, "late"), (End::Late, 25 * 60 + 2));
        // Done, and gone in the same moment.
        assert_eq!(ends(Some(200), Some(200), "both"), (End::Done, 202));
    }

    /// A lap of 80 s at 50 fps in a made-up install, with these columns for the shaders in the measured part.
    fn lap(test: &testing::Test, misses: &str, making: &str) -> PathBuf {
        let logs = &test.ctx.install.logs();
        let dir = logs.join("bench-20261224-120000");
        fs::create_dir_all(&dir).unwrap();
        let lines = [
            "route: 12 points, 1600.0 m a lap, 1 laps, speed=20, up 30 m",
            "detached camera v2, route heading",
            "viewport check required route_blake3=00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
            "lap 1 start unix=1000.000 utc=2026-12-24T11:00:00Z",
            "viewport check pass tracked=195 samples=195",
            "detached=true camera mismatches=0",
            "fly: finished: 1 lap(s), 1600.0 m in 4000 frames unix=1080.000 frame 4005",
        ];
        fs::write(dir.join("tp-log.txt"), lines.join("\r\n")).unwrap();
        fs::write(dir.join("done.txt"), "drive benchmark done").unwrap();
        fs::write(dir.join("cpu-trial.json"), r#"{"Key":"a|b"}"#).unwrap();
        let mut csv = "unix_ms,seconds,fps,present_p99_ms,process_cpu_pct,preparing_ms,gpu_wait_ms,thread1,thread1_pct,\
            ram_private_mb,vram_used_mb,vram_budget_mb,pipelines_making,shader_cache_hits,shader_cache_misses,present_us\n"
            .to_owned();
        let frames = ["20000"; 50].join(" ");
        for second in 995..=1085 {
            let (misses, making) = match second {
                1040 => (misses, making),
                1041.. => (misses, "0"),
                _ => ("7", "0"),
            };
            csv += &format!(
                "{second}000,0.0,50.0,20.0,40.0,4.0,9.0,main,71.5,4096,6000,8000,{making},90,{misses},{frames}\n"
            );
        }
        fs::write(logs.join("perf-20261224-120000.csv"), csv).unwrap();
        let notes = "Made-up CPU | 16 threads | 32 GB RAM | Made-up GPU RDNA4 16 GB\r\nSeries X, BENCHMARK RUN\r\n\
            engine=C:\\made\\up\\jaxe.exe sha256=00000000000000000000000000000000000000000000000000000000000000aa rxStamp= flareControl=True\r\n\
            release=2026.12.20.3 mode=benchmark startedUtc=2026-12-24T11:00:00Z\r\n";
        fs::write(logs.join("settings-20261224-115900.txt"), notes).unwrap();
        fs::write(
            logs.join("run-20261224-115900.log.err"),
            "INFO title: suspending (window closed)\n",
        )
        .unwrap();
        dir
    }

    fn finish(test: &testing::Test, dir: &Path, end: End) -> (Vec<String>, serde_json::Value) {
        let ctx = &test.ctx;
        let logs = ctx.install.logs();
        let log = logs.join("run-20261224-115900.log.err");
        let notes = notes(&logs, &log);
        let (scored, lines) = scored(&logs, dir, &notes);
        let (settings, _) = settings(&ctx.settings(), "");
        let id = write_report(ctx, &settings, &log, &notes, dir, &scored, end).unwrap();
        let shown = action(ctx, "report", json!({ "id": id })).unwrap();
        (lines.iter().map(Text::english).collect(), shown)
    }

    #[test]
    fn a_warm_lap_decides_the_cpu_balancing_and_its_report_reaches_the_window() {
        let test = testing::ctx("bench-report-warm");
        let dir = lap(&test, "7", "0");
        let (lines, shown) = finish(&test, &dir, End::Done);
        let avg = "avg 50.0 fps | 1% low 50.0 | 5% low 50.0 | seconds at 58+ fps 0% | worst p99 frame 20.0 ms | 76 s | deaths 0";
        assert_eq!(lines[1], avg);
        assert!(lines.contains(&"CPU balancing was on. Run the benchmark again to compare it with the original worker settings.".to_owned()));
        let balance = fs::read_to_string(test.ctx.install.logs().join("cpu-balance.json")).unwrap();
        assert!(
            balance.contains("\"Fps\": 50.0") && balance.contains("\"Low\": 50.0"),
            "{balance}"
        );
        let result = fs::read_to_string(dir.join("result.txt")).unwrap();
        assert!(result.contains(&format!("{avg}\r\n")));

        assert_eq!(shown["state"], "comparable");
        assert_eq!(shown["reasons"], json!([]));
        assert_eq!(shown["id"], "bench-20261224-120000");
        assert_eq!(shown["route"], "00112233445566778899aabbccddeeff".repeat(2));
        assert_eq!(shown["release"], "2026.12.20.3");
        assert_eq!(shown["cap"], 60);
        assert_eq!(shown["settings"]["Resolution"], "1080p");
        // 75 whole seconds of 50 frames of 20 ms.
        assert_eq!(shown["figures"]["frames"], 3750);
        assert_eq!(shown["figures"]["fpsAverage"], 50.0);
        assert_eq!(shown["figures"]["low01"], 50.0);
        assert_eq!(shown["figures"]["thread"], "main");
        assert_eq!(shown["figures"]["vramLeft"], 2000.0);
        assert_eq!(
            (&shown["hasFrames"], &shown["frames"]),
            (&json!(true), &json!([]))
        );
        let id = json!({ "id": "bench-20261224-120000" });
        let frames = action(&test.ctx, "frames", id).unwrap();
        assert_eq!(frames.as_array().unwrap().len(), 75);
        assert_eq!(
            (&frames[0]["from"], &frames[74]["to"]),
            (&json!(0), &json!(75_000))
        );
        assert_eq!(frames[74]["us"].as_array().unwrap().len(), 50);
        let history = action(&test.ctx, "history", json!({})).unwrap();
        assert_eq!(history["total"], 1);
        assert_eq!(history["runs"][0]["figures"], shown["figures"]);
        assert_eq!(history["runs"][0]["frames"], json!([]));
        let text = fs::read_to_string(dir.join("report.txt")).unwrap();
        assert_eq!(shown["text"], text.trim_start_matches('\u{feff}'));
        assert!(
            !text.contains("made\\up")
                && !text
                    .to_lowercase()
                    .contains(&test.dir().display().to_string().to_lowercase())
        );
    }

    #[test]
    fn a_lap_that_still_compiled_is_marked_and_decides_nothing() {
        for (name, misses, making) in [("misses", "9", "0"), ("pipelines", "7", "3")] {
            let test = testing::ctx(&format!("bench-report-{name}"));
            let dir = lap(&test, misses, making);
            let (lines, shown) = finish(&test, &dir, End::Done);
            // The same line as for a warm lap.
            assert!(
                lines[1].starts_with("avg 50.0 fps | 1% low 50.0 |"),
                "{lines:?}"
            );
            let said = "This lap still compiled shaders, so it does not decide about CPU balancing. Run the benchmark again.";
            assert!(lines.contains(&said.to_owned()), "{lines:?}");
            assert!(!test.ctx.install.logs().join("cpu-balance.json").exists());
            assert_eq!(shown["state"], "rejected");
            assert_eq!(shown["reasons"], json!(["shaders"]));
            assert_eq!(shown["figures"]["frames"], 3750);
        }
    }

    #[test]
    fn a_lap_with_debug_mode_or_a_trace_is_marked_and_decides_nothing() {
        for (name, from, to) in [
            ("debug", "Series X, ", "Series X, DEBUG MODE (slower), "),
            ("stacks", "release=", "JAXE_STACKS=<redacted>\r\nrelease="),
            ("off", "release=", "JAXE_GPU_TIMING=0\r\nrelease="),
        ] {
            let test = testing::ctx(&format!("bench-report-{name}"));
            let dir = lap(&test, "7", "0");
            let logs = test.ctx.install.logs();
            let path = logs.join("settings-20261224-115900.txt");
            let notes = fs::read_to_string(&path).unwrap();
            fs::write(&path, notes.replacen(from, to, 1)).unwrap();
            let (lines, shown) = finish(&test, &dir, End::Done);
            // The same line as for a clean lap.
            assert!(
                lines[1].starts_with("avg 50.0 fps | 1% low 50.0 |"),
                "{lines:?}"
            );
            let said = "Debug Mode, Crash data or a switch that measures or traces was on, so this lap does not decide about CPU balancing. Turn it off and run the benchmark again.";
            assert!(lines.contains(&said.to_owned()), "{lines:?}");
            assert!(!logs.join("cpu-balance.json").exists());
            assert_eq!(shown["state"], "rejected");
            assert_eq!(shown["reasons"], json!(["diagnostics"]));
            assert_eq!(shown["figures"]["frames"], 3750);
        }
    }

    #[test]
    fn a_benchmark_that_still_runs_is_not_listed_as_never_scored() {
        let test = testing::ctx("bench-history-running");
        let dir = test.ctx.install.logs().join("bench-20261224-130000");
        fs::create_dir_all(&dir).unwrap();
        let history = || action(&test.ctx, "history", json!({})).unwrap();
        let running = Running::new(&dir);
        assert_eq!(history()["total"], 0);
        // It was given up.
        drop(running);
        assert_eq!(history()["runs"][0]["reasons"], json!(["unscored"]));
    }

    #[test]
    fn the_text_to_copy_has_the_folders_name_cleaned_and_the_window_the_real_one() {
        let test = testing::ctx("bench-report-copy");
        test.ctx.change(&[("TesterName", "Fernglas")]).unwrap();
        let id = "bench-fernglas-1";
        fs::create_dir_all(test.ctx.install.logs().join(id)).unwrap();
        let shown = action(&test.ctx, "report", json!({ "id": id })).unwrap();
        assert_eq!(shown["id"], id);
        let text = shown["text"].as_str().unwrap();
        assert!(text.contains("run: bench-<redacted>-1"), "{text}");
    }

    #[test]
    fn a_crashed_run_keeps_what_was_measured_and_says_so() {
        let test = testing::ctx("bench-report-crash");
        let dir = lap(&test, "7", "0");
        // The game went at second 1050: no end of the lap, and no row after it.
        let log = fs::read_to_string(dir.join("tp-log.txt")).unwrap();
        fs::write(
            dir.join("tp-log.txt"),
            log.replace("fly: finished", "fly: "),
        )
        .unwrap();
        fs::remove_file(dir.join("done.txt")).unwrap();
        let csv = test.ctx.install.logs().join("perf-20261224-120000.csv");
        let rows = fs::read_to_string(&csv).unwrap();
        let kept: Vec<_> = rows
            .lines()
            .take_while(|row| !row.starts_with("1051000,"))
            .collect();
        fs::write(&csv, kept.join("\n")).unwrap();
        let (lines, shown) = finish(&test, &dir, End::Gone(Some(-1_073_741_819)));
        // Its view was never confirmed, so `result.txt` has no frame rate, as before.
        assert_eq!(lines[2], "Discard this lap and check tp-log.txt.");
        assert!(!test.ctx.install.logs().join("cpu-balance.json").exists());
        assert_eq!(shown["state"], "rejected");
        assert_eq!(shown["reasons"], json!(["crashed", "view", "short"]));
        assert_eq!(shown["exit"], "0xC0000005");
        assert_eq!(shown["figures"]["frames"], 45 * 50);
    }

    #[test]
    fn a_run_without_a_performance_log_has_a_report_without_figures() {
        let test = testing::ctx("bench-report-no-log");
        let dir = lap(&test, "7", "0");
        fs::remove_file(test.ctx.install.logs().join("perf-20261224-120000.csv")).unwrap();
        let (lines, shown) = finish(&test, &dir, End::Done);
        assert!(lines[1].starts_with("No perf log"), "{lines:?}");
        assert_eq!(shown["reasons"], json!(["noLog"]));
        assert_eq!(
            (&shown["figures"], &shown["hasFrames"]),
            (&json!(null), &json!(false))
        );
    }

    #[test]
    fn the_window_gets_only_reports_of_this_installs_benchmarks() {
        let test = testing::ctx("bench-report-ids");
        let dir = lap(&test, "7", "0");
        finish(&test, &dir, End::Done);
        let ask = |id: &str| action(&test.ctx, "report", json!({ "id": id }));
        assert!(ask("bench-20261224-120000").is_ok());
        for id in [
            "",
            "bench-",
            "bench-20261224-120001",
            "..",
            "bench-..",
            r"bench-1\..\bench-20261224-120000",
            "bench-20261224-120000/",
            "launcher",
        ] {
            assert_eq!(ask(id), Err(Refusal::Unknown), "{id}");
        }
        assert_eq!(
            action(&test.ctx, "report", json!({})),
            Err(Refusal::Unknown)
        );
        let odd = json!({ "id": ".." });
        assert_eq!(
            action(&test.ctx, "frames", odd.clone()),
            Err(Refusal::Unknown)
        );
        assert_eq!(action(&test.ctx, "history", odd), Err(Refusal::Unknown));
        assert_eq!(
            action(&test.ctx, "else", json!(null)),
            Err(Refusal::Unknown)
        );
    }
}
