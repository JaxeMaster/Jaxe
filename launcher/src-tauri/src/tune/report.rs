//! A benchmark's report: `report.json` for programs and `report.txt` for people, beside `result.txt`. Both can be
//! passed on, so they have no folder and no name of this PC or its player.
//!
//! The figures come from the time of every frame and mean what `.agents/skills/jaxe-performance/references/protocol.md`
//! and its `scripts/compare.py` say. `result.txt` has averages of whole seconds, which hide a single slow frame.
//!
//! Which figures a report has, and how a run that cannot be compared says why, come from the launcher of vicity
//! (GPL-3.0-or-later), `launcher/src-tauri/src/bench.rs`. Its "limiting component" is not here: jaxe's log lacks the
//! column for it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::frames;
use super::score::Scored;
use crate::files;
use crate::reports::Shield;

/// The first word of `report.json`. A reader that does not know it leaves the file alone.
pub const FORMAT: &str = "jaxe-benchmark-report/1";
pub const JSON: &str = "report.json";
pub const TEXT: &str = "report.txt";

/// What the tails of a lap need to mean something: the protocol's 60 seconds and 1000 frames.
const SHORTEST_SECONDS: f64 = 60.0;
const FEWEST_FRAMES: usize = 1000;
/// How much of the lap the frames may miss, as in `compare.py`.
const MOST_MISSING_SECONDS: f64 = 2.5;
/// Microseconds: a hitch, a longer one, a freeze.
const SLOW: [u32; 3] = [50_000, 100_000, 500_000];
/// How much of a text stays.
const LONGEST: usize = 400;
/// A report with an hour of frames is far under this.
const LARGEST: u64 = 16 * 1024 * 1024;

/// Switches that measure or trace, as `compare.py` has them. It refuses a run that has one, whatever its value: also
/// one that means off can change what the engine does.
const DIAGNOSTIC: [&str; 8] = [
    "JAXE_GPU_TIMING",
    "JAXE_CARD_TIMES",
    "JAXE_STACKS",
    "JAXE_CULL_TRACE",
    "JAXE_UPLOAD_JOURNAL",
    "JAXE_VRAM_TRACE",
    "JAXE_EMIT_DUMP",
    "JAXE_DRIVE_STEP",
];
/// Stands for a switch whose name is not for a report either.
const UNNAMED: &str = "<redacted>";

/// How the game ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The drive wrote that it is done, and the launcher closed the game.
    Done,
    /// The game was gone before that, with this exit code if Windows told it.
    Gone(Option<i32>),
    /// Neither happened in time.
    Late,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// A clean lap, measured whole: it can stand beside another one of the same route.
    Comparable,
    /// Its figures are there to look at, not to compare. `reasons` says why.
    #[default]
    Rejected,
    /// An older folder, with `result.txt` alone.
    Summary,
}

/// The lap's figures. Frame rates in frames a second, times in milliseconds, memory in MiB.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Figures {
    pub frames: usize,
    pub seconds: f64,
    /// Frames by their time taken together.
    pub fps_average: f64,
    /// Of the frame time in the middle.
    pub fps_median: f64,
    /// Of the frame time that 99% of the frames, and 99.9%, stay under or at.
    pub low1: f64,
    pub low01: f64,
    pub ms_p50: f64,
    pub ms_p95: f64,
    pub ms_p99: f64,
    pub ms_p999: f64,
    pub ms_longest: f64,
    /// Frames of 50, 100 and 500 ms or longer. Each count has the ones after it.
    pub over50: usize,
    pub over100: usize,
    pub over500: usize,
    /// The thread that was the busiest one in most seconds, and its share of one core in the middle one of them.
    pub thread: Option<String>,
    pub thread_pct: Option<f64>,
    /// The most memory of its own that the game had, and of the card's.
    pub ram_peak: Option<f64>,
    pub vram_peak: Option<f64>,
    /// The least that was left of what Windows let the game have of the card's memory.
    pub vram_left: Option<f64>,
}

/// About a second of the lap: when it began and ended, in milliseconds since the measurement began, and the times
/// between its presents in microseconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Second {
    pub from: i64,
    pub to: i64,
    pub us: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Report {
    pub format: String,
    /// The folder's name, `bench-yyyyMMdd-HHmmss` on this PC's clock.
    pub id: String,
    /// When it was scored, in UTC.
    pub made: String,
    pub state: State,
    /// Why it cannot be compared, by code: `crashed`, `deviceLost`, `late`, `view`, `deaths`, `unfinished`, `noLog`,
    /// `noFrames`, `partial`, `short`, `shaders`, `diagnostics`, `noRoute`.
    pub reasons: Vec<String>,
    /// What the game ended with when it ended by itself, `0xC0000005`.
    pub exit: Option<String>,
    pub route: Option<String>,
    pub course: Option<String>,
    pub view: Option<String>,
    pub deaths: usize,
    /// The frame rate the run was capped at. Its figures cannot be above it.
    pub cap: Option<u32>,
    pub release: Option<String>,
    /// The engine's SHA-256.
    pub engine: Option<String>,
    pub pc: Option<String>,
    pub driver: Option<String>,
    /// The launcher's settings of the run, and the engine's switches with a plain value.
    pub settings: BTreeMap<String, String>,
    pub switches: BTreeMap<String, String>,
    /// The names of the switches whose value is not for a report, such as a folder or a list. `None` when the switches
    /// are not known.
    pub withheld: Option<BTreeSet<String>>,
    /// Shaders that were not in the cache and the most pipelines in the making at once, while the lap was measured.
    pub shader_misses: Option<u64>,
    pub pipelines: Option<u64>,
    /// `result.txt` without its folders.
    pub summary: Vec<String>,
    pub figures: Option<Figures>,
    pub frames: Vec<Second>,
    /// For the window, which gets a run without its frames: whether it has some. Not in the file.
    #[serde(skip_deserializing)]
    pub has_frames: bool,
}

/// What is known about a run besides its lap.
pub struct Run<'a> {
    pub id: &'a str,
    pub made: String,
    pub end: End,
    /// The end of the game's log.
    pub log: &'a str,
    /// `settings-<stamp>.txt` of the start.
    pub notes: &'a str,
    /// The launcher's settings of the run that a report may name.
    pub settings: Vec<(String, String)>,
    pub driver: &'a str,
}

/// The value at this part of the sorted values, by nearest rank: index `ceil(part * count) - 1`.
fn rank<T: Copy>(sorted: &[T], permille: usize) -> Option<T> {
    let at = (permille * sorted.len()).checked_sub(1)? / 1000;
    sorted.get(at).copied()
}

fn round(value: f64, places: i32) -> f64 {
    let by = 10f64.powi(places);
    (value * by).round() / by
}

/// `None` when no frame was measured.
pub fn figures(lap: &frames::Lap) -> Option<Figures> {
    let mut us: Vec<u32> = lap
        .rows
        .iter()
        .flat_map(|row| row.us.iter().copied())
        .collect();
    us.sort_unstable();
    let longest = *us.last()?;
    let seconds = us.iter().map(|us| f64::from(*us)).sum::<f64>() / 1e6;
    let ms = |permille| f64::from(rank(&us, permille).unwrap_or(longest)) / 1000.0;
    let fps = |ms: f64| round(1000.0 / ms, 2);
    let over = |limit: u32| us.len() - us.partition_point(|us| *us < limit);

    let mut busiest: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for (name, share) in lap.rows.iter().filter_map(|row| row.thread.as_ref()) {
        busiest.entry(name).or_default().push(*share);
    }
    // The first of two that were it as often, by name, so that the same log gives the same answer.
    let thread = busiest
        .into_iter()
        .rev()
        .max_by_key(|(_, shares)| shares.len());
    let thread = thread.map(|(name, mut shares)| {
        shares.sort_by(f64::total_cmp);
        (name.to_owned(), rank(&shares, 500).unwrap_or_default())
    });
    let most =
        |value: fn(&frames::Row) -> Option<f64>| lap.rows.iter().filter_map(value).reduce(f64::max);
    let left = lap
        .rows
        .iter()
        .filter_map(|row| Some(row.vram_budget? - row.vram?));
    Some(Figures {
        frames: us.len(),
        seconds: round(seconds, 3),
        fps_average: round(us.len() as f64 / seconds, 2),
        fps_median: fps(ms(500)),
        low1: fps(ms(990)),
        low01: fps(ms(999)),
        ms_p50: ms(500),
        ms_p95: ms(950),
        ms_p99: ms(990),
        ms_p999: ms(999),
        ms_longest: f64::from(longest) / 1000.0,
        over50: over(SLOW[0]),
        over100: over(SLOW[1]),
        over500: over(SLOW[2]),
        thread_pct: thread.as_ref().map(|(_, share)| *share),
        thread: thread.map(|(name, _)| name),
        ram_peak: most(|row| row.ram),
        vram_peak: most(|row| row.vram),
        vram_left: left.reduce(f64::min),
    })
}

/// Whether the end of the game's log says that the card was lost, and whether it says that the game crashed. The
/// signs are those of `reports/look.rs`.
fn signs(log: &str) -> (bool, bool) {
    static LOST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?im)host GPU device removed (?:after|while)\b|^jaxe: host GPU failure:[^\r\n]*device removed")
            .expect("a valid pattern")
    });
    static FATAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?im)^(?:jaxe: (?:host GPU failure:|unhandled exception\b|panic on thread\b)",
            r"|host abort \(the process exits with code 3\)|thread .+ panicked at )",
            r"|title: (?:aborts|calls terminate|passed an invalid parameter)\b",
        ))
        .expect("a valid pattern")
    });
    (LOST.is_match(log), FATAL.is_match(log))
}

/// A text that a report may have: without secrets, names, addresses and folders, on one line and not too long.
pub fn clean(shield: &Shield, text: &str) -> String {
    // A drive or a share with what follows it, and a person's folder on other systems. A folder's name can have
    // spaces, so it goes up to a quote, a bar or the end of the line: rather too much is left out than a name stays.
    static DRIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(?:\b[a-z]:[\\/]|\\\\[^\s\\"']+\\)[^"'|<>]*"#).expect("a valid pattern")
    });
    static HOME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(^|[\s="'(])(?:/home/|/Users/|~/)[^"'|<>]*"#).expect("a valid pattern")
    });
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = DRIVE.replace_all(line.trim(), "<folder>");
    let line = HOME.replace_all(&line, "$1<folder>");
    shield.text(&line).chars().take(LONGEST).collect()
}

/// What `settings-<stamp>.txt` says about the start: the PC, the release, the engine and its switches.
struct Notes {
    pc: Option<String>,
    release: Option<String>,
    engine: Option<String>,
    /// With a plain value, and the names of the others. `None` without the file.
    switches: BTreeMap<String, String>,
    withheld: Option<BTreeSet<String>>,
    /// Whether Debug Mode or one of `DIAGNOSTIC` was on.
    diagnostics: bool,
}

/// Whether these notes are of a run that `compare.py` refuses for what it measured or traced meanwhile.
pub fn has_diagnostics(notes: &str) -> bool {
    Notes::read(notes).diagnostics
}

impl Notes {
    fn read(text: &str) -> Self {
        static ENGINE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^engine=.* sha256=([0-9a-fA-F]{64})\b").expect("a valid pattern")
        });
        static RELEASE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^release=([0-9]{4}\.[0-9]{2}\.[0-9]{2}\.[0-9]{1,6}) ")
                .expect("a valid pattern")
        });
        // The names that `launch/plan.rs` takes. Windows knows them in any case.
        static SWITCH: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^(JAXE_\w+|APU_WORKERS|DSP_THREAD)=(.*)$").expect("a valid pattern")
        });
        static NAME: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[A-Z0-9_]{1,65}$").expect("a valid pattern"));
        // Numbers and the words of a choice, as `reports/private.rs` lets them through. A folder, a name or a list is
        // not for a report.
        static PLAIN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"^(?i:[-+]?[0-9]{1,10}(?:\.[0-9]{1,8})?|on|off|auto|true|false|yes|no|default",
                r"|exact|native|low|medium|high|ultra|fsr|xess|dlss)$",
            ))
            .expect("a valid pattern")
        });
        /// Of this run alone, or of this PC's folders.
        const OWN: [&str; 4] = [
            "JAXE_DRIVE_",
            "JAXE_DATA_",
            "JAXE_HISTORY_",
            "JAXE_LAUNCHER_",
        ];
        let mut lines = text.trim_start_matches('\u{feff}').lines();
        let pc = lines.next().filter(|line| line.contains(" | "));
        let mut notes = Self {
            pc: pc.map(str::to_owned),
            release: None,
            engine: None,
            switches: BTreeMap::new(),
            withheld: (!text.is_empty()).then(BTreeSet::new),
            diagnostics: false,
        };
        for (at, line) in lines.enumerate() {
            // The second line sums up the preset (`launch/summary.rs`).
            notes.diagnostics |= at == 0 && line.contains("DEBUG MODE");
            if let Some(found) = ENGINE.captures(line) {
                notes.engine = Some(found[1].to_ascii_lowercase());
            } else if let Some(found) = RELEASE.captures(line) {
                notes.release = Some(found[1].to_owned());
            } else if let Some(found) = SWITCH.captures(line) {
                let (name, value) = (found[1].to_uppercase(), &found[2]);
                let diagnostic = DIAGNOSTIC.contains(&name.as_str());
                notes.diagnostics |= diagnostic;
                if !diagnostic && OWN.iter().any(|own| name.starts_with(own)) {
                    continue;
                }
                if NAME.is_match(&name) && PLAIN.is_match(value) {
                    notes.switches.insert(name, value.to_owned());
                } else if let Some(withheld) = &mut notes.withheld {
                    let known = NAME.is_match(&name);
                    withheld.insert(if known { name } else { UNNAMED.to_owned() });
                }
            }
        }
        notes
    }
}

static VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]{1,5}(?:\.[0-9]{1,5}){1,4}$").expect("a valid pattern"));

/// The report of a lap that was scored.
pub fn build(scored: &Scored, run: &Run, shield: &Shield) -> Report {
    let clean = |text: &str| clean(shield, text);
    let lap = scored.frames.as_ref();
    let notes = Notes::read(run.notes);
    let figures = lap.and_then(figures).map(|figures| Figures {
        thread: figures.thread.as_deref().map(clean),
        ..figures
    });
    let (lost, fatal) = signs(run.log);
    let code = match run.end {
        End::Gone(code) => code,
        _ => None,
    };
    // The codes of a lost card, `DXGI_ERROR_DEVICE_HUNG` to `DXGI_ERROR_DEVICE_RESET`.
    let lost =
        lost || code.is_some_and(|code| (0x887A_0005..=0x887A_0007).contains(&(code as u32)));
    let gone = matches!(run.end, End::Gone(_));

    let mut reasons = vec![];
    let mut add = |code: &str, applies: bool| {
        if applies {
            reasons.push(code.to_owned());
        }
    };
    add("deviceLost", lost);
    add("crashed", !lost && (gone || fatal));
    add("late", run.end == End::Late);
    add("view", !scored.valid);
    add("deaths", scored.deaths > 0);
    add(
        "unfinished",
        run.end == End::Done && !(scored.started && scored.finished),
    );
    add("noLog", scored.log.is_none());
    add("noFrames", scored.log.is_some() && figures.is_none());
    let short = |f: &Figures| f.seconds < SHORTEST_SECONDS || f.frames < FEWEST_FRAMES;
    add("short", figures.as_ref().is_some_and(short));
    // As `compare.py` asks: the frames cover the lap, and no row of it is damaged.
    let whole = |f: &Figures| {
        let span = lap.and_then(|lap| lap.span);
        span.is_none_or(|ms| (f.seconds - ms as f64 / 1000.0).abs() <= MOST_MISSING_SECONDS)
    };
    let partial = lap.is_some_and(|lap| lap.damaged) || !figures.as_ref().is_none_or(whole);
    add("partial", partial);
    add("shaders", lap.and_then(frames::Lap::compiled) == Some(true));
    add("diagnostics", notes.diagnostics);
    add("noRoute", scored.route.is_none());

    // Not one under a name that sounds like a secret, whatever its value: the shield judges it by its name.
    let shown = |key: &str, value: &str| {
        let whole = format!("{key}={value}");
        clean(&whole) == whole
    };
    let (switches, secret): (BTreeMap<_, _>, BTreeMap<_, _>) = notes
        .switches
        .into_iter()
        .partition(|(key, value)| shown(key, value));
    let withheld = notes.withheld.map(|names| {
        let names = names.into_iter().chain(secret.into_keys());
        names
            .map(|name| match shown(&name, "1") {
                true => name,
                false => UNNAMED.to_owned(),
            })
            .collect()
    });
    let summary = scored.lines.iter().map(|line| match line.key.as_str() {
        // These two name a file with its folder.
        "tune.bench.log" => format!("perf log: {}", scored.log.as_deref().unwrap_or_default()),
        "tune.bench.notStarted" => crate::text!("tune.bench.notStarted", "tp-log.txt").english(),
        _ => line.english(),
    });
    let cap = run.settings.iter().find(|(key, _)| key == "FrameRate");
    Report {
        format: FORMAT.to_owned(),
        id: clean(run.id),
        made: run.made.clone(),
        state: match reasons.is_empty() {
            true => State::Comparable,
            false => State::Rejected,
        },
        reasons,
        exit: code.map(|code| format!("0x{:08X}", code as u32)),
        // A hash of the way, which has nobody's name however it reads.
        route: scored.route.clone(),
        course: scored.course.as_deref().map(clean),
        view: scored.view.as_deref().map(clean),
        deaths: scored.deaths,
        cap: cap
            .and_then(|(_, rate)| rate.trim().parse().ok())
            .filter(|cap| *cap > 0),
        release: notes.release,
        engine: notes.engine,
        pc: notes.pc.as_deref().map(clean),
        // A version of four numbers is no address.
        driver: Some(match VERSION.is_match(run.driver.trim()) {
            true => run.driver.trim().to_owned(),
            false => clean(run.driver),
        })
        .filter(|driver| !driver.is_empty()),
        // The names are the launcher's own.
        settings: run
            .settings
            .iter()
            .map(|(key, value)| (key.clone(), clean(value)))
            .collect(),
        switches,
        withheld,
        shader_misses: lap.and_then(|lap| lap.shader_misses),
        pipelines: lap.and_then(|lap| lap.pipelines),
        summary: summary.map(|line| clean(&line)).collect(),
        figures,
        frames: lap.map_or(vec![], |lap| {
            let second = |row: &frames::Row| Second {
                from: row.from,
                to: row.to,
                us: row.us.clone(),
            };
            lap.rows.iter().map(second).collect()
        }),
        has_frames: false,
    }
}

/// A reason in the English of `report.txt`.
fn reason(code: &str) -> &str {
    match code {
        "deviceLost" => "the graphics card was lost (device removed)",
        "crashed" => "the game crashed or ended by itself",
        "late" => "the drive did not end in time",
        "view" => "the camera check failed or is missing",
        "deaths" => "the player died or respawned during the lap",
        "unfinished" => "the lap did not start or did not finish",
        "partial" => "the performance log does not cover the whole lap, or a row of it is damaged",
        "noLog" => "there is no performance log (an engine without the bench feature)",
        "noFrames" => "the performance log has no frame of the lap",
        "short" => "under 60 seconds or 1000 frames were measured",
        "shaders" => "shaders were still compiled during the lap",
        "diagnostics" => "Debug Mode, Crash data or a switch that measures or traces was on",
        "noRoute" => "the route is not known",
        "unscored" => "the run was never scored (it was stopped, or its files are gone)",
        other => other,
    }
}

/// With the thousands apart.
fn count(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `report.txt`, in English: it is read by people who help.
pub fn text(report: &Report) -> String {
    let mut lines = vec!["jaxe benchmark report".to_owned()];
    let mut add = |line: String| lines.push(line);
    // An older folder does not say when it was scored.
    let made = Some(&report.made).filter(|made| !made.is_empty());
    let made = made.map_or(String::new(), |made| format!(" (scored {made})"));
    add(format!("run: {}{made}", report.id));
    add(match report.state {
        State::Comparable => "result: comparable (a clean lap, measured whole)".to_owned(),
        State::Summary => "result: summary only (an older run without a report)".to_owned(),
        State::Rejected => {
            let reasons: Vec<_> = report.reasons.iter().map(|code| reason(code)).collect();
            format!("result: NOT comparable: {}", reasons.join("; "))
        }
    });
    if let Some(exit) = &report.exit {
        add(format!("exit code: {exit}"));
    }
    let known = |value: &Option<String>| value.clone().unwrap_or_else(|| "unknown".to_owned());
    let engine = report
        .engine
        .as_deref()
        .map(|hash| hash.chars().take(12).collect());
    add(format!(
        "build: release {}, engine {}",
        known(&report.release),
        known(&engine)
    ));
    add(format!("pc: {}", known(&report.pc)));
    add(format!("driver: {}", known(&report.driver)));
    add(format!("route: {}", known(&report.route)));
    if let Some(course) = &report.course {
        add(course.clone());
    }
    if let Some(view) = &report.view {
        add(view.clone());
    }
    if let Some(cap) = report.cap {
        add(format!(
            "limit: the run was capped at {cap} fps, so no frame rate here can be above it; it shows drops below the cap, not what the PC could reach"
        ));
    }
    add(String::new());
    match &report.figures {
        None => add("no frame was measured".to_owned()),
        Some(f) => {
            add(format!(
                "frame rate fps: average {:.1} | median {:.1} | 1% low {:.1} | 0.1% low {:.1}",
                f.fps_average, f.fps_median, f.low1, f.low01
            ));
            add(
                "(1% low: what 99% of the frames reach, from the time of every frame; result.txt has it from averages of whole seconds)"
                    .to_owned(),
            );
            add(format!(
                "frame time ms: P50 {:.2} | P95 {:.2} | P99 {:.2} | P99.9 {:.2} | longest {:.2}",
                f.ms_p50, f.ms_p95, f.ms_p99, f.ms_p999, f.ms_longest
            ));
            add(format!(
                "frames: {} in {:.1} s | 50 ms or longer {} | 100 ms or longer {} | 500 ms or longer {}",
                count(f.frames),
                f.seconds,
                f.over50,
                f.over100,
                f.over500
            ));
            if let (Some(thread), Some(share)) = (&f.thread, f.thread_pct) {
                add(format!("busiest thread: {thread}, {share:.0}% of one core"));
            }
            let mib = |value: Option<f64>| {
                value.map(|mib| format!("{} MiB", count(mib.round() as usize)))
            };
            let memory = [
                mib(f.ram_peak).map(|ram| format!("game {ram} at most")),
                mib(f.vram_peak).map(|vram| format!("card {vram} at most")),
                mib(f.vram_left.map(|left| left.max(0.0)))
                    .map(|left| format!("{left} of the card's budget left at least")),
            ];
            let memory: Vec<_> = memory.into_iter().flatten().collect();
            if !memory.is_empty() {
                add(format!("memory: {}", memory.join(" | ")));
            }
        }
    }
    match (report.shader_misses, report.pipelines) {
        (None, None) => {}
        (misses, pipelines) => add(format!(
            "shaders during the lap: {} compiled, up to {} pipelines in the making at once",
            misses.unwrap_or(0),
            pipelines.unwrap_or(0)
        )),
    }
    if !report.summary.is_empty() {
        add(String::new());
        add("result.txt (averages of whole seconds):".to_owned());
        lines.extend(report.summary.iter().map(|line| format!("  {line}")));
    }
    let pairs = |pairs: &BTreeMap<String, String>| {
        let pairs: Vec<_> = pairs
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        pairs.join("; ")
    };
    for (name, values) in [
        ("settings", &report.settings),
        ("switches", &report.switches),
    ] {
        if !values.is_empty() {
            lines.push(String::new());
            lines.push(format!("{name}: {}", pairs(values)));
        }
    }
    if let Some(names) = report.withheld.as_ref().filter(|names| !names.is_empty()) {
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        lines.push(String::new());
        lines.push(format!(
            "switches whose value is not told here: {}",
            names.join("; ")
        ));
    }
    lines.iter().map(|line| format!("{line}\r\n")).collect()
}

/// The report in this folder. `None` without one that this launcher can read.
pub fn load(dir: &Path) -> Option<Report> {
    let path = dir.join(JSON);
    let size = std::fs::metadata(&path).ok()?.len();
    if files::is_link(&path) || size > LARGEST {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let report: Report = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    if report.format != FORMAT {
        return None;
    }
    // Nothing stands beside a run without figures, whatever a damaged file says.
    Some(match (report.state, &report.figures) {
        (State::Comparable, None) => Report {
            state: State::Rejected,
            reasons: vec!["noFrames".to_owned()],
            ..report
        },
        _ => report,
    })
}

/// Writes both files into the benchmark's folder.
pub fn write(dir: &Path, report: &Report) -> std::io::Result<()> {
    let mut json = serde_json::to_value(report).expect("a report is plain data");
    if let Some(fields) = json.as_object_mut() {
        fields.remove("hasFrames");
    }
    let json = json.to_string();
    files::write_whole(&dir.join(JSON), json.as_bytes())?;
    // With the mark, as `result.txt` beside it.
    let text = format!("\u{feff}{}", text(report));
    files::write_whole(&dir.join(TEXT), text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reports::Names;
    use crate::text;

    fn shield() -> Shield {
        Shield::new(&Names {
            user: "Mara".to_owned(),
            pc: "TOWER-7".to_owned(),
            folder: "mara.k".to_owned(),
            domain: "OFFICE".to_owned(),
        })
    }

    fn lap(us: Vec<u32>) -> frames::Lap {
        let row = frames::Row {
            from: 0,
            to: 1000,
            us,
            ..frames::Row::default()
        };
        frames::Lap {
            rows: vec![row],
            shader_misses: Some(0),
            pipelines: Some(0),
            ..frames::Lap::default()
        }
    }

    /// 3000 frames in 61.3 s: 2940 of 20 ms, 40 of 25 ms, 18 of 40 ms, one of 120 ms and one of 660 ms.
    fn known() -> Vec<u32> {
        let mut us = vec![20_000; 2940];
        us.extend([25_000; 40]);
        us.extend([40_000; 18]);
        us.extend([120_000, 660_000]);
        // The order they came in does not matter.
        us.reverse();
        us
    }

    #[test]
    fn the_figures_of_known_frames_are_the_ones_worked_out_by_hand() {
        let f = figures(&lap(known())).unwrap();
        assert_eq!(f.frames, 3000);
        // 2940 * 20 + 40 * 25 + 18 * 40 + 120 + 660 ms.
        assert_eq!(f.seconds, 61.3);
        // 3000 / 61.3 = 48.939...
        assert_eq!(f.fps_average, 48.94);
        // The 1500th of 3000 in order of size is 20 ms, the 2850th too, the 2970th is 25 ms and the 2997th is 40 ms.
        assert_eq!(
            (f.ms_p50, f.ms_p95, f.ms_p99, f.ms_p999),
            (20.0, 20.0, 25.0, 40.0)
        );
        assert_eq!((f.fps_median, f.low1, f.low01), (50.0, 40.0, 25.0));
        assert_eq!(f.ms_longest, 660.0);
        assert_eq!((f.over50, f.over100, f.over500), (2, 2, 1));
        assert_eq!((f.thread, f.ram_peak, f.vram_left), (None, None, None));
    }

    #[test]
    fn a_rank_is_the_nearest_one_and_a_limit_counts_the_frame_that_is_on_it() {
        assert_eq!(rank(&[1, 2, 3, 4], 500), Some(2));
        assert_eq!(rank(&[1, 2, 3, 4], 510), Some(3));
        assert_eq!(rank(&[1, 2, 3], 999), Some(3));
        assert_eq!(rank(&[7], 1), Some(7));
        assert_eq!(rank::<u32>(&[], 500), None);
        let f = figures(&lap(vec![
            49_999, 50_000, 99_999, 100_000, 499_999, 500_000,
        ]))
        .unwrap();
        assert_eq!((f.over50, f.over100, f.over500), (5, 3, 1));
        assert_eq!(figures(&lap(vec![])), None);
    }

    #[test]
    fn the_busiest_thread_and_the_memory_come_from_the_measured_rows() {
        let row = |thread: &str, share: f64, ram: f64, vram: f64, budget: f64| frames::Row {
            us: vec![10_000],
            thread: Some((thread.to_owned(), share)),
            ram: Some(ram),
            vram: Some(vram),
            vram_budget: Some(budget),
            ..frames::Row::default()
        };
        let lap = frames::Lap {
            rows: vec![
                row("main", 90.0, 4000.0, 6000.0, 8000.0),
                row("draw", 99.0, 4200.0, 7100.0, 7600.0),
                row("main", 70.0, 4100.0, 6500.0, 8000.0),
                row("main", 80.0, 4050.0, 6400.0, 8000.0),
                frames::Row {
                    us: vec![10_000],
                    ..frames::Row::default()
                },
            ],
            ..frames::Lap::default()
        };
        let f = figures(&lap).unwrap();
        // The middle one of 70, 80 and 90.
        assert_eq!(
            (f.thread.as_deref(), f.thread_pct),
            (Some("main"), Some(80.0))
        );
        assert_eq!(
            (f.ram_peak, f.vram_peak, f.vram_left),
            (Some(4200.0), Some(7100.0), Some(500.0))
        );
    }

    fn scored(us: Vec<u32>) -> Scored {
        Scored {
            lines: vec![
                text!("tune.line", "viewport check pass tracked=195 samples=195"),
                text!(
                    "tune.bench.fps",
                    "48.4",
                    "40.0",
                    "44.0",
                    "12",
                    "24.5",
                    "61",
                    "0"
                ),
                text!(
                    "tune.bench.log",
                    r"C:\Users\Mara\Games\jaxe\logs\perf-20261224-120000.csv"
                ),
            ],
            valid: true,
            deaths: 0,
            started: true,
            finished: true,
            route: Some("ab".repeat(32)),
            course: Some("route: 12 points, 1234.5 m a lap, 1 laps, speed=20, up 30 m".to_owned()),
            view: Some("viewport check pass tracked=195 samples=195".to_owned()),
            log: Some("perf-20261224-120000.csv".to_owned()),
            frames: Some(lap(us)),
        }
    }

    const NOTES: &str = concat!(
        "Ryzen 7 7800X3D | 16 threads | 32 GB RAM | Radeon RX 9070 XT RDNA4 16 GB\r\n",
        "Series X, 1080p, BENCHMARK RUN\r\n",
        "cpuPolicy=balanced vendor=AMD cores=8 fastest=8 fastThreads=16 classes=1\r\n",
        "engine=C:\\Users\\Mara\\Games\\jaxe\\bin\\jaxe.exe sha256=0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef rxStamp= flareControl=True\r\n",
        "release=2026.12.20.3 mode=benchmark startedUtc=2026-12-24T11:00:00Z\r\n",
        "shaderDirectory=C:\\Users\\Mara\\AppData\\Local\\jaxe\\shaders\r\n",
        "command: C:\\Users\\Mara\\Games\\jaxe\\bin\\jaxe.exe run D:\\Spiele\\game\r\n",
        "game: fov = 60\r\n",
        "JAXE_CPU_BALANCED=1\r\n",
        "JAXE_DATA_DIR=C:\\Users\\Mara\\Games\\jaxe\\bench-data\\0f\r\n",
        "JAXE_DRIVE_BENCH=1\r\n",
        "JAXE_DRIVE_DIR=C:\\Users\\Mara\\Games\\jaxe\\logs\\bench-20261224-120000\r\n",
        "JAXE_HISTORY_DIR=<redacted>\r\n",
        "JAXE_COOP_NAME=Mara\r\n",
        "JAXE_LOG=C:\\Users\\Mara\\x.log\r\n",
        "JAXE_GPU_PROFILE_SHOWN=Series X\r\n",
        "JAXE_SHADER_WORKERS=6\r\n",
        "vise: off\r\n",
    );

    fn run<'a>(end: End, log: &'a str) -> Run<'a> {
        Run {
            id: "bench-20261224-120000",
            made: "2026-12-24T11:04:00Z".to_owned(),
            end,
            log,
            notes: NOTES,
            settings: vec![
                ("FrameRate".to_owned(), "60".to_owned()),
                ("Resolution".to_owned(), "1080p".to_owned()),
            ],
            driver: "32.0.21030.2001",
        }
    }

    #[test]
    fn a_clean_lap_is_comparable_and_says_where_its_figures_end() {
        let report = build(&scored(known()), &run(End::Done, ""), &shield());
        assert_eq!(
            (report.state, &report.reasons),
            (State::Comparable, &vec![])
        );
        assert_eq!(report.format, FORMAT);
        assert_eq!(report.cap, Some(60));
        assert_eq!(report.release.as_deref(), Some("2026.12.20.3"));
        assert_eq!(
            report.engine.as_deref(),
            Some(&*"0123456789abcdef".repeat(4))
        );
        assert_eq!(report.driver.as_deref(), Some("32.0.21030.2001"));
        let switches: Vec<_> = report.switches.iter().collect();
        assert_eq!(switches.len(), 2, "{switches:?}");
        assert_eq!(report.switches["JAXE_CPU_BALANCED"], "1");
        assert_eq!(report.switches["JAXE_SHADER_WORKERS"], "6");
        assert_eq!(report.frames[0].us.len(), 3000);
        let text = text(&report);
        for line in [
            "result: comparable (a clean lap, measured whole)\r\n",
            "build: release 2026.12.20.3, engine 0123456789ab\r\n",
            "limit: the run was capped at 60 fps, so no frame rate here can be above it;",
            "frame rate fps: average 48.9 | median 50.0 | 1% low 40.0 | 0.1% low 25.0\r\n",
            "(1% low: what 99% of the frames reach,",
            "frame time ms: P50 20.00 | P95 20.00 | P99 25.00 | P99.9 40.00 | longest 660.00\r\n",
            "frames: 3,000 in 61.3 s | 50 ms or longer 2 | 100 ms or longer 2 | 500 ms or longer 1\r\n",
            "shaders during the lap: 0 compiled, up to 0 pipelines in the making at once\r\n",
            "  avg 48.4 fps | 1% low 40.0 | 5% low 44.0 | seconds at 58+ fps 12% | worst p99 frame 24.5 ms | 61 s | deaths 0\r\n",
            "  perf log: perf-20261224-120000.csv\r\n",
            "settings: FrameRate=60; Resolution=1080p\r\n",
        ] {
            assert!(text.contains(line), "{line}\n{text}");
        }
    }

    #[test]
    fn a_run_that_measured_or_traced_is_not_compared_whatever_the_switch_says() {
        let reasons = |notes: &str| {
            let run = Run {
                notes,
                ..run(End::Done, "")
            };
            let report = build(&scored(known()), &run, &shield());
            assert!(report.figures.is_some());
            let named = "result: NOT comparable: Debug Mode, Crash data or a switch that measures or traces was on\r\n";
            assert_eq!(text(&report).contains(named), !report.reasons.is_empty());
            report.reasons
        };
        for name in DIAGNOSTIC {
            // `settings-<stamp>.txt` itself has `<redacted>` for all but the plain ones.
            for value in ["1", "0", "off", "120,600,1800", "<redacted>", r"D:\x.bin"] {
                let notes = format!("{NOTES}{name}={value}\r\n");
                assert_eq!(reasons(&notes), ["diagnostics"], "{name}={value}");
            }
        }
        assert_eq!(
            reasons(&format!("{NOTES}jaxe_stacks=60\r\n")),
            ["diagnostics"]
        );
        let debug = NOTES.replace("1080p, ", "1080p, DEBUG MODE (slower), ");
        assert_eq!(reasons(&debug), ["diagnostics"]);
        // A name that only begins like one, and the words anywhere but in the line about the preset.
        let near = format!("{NOTES}JAXE_STACKS_MORE=1\r\nvise: DEBUG MODE\r\n");
        assert_eq!(reasons(&near), [""; 0]);
        assert_eq!(reasons(NOTES), [""; 0]);
    }

    #[test]
    fn a_switch_without_a_plain_value_leaves_its_name_and_never_the_value() {
        let withheld = |notes: &str| {
            let run = Run {
                notes,
                ..run(End::Done, "")
            };
            let report = build(&scored(known()), &run, &shield());
            let all = serde_json::to_string(&report).unwrap() + &text(&report);
            for private in ["x.log", "59b1", "hunter", "Mara", "MARA", "COOP", "PASS"] {
                assert!(!all.contains(private), "{private}: {all}");
            }
            let names = report.withheld.map(|names| Vec::from_iter(names).join(" "));
            (names, report.switches.into_keys().collect::<Vec<_>>())
        };
        let head = "CPU | 8 threads\nSeries X\n";
        let (names, switches) = withheld(&format!(
            "{head}JAXE_FAST=1\nAPU_WORKERS=4\nJAXE_HEAP=default,59b1\njaxe_log=C:\\x.log\nJAXE_DATA_DIR=D:\\x\nJAXE_DRIVE_DONE=<redacted>\n"
        ));
        assert_eq!(names.as_deref(), Some("JAXE_HEAP JAXE_LOG"));
        assert_eq!(switches, ["APU_WORKERS", "JAXE_FAST"]);
        // One under a name that is not for a report counts, without the name.
        let (names, switches) = withheld(&format!(
            "{head}JAXE_COOP_PASS=hunter2\nJAXE_X_TOKEN=12\nJAXE_MARA=a b\n"
        ));
        assert_eq!((names.as_deref(), switches.len()), (Some("<redacted>"), 0));
        // Nothing withheld is another thing than nothing known.
        assert_eq!(
            withheld(&format!("{head}JAXE_FAST=1\n")).0.as_deref(),
            Some("")
        );
        assert_eq!(withheld("").0, None);
    }

    #[test]
    fn the_threads_name_and_the_folders_are_cleaned_as_other_text_is() {
        let mut lap = scored(known());
        lap.frames.as_mut().unwrap().rows[0].thread = Some((r"C:\Users\Mara\x".to_owned(), 71.0));
        let run = Run {
            id: "bench-tower-7",
            ..run(End::Done, "")
        };
        let report = build(&lap, &run, &shield());
        let thread = report.figures.as_ref().unwrap().thread.as_deref();
        assert_eq!(thread, Some("<folder>"));
        assert!(!report.id.contains("tower-7"), "{}", report.id);
        let text = text(&report);
        assert!(
            !text.contains("tower-7") && !text.contains("Mara"),
            "{text}"
        );
    }

    #[test]
    fn a_short_lap_one_that_compiled_and_one_without_frames_are_not_compared() {
        let mut some = scored(vec![20_000; 500]);
        some.frames.as_mut().unwrap().shader_misses = Some(4);
        let report = build(&some, &run(End::Done, ""), &shield());
        assert_eq!(report.state, State::Rejected);
        assert_eq!(report.reasons, ["short", "shaders"]);
        assert!(report.figures.is_some());
        assert!(text(&report).contains("shaders during the lap: 4 compiled"));

        let mut pipelines = scored(known());
        pipelines.frames.as_mut().unwrap().pipelines = Some(2);
        assert_eq!(
            build(&pipelines, &run(End::Done, ""), &shield()).reasons,
            ["shaders"]
        );

        // An older engine's log: whole seconds only.
        let mut old = scored(vec![]);
        *old.frames.as_mut().unwrap() = frames::Lap::default();
        let report = build(&old, &run(End::Done, ""), &shield());
        assert_eq!(report.reasons, ["noFrames"]);
        assert!(text(&report).contains("\r\nno frame was measured\r\n"));

        let none = Scored {
            valid: true,
            ..Scored::default()
        };
        let report = build(&none, &run(End::Done, ""), &shield());
        assert_eq!(report.reasons, ["unfinished", "noLog", "noRoute"]);
        assert_eq!((report.figures, report.frames.len()), (None, 0));
    }

    #[test]
    fn a_game_that_went_by_itself_crashed_and_a_lost_card_is_named() {
        let report = build(
            &scored(known()),
            &run(End::Gone(Some(-1_073_741_819)), ""),
            &shield(),
        );
        assert_eq!(report.reasons, ["crashed"]);
        assert_eq!(report.exit.as_deref(), Some("0xC0000005"));
        let text = text(&report);
        assert!(text.contains("result: NOT comparable: the game crashed or ended by itself\r\nexit code: 0xC0000005\r\n"));

        let log =
            "2026-12-24T11:02:00Z ERROR host GPU device removed after 12 submissions: 0x887a0006\n";
        let report = build(&scored(known()), &run(End::Gone(Some(3)), log), &shield());
        assert_eq!(report.reasons, ["deviceLost"]);
        let by_code = build(
            &scored(known()),
            &run(End::Gone(Some(0x887A_0005_u32 as i32)), ""),
            &shield(),
        );
        assert_eq!(by_code.reasons, ["deviceLost"]);

        // The launcher closed it, but its log has the crash.
        let log = "jaxe: unhandled exception 0xC0000005 at 0x7ff600001234\n";
        assert_eq!(
            build(&scored(known()), &run(End::Done, log), &shield()).reasons,
            ["crashed"]
        );
        assert_eq!(
            build(&scored(known()), &run(End::Late, ""), &shield()).reasons,
            ["late"]
        );
        // A word about the device in a healthy run is no loss.
        let log = "INFO device removed reason: none\nINFO title: suspending (window closed)\n";
        assert_eq!(
            build(&scored(known()), &run(End::Done, log), &shield()).state,
            State::Comparable
        );
    }

    #[test]
    fn no_report_names_a_folder_the_player_or_the_pc() {
        let mut lap = scored(known());
        lap.lines.push(text!(
            "tune.bench.notStarted",
            r"C:\Users\Mara\Games\jaxe\logs\bench-20261224-120000\tp-log.txt"
        ));
        lap.view = Some(
            r"viewport check pass tracked=1 at \\TOWER-7\share\x and D:/Spiele/jaxe/logs"
                .to_owned(),
        );
        lap.course =
            Some("route: 12 points for mara.k on tower-7, key jxt_0123456789abcdefgh".to_owned());
        let mut run = run(End::Done, "");
        run.settings
            .push(("Extra".to_owned(), r"JAXE_X=C:\Users\Mara\x.txt".to_owned()));
        run.settings.push((
            "Console".to_owned(),
            "/home/mara/jaxe and ~/jaxe".to_owned(),
        ));
        // A folder with a space in its name, which has the rest of the player's name.
        lap.lines.push(text!(
            "tune.line",
            r"see D:\My Games\Mara Smith\jaxe\logs\run.log.err and \\NAS\my share\Smith\x"
        ));
        run.notes = "CPU | 8 threads\nJAXE_FAST=1\nJAXE_COOP_PASS=1234\nJAXE_X_TOKEN=987654\nJAXE_COOP_NAME=7\n";
        let report = build(&lap, &run, &shield());
        // A switch under a name that sounds like a secret stays out, whatever its value.
        assert_eq!(report.switches.keys().collect::<Vec<_>>(), ["JAXE_FAST"]);
        assert!(report.summary.contains(&"see <folder>".to_owned()));
        let json = serde_json::to_string(&report).unwrap();
        let text = text(&report);
        for all in [&json, &text] {
            let lower = all.to_lowercase();
            for private in [
                "mara", "tower-7", "office", "c:\\", "users", "d:/", "spiele", "\\\\", "jxt_",
                "appdata", "/home", "smith", "games", "share", "1234", "987654", "coop",
            ] {
                assert!(!lower.contains(private), "{private}: {all}");
            }
        }
        assert!(text.contains("The fly never started (see tp-log.txt and the run log)."));
        assert_eq!(
            report.view.as_deref(),
            Some("viewport check pass tracked=1 at <folder>")
        );
    }

    #[test]
    fn a_name_that_is_part_of_a_setting_a_route_or_a_driver_leaves_them_whole() {
        let shield = Shield::new(&Names {
            user: "Ray".to_owned(),
            pc: "ab".to_owned(),
            folder: "ray".to_owned(),
            domain: String::new(),
        });
        let mut run = run(End::Done, "");
        run.settings = vec![("RayTracing".to_owned(), "On".to_owned())];
        run.driver = "31.0.24.27";
        let report = build(&scored(known()), &run, &shield);
        assert_eq!(report.settings.keys().collect::<Vec<_>>(), ["RayTracing"]);
        assert_eq!(report.route.as_deref(), Some("ab".repeat(32).as_str()));
        assert_eq!(report.driver.as_deref(), Some("31.0.24.27"));
        // Anything else that calls itself a driver is cleaned.
        run.driver = r"31.0 from C:\Users\Ray\x";
        let report = build(&scored(known()), &run, &shield);
        assert_eq!(report.driver.as_deref(), Some("31.0 from <folder>"));
    }

    #[test]
    fn a_lap_that_the_log_does_not_cover_or_with_a_damaged_row_is_not_compared() {
        let reasons = |change: fn(&mut frames::Lap)| {
            // 61.3 s of frames.
            let mut lap = scored(known());
            change(lap.frames.as_mut().unwrap());
            build(&lap, &run(End::Done, ""), &shield()).reasons
        };
        assert_eq!(reasons(|lap| lap.span = Some(63_800)), [""; 0]);
        assert_eq!(reasons(|lap| lap.span = Some(63_900)), ["partial"]);
        assert_eq!(reasons(|lap| lap.span = Some(58_700)), ["partial"]);
        assert_eq!(reasons(|lap| lap.damaged = true), ["partial"]);
        // A lap that never ended has no length to cover.
        assert_eq!(reasons(|lap| lap.span = None), [""; 0]);
        let mut lap = scored(known());
        lap.frames.as_mut().unwrap().damaged = true;
        let report = build(&lap, &run(End::Done, ""), &shield());
        assert!(text(&report).contains("does not cover the whole lap"));
    }

    #[test]
    fn a_report_is_read_back_as_it_was_written_and_another_format_is_left_alone() {
        let dir = crate::files::TempDir::new("report-files").unwrap();
        let report = build(&scored(known()), &run(End::Done, ""), &shield());
        assert_eq!(load(dir.path()), None);
        write(dir.path(), &report).unwrap();
        assert_eq!(load(dir.path()).as_ref(), Some(&report));
        let written = std::fs::read_to_string(dir.path().join(TEXT)).unwrap();
        assert_eq!(written, format!("\u{feff}{}", text(&report)));

        let newer = Report {
            format: "jaxe-benchmark-report/2".to_owned(),
            ..report
        };
        write(dir.path(), &newer).unwrap();
        assert_eq!(load(dir.path()), None);
        std::fs::write(dir.path().join(JSON), "{").unwrap();
        assert_eq!(load(dir.path()), None);

        // A file that calls a run without figures comparable is not believed.
        let bare = Report {
            format: FORMAT.to_owned(),
            state: State::Comparable,
            ..Report::default()
        };
        write(dir.path(), &bare).unwrap();
        let read = load(dir.path()).unwrap();
        assert_eq!(
            (read.state, read.reasons),
            (State::Rejected, vec!["noFrames".to_owned()])
        );
    }
}
