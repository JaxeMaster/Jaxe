//! How the last game ran, from its log: `Get-LastSession`. The engine writes its frame rate and the spacing of its
//! frames every five seconds.

use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::SystemTime;

use chrono::{DateTime, Local, NaiveDateTime, TimeDelta};
use regex::Regex;
use serde::Serialize;
use serde_json::json;

use crate::ctx::Ctx;

/// `lastSession`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Session {
    /// When the game started, in local time: `2026-12-24T18:30:00`.
    pub when: String,
    pub minutes: i64,
    /// Frames per second over the whole session, and in busy places when there were enough of them.
    pub avg: i64,
    pub busy: Option<i64>,
    /// Frames that took half a second or more.
    pub freezes: i64,
    /// Frames that took 100 ms or more. Older engines did not count them.
    pub hitches: Option<i64>,
}

#[derive(Default)]
struct Read {
    looked: bool,
    log: Option<Log>,
    session: Option<Session>,
}

#[derive(Default)]
pub struct Last(Mutex<Read>);

impl Last {
    fn lock(&self) -> MutexGuard<'_, Read> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A log as it was when it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Log {
    pub path: PathBuf,
    changed: SystemTime,
    length: u64,
}

/// Reads the newest log when the launcher opens and after each game, on a thread of its own: a debug log can have
/// gigabytes.
pub fn tell(ctx: &Arc<Ctx>) {
    let log = newest(&ctx.install.logs());
    {
        let mut last = ctx.play.session.lock();
        // The log of a running game changes all the time.
        if last.looked && (last.log == log || super::presence::game(ctx).running) {
            return;
        }
        last.looked = true;
        last.log = log.clone();
    }
    let ctx = ctx.clone();
    thread::spawn(move || {
        let session = log.as_ref().and_then(|log| read(&log.path));
        let mut last = ctx.play.session.lock();
        if last.log == log {
            last.session = session;
            ctx.fact("lastSession", &json!({ "session": last.session }));
            drop(last);
            ctx.touch();
        }
    });
}

/// The newest `run-*.log.err`.
pub fn newest(logs: &Path) -> Option<Log> {
    let entries = fs::read_dir(logs).into_iter().flatten().flatten();
    let mut found: Vec<Log> = entries
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name.starts_with("run-") && name.ends_with(".log.err")
        })
        .filter_map(|entry| {
            let about = entry.metadata().ok().filter(|about| about.is_file())?;
            Some(Log {
                path: entry.path(),
                changed: about.modified().ok()?,
                length: about.len(),
            })
        })
        .collect();
    // Of two with the same time the first by name, as PowerShell's stable sort leaves it.
    found.sort_by(|a, b| b.changed.cmp(&a.changed).then_with(|| a.path.cmp(&b.path)));
    found.into_iter().next()
}

struct Patterns {
    name: Regex,
    colour: Regex,
    hitches: Regex,
    fps: Regex,
    gap: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let pattern = |text| Regex::new(text).expect("a valid pattern");
        Patterns {
            name: pattern(r"(?i)^run-(\d{8}-\d{6})"),
            colour: pattern(r"\x1b\[[0-9;]*m"),
            hitches: pattern(
                r"(?i)jaxe_gpu::host: hitch totals ge100_ms=([0-9]{1,10}) ge500_ms=([0-9]{1,10})$",
            ),
            fps: pattern(r"^(\S+?)Z\s.*?jaxe_gpu::host\S*\s+([\d.]+) fps, .*?, (\d+) draws/frame"),
            gap: pattern(
                r"^(\S+?)Z\s.*?jaxe_gpu::host\S*\s+times between presents.*?longest ([\d.]+)",
            ),
        }
    })
}

fn time(text: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").ok()
}

/// What the lines of a log add up to.
#[derive(Default)]
struct Tally {
    hitches: Option<(i64, i64)>,
    all: Vec<f64>,
    busy: Vec<f64>,
    gaps: Vec<(NaiveDateTime, f64)>,
    start: Option<NaiveDateTime>,
    end: Option<NaiveDateTime>,
}

impl Tally {
    /// `None` when a line has a time or a number that is none: the log is damaged and says nothing for sure.
    fn line(&mut self, line: &str) -> Option<()> {
        if !line.contains("jaxe_gpu::host") {
            return Some(());
        }
        let line = patterns().colour.replace_all(line, "");
        if let Some(found) = patterns().hitches.captures(&line) {
            self.hitches = Some((found[1].parse().ok()?, found[2].parse().ok()?));
        } else if let Some(found) = patterns().fps.captures(&line) {
            let draws: i64 = found[3].parse().ok()?;
            if draws >= 1000 {
                self.rate(time(&found[1])?, found[2].parse().ok()?, draws);
            }
        } else if self.hitches.is_none()
            && let Some(found) = patterns().gap.captures(&line)
        {
            self.gaps.push((time(&found[1])?, found[2].parse().ok()?));
        }
        Some(())
    }

    fn rate(&mut self, at: NaiveDateTime, fps: f64, draws: i64) {
        self.start.get_or_insert(at);
        self.end = Some(at);
        self.all.push(fps);
        if draws >= 7000 {
            self.busy.push(fps);
        }
    }

    fn session(mut self, when: NaiveDateTime) -> Option<Session> {
        let (start, end) = (self.start?, self.end?);
        // New engines count every gap of the session. Before that a log only has the longest of each window, of which
        // the first half a minute is loading.
        let freezes = self.hitches.map_or_else(
            || {
                let warm = start + TimeDelta::seconds(30);
                let frozen = |gap: &&(NaiveDateTime, f64)| gap.0 >= warm && gap.1 >= 500.0;
                self.gaps.iter().filter(frozen).count() as i64
            },
            |(_, freezes)| freezes,
        );
        self.busy.sort_by(f64::total_cmp);
        let middle = self.busy.get(self.busy.len() / 2);
        let minutes = (end - start).as_seconds_f64() / 60.0;
        Some(Session {
            when: when.format("%Y-%m-%dT%H:%M:%S").to_string(),
            minutes: whole(minutes),
            avg: whole(self.all.iter().sum::<f64>() / self.all.len() as f64),
            busy: middle
                .filter(|_| self.busy.len() >= 3)
                .map(|fps| whole(*fps)),
            freezes,
            hitches: self.hitches.map(|(hitches, _)| hitches),
        })
    }
}

/// `[int]` and `[Math]::Round`: halves go to the even number.
fn whole(value: f64) -> i64 {
    value.round_ties_even() as i64
}

/// `None` when no game got as far as drawing the world.
pub fn read(log: &Path) -> Option<Session> {
    let name = log.file_name()?.to_str()?;
    let when = match patterns().name.captures(name) {
        Some(stamp) => NaiveDateTime::parse_from_str(&stamp[1], "%Y%m%d-%H%M%S").ok()?,
        None => DateTime::<Local>::from(fs::metadata(log).ok()?.modified().ok()?).naive_local(),
    };
    let mut tally = Tally::default();
    let mut lines = BufReader::with_capacity(1 << 16, File::open(log).ok()?);
    let mut line = vec![];
    while lines.read_until(b'\n', &mut line).ok()? > 0 {
        let text = String::from_utf8_lossy(&line);
        tally.line(text.trim_end_matches(['\r', '\n']))?;
        line.clear();
    }
    tally.session(when)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use serde_json::Value;

    use super::*;
    use crate::testing::{self, Test};

    fn log(fps: f64) -> String {
        format!(
            "2026-12-24T18:00:05.0Z  INFO jaxe_gpu::host: {fps:.1} fps, 16.6 ms, 5000 draws/frame\n"
        )
    }

    fn wait(test: &Test, avg: &Value) {
        let start = Instant::now();
        while test
            .facts()
            .get("lastSession")
            .map(|s| &s["session"]["avg"])
            != Some(avg)
        {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "{:?}",
                test.facts()
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_log_is_read_after_the_game_and_not_while_it_runs() {
        let test = testing::ctx("play-session");
        // "Nothing was played yet" is an answer too, once it is known.
        tell(&test.ctx);
        wait(&test, &Value::Null);
        test.fact("game", &json!({ "running": true, "since": null }));
        test.file("jaxe/logs/run-20261224-180000.log.err", log(60.0));
        tell(&test.ctx);
        assert!(test.play.session.lock().log.is_none());
        test.fact("game", &json!({ "running": false, "since": null }));
        tell(&test.ctx);
        wait(&test, &60.into());
        assert_eq!(
            test.facts()["lastSession"]["session"]["when"],
            "2026-12-24T18:00:00"
        );
    }

    #[test]
    fn bytes_that_are_no_text_and_a_line_cut_short_cost_only_themselves() {
        let test = testing::ctx("play-session-damaged");
        let mut bytes = b"\xff\xfe\0 jaxe_gpu::host: junk\n".to_vec();
        bytes.extend(log(50.0).into_bytes());
        // The engine was stopped within a line.
        bytes.extend(b"2026-12-24T18:00:10.0Z  INFO jaxe_gpu::host: 6");
        let file = test.file("run-20261224-180000.log.err", bytes);
        assert_eq!(read(&file).unwrap().avg, 50);
    }
}
