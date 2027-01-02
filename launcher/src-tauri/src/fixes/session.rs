//! What the last game's log says about flicker: the part of `Get-LastSession` that is about shadows.

use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use chrono::NaiveDateTime;
use regex::Regex;

/// The last game, when it was started with a test in reach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub key: String,
    /// `base`, `trial`, `saved` or `aggressive`.
    pub state: String,
    /// The picture went dark for a moment in at least two stretches of play.
    pub repeated_dips: bool,
}

impl Session {
    pub fn was_trial(&self) -> bool {
        self.state.eq_ignore_ascii_case("trial")
    }
}

/// A log as it was at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Log {
    path: PathBuf,
    size: u64,
    changed: SystemTime,
}

/// The newest `run-*.log.err`.
pub fn newest(logs: &Path) -> Option<Log> {
    let entries = fs::read_dir(logs).ok()?.flatten();
    let runs = entries.filter(|e| {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        name.starts_with("run-") && name.ends_with(".log.err")
    });
    let logs = runs.filter_map(|e| {
        let about = e.metadata().ok().filter(|m| m.is_file())?;
        Some(Log {
            path: e.path(),
            size: about.len(),
            changed: about.modified().ok()?,
        })
    });
    logs.max_by_key(|log| log.changed)
}

/// `None` when the game was started without a test in reach, when it never got into the city, and when the log cannot
/// be read.
pub fn read(log: &Log) -> Option<Session> {
    let (key, state) = test_of(&log.path)?;
    let repeated_dips = dips(&log.path)? >= 2;
    Some(Session {
        key,
        state,
        repeated_dips,
    })
}

/// The line `flicker::apply` gave for the start, in the settings saved beside the log.
fn test_of(log: &Path) -> Option<(String, String)> {
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^run-([0-9]{8}-[0-9]{6})\.log\.err$").unwrap());
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^shadowTest=([a-z0-9.-]{1,180}) (base|trial|saved|aggressive)$").unwrap()
    });
    let name = log.file_name()?.to_str()?;
    let stamp = NAME.captures(name)?.get(1)?.as_str();
    let mut settings =
        BufReader::new(File::open(log.with_file_name(format!("settings-{stamp}.txt"))).ok()?);
    let mut line = vec![];
    for _ in 0..8 {
        if !next(&mut settings, &mut line)? {
            break;
        }
        if let Some(found) = LINE.captures(&String::from_utf8_lossy(&line)) {
            return Some((found[1].to_owned(), found[2].to_owned()));
        }
    }
    None
}

/// The next line without its end. `Some(false)` at the end of the file, `None` when it cannot be read.
fn next(file: &mut impl BufRead, line: &mut Vec<u8>) -> Option<bool> {
    line.clear();
    let read = file.read_until(b'\n', line).ok()?;
    while line.last().is_some_and(|b| matches!(b, b'\n' | b'\r')) {
        line.pop();
    }
    Some(read > 0)
}

/// How many stretches of play had a dip. The engine reports flashes once per second and its fps about every five: one
/// severe report counts per fps line, even if quiet seconds follow it.
fn dips(log: &Path) -> Option<u32> {
    static COLOUR: LazyLock<Regex> = LazyLock::new(|| Regex::new("\x1b\\[[0-9;]*m").unwrap());
    static FLASH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(\S+?)Z\s.*?jaxe_gpu::flash\S*\s+AMD lighting: sampled frames samples=([0-9]{1,8})\b.*?\bsevere=([0-9]{1,8})\b").unwrap()
    });
    static FPS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\S+?)Z\s.*?jaxe_gpu::host\S*\s+([0-9.]+) fps, .*?, ([0-9]+) draws/frame")
            .unwrap()
    });
    let mut file = BufReader::new(File::open(log).ok()?);
    let mut line = vec![];
    let mut played = false;
    let mut windows = 0;
    let mut pending: Option<(NaiveDateTime, f64)> = None;
    let mut last: Option<NaiveDateTime> = None;
    while next(&mut file, &mut line)? {
        let text = String::from_utf8_lossy(&line);
        let flash = text.contains("AMD lighting: sampled frames");
        if !flash && !text.contains("jaxe_gpu::host") {
            continue;
        }
        let text = COLOUR.replace_all(&text, "");
        if flash {
            if let Some(found) = FLASH.captures(&text) {
                let number = |i: usize| found[i].parse::<u32>().unwrap_or(0);
                let (samples, severe) = (number(2), number(3));
                if samples >= 12
                    && (1..=samples).contains(&severe)
                    && let Some(at) = time(&found[1])
                {
                    pending = Some((at, samples.into()));
                }
            }
            continue;
        }
        let Some(found) = FPS.captures(&text) else {
            continue;
        };
        // Used up even in menus: a sample from before a pause says nothing about what comes after.
        let dip = pending.take();
        if found[3].parse::<u32>().ok()? < 1000 {
            continue;
        }
        let at = time(&found[1])?;
        let fps: f64 = found[2].parse().ok()?;
        played = true;
        // Lower frame rates are fine with at least half a second of samples, capped at the original 30. A dip that
        // spans two windows counts once.
        if let Some((dip, samples)) = dip
            && samples >= (fps / 2.0).min(30.0)
            && (0.0..=6.0).contains(&seconds(dip, at))
            && last.is_none_or(|last| seconds(last, dip) >= 2.0)
        {
            last = Some(dip);
            windows += 1;
        }
    }
    played.then_some(windows)
}

fn time(text: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").ok()
}

fn seconds(from: NaiveDateTime, to: NaiveDateTime) -> f64 {
    (to - from).as_seconds_f64()
}
