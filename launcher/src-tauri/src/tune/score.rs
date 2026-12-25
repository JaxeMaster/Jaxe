//! How the benchmark's lap went, from what the engine wrote: `release/bench-watch.ps1`. Only the seconds of the lap
//! count, and only a lap with the right view and without a death can decide about the CPU balancing. One that still made
//! shaders cannot either: it was slower than the next one will be. Nor can one with Debug Mode or a switch that
//! measures or traces, which slow it down (`bench-watch.ps1` does not look at either).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Value, json};

use super::frames;
use crate::files;
use crate::text;
use crate::text::Text;

/// The lap's first seconds still load.
const SETTLING: f64 = 5.0;
const FEWEST: usize = 10;

macro_rules! pattern {
    ($text:literal) => {{
        static PATTERN: OnceLock<Regex> = OnceLock::new();
        PATTERN.get_or_init(|| Regex::new(concat!("(?i)", $text)).expect("a fixed pattern"))
    }};
}

/// `tp-log.txt`.
struct Lap {
    lines: Vec<String>,
}

impl Lap {
    fn read(dir: &Path) -> Self {
        let text = fs::read(dir.join("tp-log.txt")).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let lines = text.trim_start_matches('\u{feff}').lines();
        Self {
            lines: lines.map(str::to_owned).collect(),
        }
    }

    fn with<'a>(&'a self, pattern: &'a Regex) -> impl DoubleEndedIterator<Item = &'a str> {
        let lines = self.lines.iter().map(String::as_str);
        lines.filter(|line| pattern.is_match(line))
    }

    fn has(&self, pattern: &Regex) -> bool {
        self.with(pattern).next().is_some()
    }

    fn start(&self) -> Option<f64> {
        let line = self
            .with(pattern!(r"lap 1 start(ed)? unix=([\d.]+)"))
            .next();
        line.map(unix).filter(|at| *at != 0.0)
    }

    fn end(&self) -> f64 {
        let line = self
            .with(pattern!(r"(finished|stopped|failed).*unix=([\d.]+)"))
            .next_back();
        line.map(unix).filter(|at| *at != 0.0).unwrap_or(f64::MAX)
    }

    fn deaths(&self) -> usize {
        self.with(pattern!("DEATH/RESPAWN")).count()
    }

    fn finished(&self) -> bool {
        self.has(pattern!("finished.*unix=")) && !self.has(pattern!("(stopped|failed).*unix="))
    }

    /// The first part of a line that matches, as the engine wrote it.
    fn part(&self, pattern: &Regex) -> Option<String> {
        let found = self.lines.iter().find_map(|line| pattern.find(line));
        found.map(|found| found.as_str().trim_end().to_owned())
    }
}

/// How a lap went.
#[derive(Debug, Default)]
pub struct Scored {
    /// What `result.txt` says.
    pub lines: Vec<Text>,
    /// The view was the right one all the way.
    pub valid: bool,
    pub deaths: usize,
    /// The drive began, and it ended as it should.
    pub started: bool,
    pub finished: bool,
    /// `route_blake3`: the same for the same way with the same camera.
    pub route: Option<String>,
    /// The engine's line about the way: its length, the laps, the speed.
    pub course: Option<String>,
    /// The engine's line about the view.
    pub view: Option<String>,
    /// The performance log's name.
    pub log: Option<String>,
    /// Its part of the lap. `None` without a log or a lap.
    pub frames: Option<frames::Lap>,
}

fn unix(line: &str) -> f64 {
    static TIME: OnceLock<Regex> = OnceLock::new();
    let time = TIME.get_or_init(|| Regex::new(r"unix=([\d.]+)").expect("a fixed pattern"));
    let found = time.captures(line).and_then(|found| found[1].parse().ok());
    found.unwrap_or_default()
}

/// Scores the lap in `dir`, the benchmark's folder, with the install's newest performance log. `diagnostics`: the run
/// measured or traced something meanwhile.
pub fn score(logs: &Path, dir: &Path, diagnostics: bool) -> Scored {
    let lap = Lap::read(dir);
    let done = fs::read(dir.join("done.txt")).ok();
    let done = done.map(|text| String::from_utf8_lossy(&text).into_owned());
    let checks: Vec<&str> = lap
        .with(pattern!("viewport check (pass|invalid) "))
        .collect();
    let mut valid = checks.len() == 1 && pattern!("viewport check pass ").is_match(checks[0]);
    let detached = lap.has(pattern!("detached camera v[0-9]+,"));
    if detached {
        let views: Vec<&str> = lap
            .with(pattern!("detached=true camera mismatches="))
            .collect();
        let said = done
            .as_deref()
            .map(|text| text.trim_start_matches('\u{feff}').trim());
        valid = valid
            && views.len() == 1
            && pattern!(r"mismatches=0\s*$").is_match(views[0])
            && said.is_some_and(|text| text.eq_ignore_ascii_case("drive benchmark done"));
    }

    let mut out = vec![];
    if !valid {
        out.push(text!("tune.bench.unscored"));
    }
    if let Some(check) = checks.last() {
        out.push(text!("tune.line", check));
    }
    let csv = newest(logs);
    let start = lap.start();
    let measured = csv.as_ref().zip(start);
    let measured = measured.map(|(csv, start)| frames::read(csv, start + SETTLING, lap.end()));
    match (&csv, start) {
        (None, _) => out.push(text!("tune.bench.noLog")),
        _ if detached && !valid => out.push(text!("tune.bench.discard")),
        (_, None) => {
            let file = dir.join("tp-log.txt");
            out.push(text!("tune.bench.notStarted", &file.display()));
        }
        (Some(csv), Some(start)) => {
            let seconds = Seconds::read(csv, start + SETTLING, lap.end());
            let count = seconds.fps.len();
            if count < FEWEST {
                out.push(text!("tune.bench.fewRows", &count));
            } else {
                let deaths = lap.deaths();
                out.extend(seconds.lines(deaths));
                let current = lap.with(pattern!("detached camera v2,")).count() == 1;
                if current && valid && deaths == 0 && done.is_some() && lap.finished() {
                    let compiled = measured.as_ref().and_then(frames::Lap::compiled);
                    let trial = dir.join("cpu-trial.json").is_file();
                    if !diagnostics && compiled != Some(true) {
                        out.extend(decide(logs, dir, average(&seconds.fps), seconds.low(0.01)));
                    } else if trial && diagnostics {
                        out.push(text!("tune.bench.diagnostics"));
                    } else if trial {
                        out.push(text!("tune.bench.compiled"));
                    }
                }
            }
        }
    }
    let name = |path: &PathBuf| Some(path.file_name()?.to_string_lossy().into_owned());
    let log = csv.as_ref().and_then(name);
    let csv = csv
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    out.push(text!("tune.bench.log", &csv));
    Scored {
        lines: out,
        valid,
        deaths: lap.deaths(),
        started: start.is_some(),
        finished: done.is_some() && lap.finished(),
        route: lap
            .part(pattern!("route_blake3=[0-9a-f]{16,128}"))
            .map(|found| found["route_blake3=".len()..].to_owned()),
        course: lap.part(pattern!(r"route: \d+ points, [^\r\n]*")),
        view: checks.last().map(|line| (*line).to_owned()),
        log,
        frames: measured,
    }
}

/// The performance log written last.
fn newest(logs: &Path) -> Option<PathBuf> {
    let files = fs::read_dir(logs).ok()?.flatten().filter(|entry| {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        name.starts_with("perf-") && name.ends_with(".csv") && entry.path().is_file()
    });
    let time = |entry: &fs::DirEntry| entry.metadata().and_then(|m| m.modified()).ok();
    files.max_by_key(time).map(|entry| entry.path())
}

/// The rows of the lap, one a second. Frame rates and spacings are in order of size.
struct Seconds {
    fps: Vec<f64>,
    slowest: f64,
    /// `None` without a sample.
    cpu: Option<f64>,
    preparing: f64,
    waiting: f64,
}

impl Seconds {
    fn read(csv: &Path, from: f64, to: f64) -> Self {
        let text = fs::read(csv).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let mut lines = text.trim_start_matches('\u{feff}').lines();
        let names: Vec<&str> = lines.next().unwrap_or_default().split(',').collect();
        const CPU: usize = 3;
        let columns = [
            "unix_ms",
            "fps",
            "present_p99_ms",
            "process_cpu_pct",
            "preparing_ms",
            "gpu_wait_ms",
        ]
        .map(|name| {
            names
                .iter()
                .position(|n| n.trim_matches('"').eq_ignore_ascii_case(name))
        });
        let rows: Vec<[f64; 6]> = lines
            .filter(|line| !line.is_empty())
            .filter_map(|line| {
                // Only text columns behind these have quotes. A missing value is a 0, as in PowerShell.
                let cells: Vec<&str> = line.split(',').collect();
                let mut row = [0.0; 6];
                for (at, column) in columns.into_iter().enumerate() {
                    let cell = column.and_then(|at| cells.get(at)).unwrap_or(&"");
                    let cell = cell.trim_matches('"').trim();
                    row[at] = match cell.parse() {
                        Ok(value) => value,
                        // The engine leaves it blank while it has no new one, most of all while the game hangs.
                        Err(_) if at == CPU => f64::NAN,
                        Err(_) if cell.is_empty() => 0.0,
                        Err(_) => return None,
                    };
                }
                let at = row[0] / 1000.0;
                (at >= from && at <= to && row[1] > 0.0).then_some(row)
            })
            .collect();
        let column = |at: usize| rows.iter().map(|row| row[at]).collect::<Vec<_>>();
        let mut fps = column(1);
        fps.sort_by(f64::total_cmp);
        let mut cpu = column(CPU);
        cpu.retain(|share| (0.0..=100.0).contains(share));
        Self {
            fps,
            slowest: column(2).into_iter().fold(0.0, f64::max),
            cpu: (!cpu.is_empty()).then(|| average(&cpu)),
            preparing: average(&column(4)),
            waiting: average(&column(5)),
        }
    }

    /// The frame rate that this part of the seconds was below.
    fn low(&self, part: f64) -> f64 {
        self.fps[(self.fps.len() as f64 * part) as usize]
    }

    fn lines(&self, deaths: usize) -> [Text; 2] {
        let count = self.fps.len();
        let fast = self.fps.iter().filter(|fps| **fps >= 58.0).count();
        [
            text!(
                "tune.bench.fps",
                &amount(average(&self.fps), 1),
                &amount(self.low(0.01), 1),
                &amount(self.low(0.05), 1),
                &amount(100.0 * fast as f64 / count as f64, 0),
                &amount(self.slowest, 1),
                &count,
                &deaths,
            ),
            text!(
                "tune.bench.host",
                &amount(self.preparing, 1),
                &amount(self.waiting, 1),
                &self
                    .cpu
                    .map_or("N/A".to_owned(), |cpu| amount(cpu, 0) + "%"),
            ),
        ]
    }
}

fn average(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

/// `{0:N1}`: thousands apart, and a half rounds up.
fn amount(value: f64, places: usize) -> String {
    let text = super::measure::number(value);
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let digits: String = part.chars().chain("00".chars()).take(places).collect();
    let up = part
        .as_bytes()
        .get(places)
        .is_some_and(|digit| *digit >= b'5');
    let Ok(number) = format!("{whole}{digits}").parse::<u64>() else {
        return text;
    };
    let number = format!("{:0width$}", number + u64::from(up), width = places + 1);
    let (whole, part) = number.split_at(number.len() - places);
    let mut out = String::new();
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if places > 0 {
        out = format!("{out}.{part}");
    }
    out
}

/// `Save-CpuTrial`: the first lap ran with the CPU balancing, the second without; then the better one stays. What is
/// compared comes from this lap's own folder, so that another benchmark cannot change the choice.
fn decide(logs: &Path, dir: &Path, fps: f64, low: f64) -> Option<Text> {
    let trial = dir.join("cpu-trial.json");
    if !trial.is_file() {
        return None;
    }
    let read = || {
        let text = fs::read_to_string(&trial).ok()?;
        serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok()
    };
    let Some(trial) = read() else {
        return Some(text!("tune.bench.trialFailed"));
    };
    let key = trial["Key"].as_str().filter(|key| !key.is_empty())?;
    if fps <= 0.0 || low <= 0.0 {
        return None;
    }
    let number = |name: &str| trial[name].as_f64().unwrap_or_default();
    let (first, first_low) = (number("Fps"), number("Low"));
    let (result, message) = if first == 0.0 {
        let result = json!({ "Key": key, "Camera": "detached-v2", "Fps": fps, "Low": low });
        (result, text!("tune.bench.trialFirst"))
    } else {
        // Two runs differ a little anyway, and a drop in the 1% low is no gain.
        let keep = first >= 1.02 * fps && first_low >= low;
        let message = text!(
            "tune.bench.trialSet",
            if keep { "on" } else { "off" },
            &amount(first, 1),
            &amount(first_low, 1),
            &amount(fps, 1),
            &amount(low, 1),
        );
        (json!({ "Key": key, "Enabled": keep }), message)
    };
    // With the mark, as Windows PowerShell writes it: without one it reads a file in the PC's own code page.
    let text = format!("\u{feff}{result:#}\r\n");
    match files::write_whole(&logs.join("cpu-balance.json"), text.as_bytes()) {
        Ok(()) => Some(message),
        Err(_) => Some(text!("tune.bench.trialFailed")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_amount_is_rounded_and_grouped_as_powershell_does() {
        assert_eq!(amount(59.95, 1), "60.0");
        assert_eq!(amount(0.35, 1), "0.4");
        assert_eq!(amount(0.04, 1), "0.0");
        assert_eq!(amount(999.96, 1), "1,000.0");
        assert_eq!(amount(1_234_567.25, 1), "1,234,567.3");
        assert_eq!(amount(99.5, 0), "100");
        assert_eq!(amount(7.0, 0), "7");
        assert_eq!(amount(f64::NAN, 1), "NaN");
    }
}
