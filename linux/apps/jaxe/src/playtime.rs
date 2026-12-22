//! Time played per profile, as Steam keeps it: the total and when the title last ran. Counted while the title runs,
//! a minute at a time, so a run that crashes or is killed still counts up to its last minute.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const STEP: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Played {
    pub seconds: u64,
    /// Unix time the title last ran until; 0 for never.
    pub last: i64,
}

fn file() -> PathBuf {
    jaxe_core::paths::state_home().join("playtime.json")
}

fn key(profile: Option<&str>) -> &str {
    profile.unwrap_or("default")
}

fn all(path: &Path) -> BTreeMap<String, Played> {
    std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub fn read(profile: Option<&str>) -> Played {
    all(&file()).get(key(profile)).copied().unwrap_or_default()
}

fn add_to(path: &Path, profile: Option<&str>, seconds: u64, now: i64) {
    let mut all = all(path);
    let played = all.entry(key(profile).to_owned()).or_default();
    played.seconds += seconds;
    played.last = now;
    let Ok(text) = serde_json::to_vec_pretty(&all) else { return };
    // Written beside and renamed over, so a crash mid-write cannot lose the totals.
    let temp = path.with_extension("json.new");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::write(&temp, text).is_ok() {
        let _ = std::fs::rename(&temp, path);
    }
}

/// Counts while it lives: started when the title starts, dropped when it ends.
pub struct Counting {
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl Counting {
    pub fn start(profile: Option<String>) -> Self {
        Self::start_at(file(), profile, STEP)
    }

    fn start_at(path: PathBuf, profile: Option<String>, step: Duration) -> Self {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("jaxe playtime".into())
            .spawn(move || {
                let (lock, wake) = &*flag;
                let mut since = Instant::now();
                let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if !*stopped {
                        stopped = wake.wait_timeout(stopped, step).unwrap_or_else(|e| e.into_inner()).0;
                    }
                    let seconds = since.elapsed().as_secs();
                    since += Duration::from_secs(seconds);
                    if seconds > 0 {
                        add_to(&path, profile.as_deref(), seconds, crate::run::clock::now());
                    }
                    if *stopped {
                        break;
                    }
                }
            })
            .ok();
        Self { stop, thread }
    }
}

impl Drop for Counting {
    fn drop(&mut self) {
        *self.stop.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.stop.1.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// "12.4 hours", "35 minutes": Steam's wording.
pub fn total(seconds: u64) -> String {
    match seconds {
        0..60 => "Not played yet".to_owned(),
        60..3600 => {
            let minutes = seconds / 60;
            format!("{minutes} minute{}", if minutes == 1 { "" } else { "s" })
        }
        _ => format!("{:.1} hours", seconds as f64 / 3600.0),
    }
}

/// "Today", "Yesterday", or the date `date` writes; `last` and `now` are Unix times, compared as local days.
pub fn day(last: i64, now: i64, date: impl Fn(i64) -> String) -> String {
    if last == 0 {
        return "Never".to_owned();
    }
    let local_day = |at: i64| {
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: localtime_r fills `tm` from a valid time.
        unsafe { libc::localtime_r(&at, &mut tm) };
        (at + tm.tm_gmtoff).div_euclid(86_400)
    };
    match local_day(now) - local_day(last) {
        0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        _ => date(last),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_add_up_per_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("playtime.json");
        add_to(&path, Some("personal"), 90, 100);
        add_to(&path, Some("personal"), 30, 200);
        add_to(&path, None, 5, 300);
        let all = all(&path);
        assert_eq!(all["personal"], Played { seconds: 120, last: 200 });
        assert_eq!(all["default"], Played { seconds: 5, last: 300 });
    }

    #[test]
    fn counting_stops_immediately_on_drop_even_with_long_step() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("playtime.json");
        let started = Instant::now();
        let counting = Counting::start_at(path.clone(), Some("personal".into()), Duration::from_secs(60));
        drop(counting);
        assert!(started.elapsed() < Duration::from_secs(2), "drop must not wait for STEP");
        assert!(!path.exists(), "a zero-second run does not fabricate playtime");
    }

    #[test]
    fn totals_read_as_steam_writes_them() {
        let cases = [
            (0, "Not played yet"),
            (59, "Not played yet"),
            (60, "1 minute"),
            (35 * 60, "35 minutes"),
            (3600, "1.0 hours"),
            (12 * 3600 + 1440, "12.4 hours"),
        ];
        for (seconds, want) in cases {
            assert_eq!(total(seconds), want, "{seconds}s");
        }
    }

    #[test]
    fn days_read_as_words_near_now() {
        let now = 1_800_000_000;
        let date = |_| "a date".to_owned();
        let cases = [
            (0, "Never"),
            (now - 1, "Today"),
            (now - 86_400, "Yesterday"),
            (now - 9 * 86_400, "a date"),
        ];
        for (last, want) in cases {
            assert_eq!(day(last, now, date), want, "last={last}");
        }
    }
}
