//! The benchmarks that ran on this install, from their folders in `logs`. Nothing here writes: the folders are the
//! player's and other programs read them.
//!
//! A folder has a `report.json` since this launcher scores the lap. An older one, and one of `bench-watch.ps1`, has
//! `result.txt` alone and is listed with its lines. The limits and the order come from the launcher of vicity
//! (GPL-3.0-or-later), `launcher/src-tauri/src/history.rs`; the files are jaxe's own.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use super::report::{self, Report, State};
use crate::files;
use crate::reports::Shield;

/// How many runs the window gets, the newest ones.
pub const MOST: usize = 200;
/// A `result.txt` has a few lines.
const LARGEST_RESULT: u64 = 64 * 1024;
const MOST_LINES: usize = 40;

pub struct History {
    /// Newest first, without their frames.
    pub runs: Vec<Report>,
    /// How many folders there are.
    pub total: usize,
}

/// Whether this is the name of a benchmark's folder. The window knows a run by it alone.
fn is_name(name: &str) -> bool {
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^bench-[A-Za-z0-9-]{1,40}$").expect("a valid pattern"));
    NAME.is_match(name)
}

/// The folder of a run by its name. A link is not followed.
fn folder(logs: &Path, id: &str) -> Option<PathBuf> {
    let dir = logs.join(id);
    (is_name(id) && !files::is_link(&dir) && dir.is_dir()).then_some(dir)
}

/// What this folder says about its run: its report, or the lines of its `result.txt`, or that it has neither.
fn read(dir: &Path, id: &str, shield: &Shield) -> Report {
    if let Some(report) = report::load(dir) {
        // By the folder it is in now, which the window asks for.
        return Report {
            id: id.to_owned(),
            ..report
        };
    }
    let path = dir.join("result.txt");
    let small = fs::metadata(&path).is_ok_and(|file| file.len() <= LARGEST_RESULT);
    let text = (small && !files::is_link(&path)).then(|| fs::read(&path).ok());
    let Some(text) = text.flatten() else {
        return Report {
            id: id.to_owned(),
            state: State::Rejected,
            reasons: vec!["unscored".to_owned()],
            ..Report::default()
        };
    };
    let text = String::from_utf8_lossy(&text);
    let lines = text.trim_start_matches('\u{feff}').lines();
    let lines = lines.filter(|line| !line.trim().is_empty());
    Report {
        id: id.to_owned(),
        state: State::Summary,
        summary: lines
            .take(MOST_LINES)
            .map(|line| report::clean(shield, line))
            .collect(),
        ..Report::default()
    }
}

/// Every run, newest first by its folder's name, which begins with its time. Without the one that is `running`: it has
/// nothing to show yet.
pub fn list(logs: &Path, shield: &Shield, running: Option<&str>) -> History {
    let entries = fs::read_dir(logs).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| running != Some(name.as_str()) && folder(logs, name).is_some())
        .collect();
    names.sort_unstable_by(|a, b| b.cmp(a));
    let total = names.len();
    let runs = names.iter().take(MOST).map(|name| {
        let mut run = read(&logs.join(name), name, shield);
        run.has_frames = run.frames.iter().any(|second| !second.us.is_empty());
        run.frames = vec![];
        run
    });
    History {
        runs: runs.collect(),
        total,
    }
}

/// One run with its frames. `None` when there is no such folder.
pub fn one(logs: &Path, id: &str, shield: &Shield) -> Option<Report> {
    let mut run = read(&folder(logs, id)?, id, shield);
    run.has_frames = run.frames.iter().any(|second| !second.us.is_empty());
    Some(run)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::TempDir;
    use crate::reports::Names;
    use crate::testing;

    fn shield() -> Shield {
        Shield::new(&Names {
            user: "Mara".to_owned(),
            pc: "TOWER-7".to_owned(),
            folder: "mara.k".to_owned(),
            domain: "OFFICE".to_owned(),
        })
    }

    fn scored(logs: &Path, id: &str, change: impl FnOnce(&mut Report)) {
        let mut report = Report {
            format: report::FORMAT.to_owned(),
            id: id.to_owned(),
            state: State::Comparable,
            route: Some("ab".repeat(32)),
            frames: vec![report::Second {
                from: 0,
                to: 1000,
                us: vec![500_000, 500_000],
            }],
            ..Report::default()
        };
        change(&mut report);
        fs::create_dir_all(logs.join(id)).unwrap();
        report::write(&logs.join(id), &report).unwrap();
    }

    #[test]
    fn runs_are_listed_newest_first_and_only_from_benchmark_folders() {
        let dir = TempDir::new("history-list").unwrap();
        let logs = dir.path();
        scored(logs, "bench-20261224-120000", |_| {});
        scored(logs, "bench-20261225-090000", |report| {
            report.state = State::Rejected;
            report.reasons = vec!["shaders".to_owned()];
        });
        // Things that are no run: a file, another folder, a name the window could not send back, a link to a run.
        fs::write(logs.join("bench-20261226-000000"), "").unwrap();
        fs::create_dir_all(logs.join("launcher")).unwrap();
        fs::create_dir_all(logs.join("bench-with a space")).unwrap();
        testing::link(
            &logs.join("bench-20261224-120000"),
            &logs.join("bench-20261227-link"),
        );

        let history = list(logs, &shield(), None);
        let ids: Vec<_> = history.runs.iter().map(|run| run.id.as_str()).collect();
        assert_eq!(ids, ["bench-20261225-090000", "bench-20261224-120000"]);
        assert_eq!(history.total, 2);
        // A run that was rejected stays listed, with its reason.
        assert_eq!(history.runs[0].state, State::Rejected);
        assert_eq!(history.runs[0].reasons, ["shaders"]);
        // The list is without frames, and says who has some.
        assert!(history.runs[1].has_frames && history.runs[1].frames.is_empty());

        let one = one(logs, "bench-20261224-120000", &shield()).unwrap();
        assert_eq!(one.frames[0].us, [500_000, 500_000]);
        for id in [
            "bench-20261227-link",
            "bench-20261226-000000",
            "launcher",
            "bench-with a space",
            "bench-20261224-120000/..",
            "",
        ] {
            assert!(super::one(logs, id, &shield()).is_none(), "{id}");
        }
        // The one that runs has nothing to show yet.
        let others = list(logs, &shield(), Some("bench-20261225-090000"));
        assert_eq!((others.runs.len(), others.total), (1, 1));
        assert_eq!(others.runs[0].id, "bench-20261224-120000");
        assert_eq!(list(&logs.join("none"), &shield(), None).total, 0);
    }

    #[test]
    fn an_old_folder_has_its_summary_alone_without_folders_or_names() {
        let dir = TempDir::new("history-old").unwrap();
        let logs = dir.path();
        let old = logs.join("bench-20261101-200000");
        fs::create_dir_all(&old).unwrap();
        let result = concat!(
            "\u{feff}viewport check pass tracked=195 samples=195\r\n",
            "avg 58.7 fps | 1% low 49.1 | 5% low 53.6 | seconds at 58+ fps 91% | worst p99 frame 24.5 ms | 178 s | deaths 0\r\n",
            "host: preparing 4.2 ms, waiting for card 9.8 ms, process CPU 61%\r\n",
            "\r\n",
            "perf log: C:\\Users\\Mara Smith\\My Games\\jaxe\\logs\\perf-20261101-200000.csv\r\n",
        );
        fs::write(old.join("result.txt"), result).unwrap();
        // A report of a format this launcher does not know is not read, and its folder falls back to the summary.
        scored(logs, "bench-20261102-200000", |report| {
            report.format = "jaxe-benchmark-report/9".to_owned()
        });
        fs::write(
            logs.join("bench-20261102-200000").join("result.txt"),
            "The fly never started (see \\\\TOWER-7\\d\\tp-log.txt and the run log).\r\n",
        )
        .unwrap();
        fs::create_dir_all(logs.join("bench-20261103-200000")).unwrap();

        let history = list(logs, &shield(), None);
        let [empty, newer, old] = &history.runs[..] else {
            panic!("{}", history.runs.len());
        };
        assert_eq!(
            (empty.state, &empty.reasons),
            (State::Rejected, &vec!["unscored".to_owned()])
        );
        assert_eq!(newer.state, State::Summary);
        assert_eq!(newer.summary, ["The fly never started (see <folder>"]);
        assert_eq!(old.state, State::Summary);
        assert_eq!(old.figures, None);
        assert_eq!(old.summary.len(), 4);
        assert!(old.summary[1].starts_with("avg 58.7 fps | 1% low 49.1 |"));
        assert_eq!(old.summary[3], "perf log: <folder>");
        let sent = serde_json::to_string(&history.runs).unwrap().to_lowercase();
        for private in ["mara", "tower-7", "users", "c:\\\\", "smith", "games"] {
            assert!(!sent.contains(private), "{private}: {sent}");
        }
        // Its text to copy says what it is.
        let text = report::text(old);
        assert!(
            text.contains("result: summary only (an older run without a report)\r\n"),
            "{text}"
        );
        assert!(text.contains("  avg 58.7 fps | 1% low 49.1 |"));
        assert!(!text.contains("(scored"), "{text}");
    }

    #[test]
    fn only_the_newest_runs_are_sent_and_the_count_says_how_many_there_are() {
        let dir = TempDir::new("history-many").unwrap();
        for n in 0..MOST + 3 {
            fs::create_dir_all(dir.path().join(format!("bench-20260101-{n:06}"))).unwrap();
        }
        let history = list(dir.path(), &shield(), None);
        assert_eq!((history.runs.len(), history.total), (MOST, MOST + 3));
        assert_eq!(
            history.runs[0].id,
            format!("bench-20260101-{:06}", MOST + 2)
        );
    }
}
