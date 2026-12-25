//! The frame rate of a run, read from the engine's log: `Measure-RunFps`.

use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use chrono::NaiveDateTime;
use regex::Regex;

/// Below this many draws a menu or a loading screen is on, not the world.
const WORLD_DRAWS: f64 = 1500.0;
/// What comes sooner after the first reading in the world is still loading.
const SETTLING: i64 = 40;
const FEWEST: usize = 8;

/// `Measure-RunFps -Started`: the log has a reading from the world, so the countdown of a step can begin.
pub fn started(log: &Path) -> bool {
    read(log).is_some_and(|text| readings(&text).next().is_some())
}

/// `Measure-RunFps`: the median of the readings in the world. `None` without a log that can be read, or with too few.
pub fn fps(log: &Path) -> Option<f64> {
    let text = read(log)?;
    // The countdown and the score use the same readings.
    let mut readings = readings(&text).peekable();
    let first = readings.peek()?.0;
    let mut values: Vec<f64> = readings
        .filter(|(at, _)| (*at - first).num_seconds() >= SETTLING)
        .map(|(_, fps)| fps)
        .collect();
    if values.len() < FEWEST {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    Some(if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    })
}

/// The engine still writes the file; one that another program holds has no readings.
fn read(log: &Path) -> Option<String> {
    let bytes = fs::read(log).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// When and how fast, for every line of the world.
fn readings(text: &str) -> impl Iterator<Item = (NaiveDateTime, f64)> {
    static COLOUR: OnceLock<Regex> = OnceLock::new();
    static LINE: OnceLock<Regex> = OnceLock::new();
    let colour = COLOUR.get_or_init(|| Regex::new(r"\x1b\[[0-9;]*m").expect("a fixed pattern"));
    let line = LINE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)\.\d+Z\s+",
            r".*?jaxe_gpu::host:?\s+(\d+(?:\.\d+)?) fps, .*?, (\d+) draws/frame",
        ))
        .expect("a fixed pattern")
    });
    text.trim_start_matches('\u{feff}')
        .split(['\r', '\n'])
        .filter(|l| l.contains("draws/frame"))
        .filter_map(move |l| {
            let l = colour.replace_all(l, "");
            let found = line.captures(&l)?;
            if found[3].parse::<f64>().ok()? < WORLD_DRAWS {
                return None;
            }
            let at = NaiveDateTime::parse_from_str(&found[1], "%Y-%m-%dT%H:%M:%S").ok()?;
            Some((at, found[2].parse().ok()?))
        })
}

/// A number as Windows PowerShell puts it into a text: 15 digits, which hides that 57.35 is 57.349999999999994 inside.
pub fn number(value: f64) -> String {
    let short = format!("{value:.14e}");
    short
        .parse::<f64>()
        .map_or(short, |value| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::TempDir;

    #[test]
    fn a_number_reads_as_in_powershell() {
        assert_eq!(number((57.3 + 57.4) / 2.0), "57.35");
        assert_eq!(number((45.1 + 45.2) / 2.0), "45.15");
        assert_eq!(number(60.0), "60");
    }

    #[test]
    fn a_log_that_is_not_there_or_not_text_has_no_reading() {
        let dir = TempDir::new("tune-measure").unwrap();
        let log = dir.path().join("run.log.err");
        assert!(!started(&log) && fps(&log).is_none());
        fs::write(&log, [0xff, 0xfe, b'\n', 0, 0xc3]).unwrap();
        assert!(!started(&log) && fps(&log).is_none());
        assert!(!started(dir.path()) && fps(dir.path()).is_none());
    }
}
