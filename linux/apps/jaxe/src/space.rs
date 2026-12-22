//! The disk space the logs of old runs take, and the commands that free it.
//!
//! Nothing is removed until the player has seen the exact commands and confirmed them. A confirmed
//! cleanup looks again, holding the lock that keeps runs out, and runs the commands only when they,
//! and every path they remove, are still what the player saw. The commands run as they are shown,
//! with no shell.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow, bail};
use jaxe_core::paths;

/// rm takes this many files a command, so a long list stays under the system's argument limit.
const FILES_PER_RM: usize = 200;

/// A cleanup to show the player: the commands it runs, in order, and what they remove.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cleanup {
    /// The run logs folder every removed path is in.
    folder: PathBuf,
    /// Each command's program, then its arguments.
    commands: Vec<Vec<OsString>>,
    /// Every path the commands remove, sorted.
    removed: Vec<PathBuf>,
    pub bytes: u64,
    pub files: usize,
}

pub enum Confirmed {
    Freed {
        bytes: u64,
        files: usize,
    },
    /// What the commands would remove is no longer what the player saw: this is the cleanup now,
    /// if anything is left to remove. Nothing was run.
    Changed(Option<Cleanup>),
}

impl Cleanup {
    /// The commands as a shell would read them, each path on a continued line of its own.
    pub fn shown(&self) -> String {
        let mut shown = String::new();
        for command in &self.commands {
            for (index, arg) in command.iter().enumerate() {
                let arg = arg.to_string_lossy();
                if index > 0 {
                    shown.push_str(if arg.starts_with('/') {
                        " \\\n    "
                    } else {
                        " "
                    });
                }
                shown.push_str(&quoted(&arg));
            }
            shown.push('\n');
        }
        shown.pop();
        shown
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn run(&self) -> Result<()> {
        for command in &self.commands {
            let (program, args) = command.split_first().context("an empty command")?;
            let output = Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .output()
                .with_context(|| program.to_string_lossy().into_owned())?;
            if !output.status.success() {
                let said = String::from_utf8_lossy(&output.stderr);
                let why = said
                    .lines()
                    .rev()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("no output");
                bail!(
                    "{} stopped ({}): {}",
                    program.to_string_lossy(),
                    output.status,
                    why.trim()
                );
            }
        }
        Ok(())
    }
}

/// Runs `approved` once it is still what the player saw, holding the run lock, so no run writes a log meanwhile.
pub fn confirm(approved: &Cleanup) -> Result<Confirmed> {
    let _locked = crate::run::session::take_run_lock(&paths::state_home(), "jaxe gui", None)
        .map_err(|_| anyhow!("Close the game, then try again."))?;
    let now = logs(&approved.folder)?;
    if now.as_ref() != Some(approved) {
        return Ok(Confirmed::Changed(now));
    }
    approved.run()?;
    Ok(Confirmed::Freed {
        bytes: approved.bytes,
        files: approved.files,
    })
}

/// The size and number of the files among `paths`, without following links.
fn measure(paths: &[PathBuf]) -> (u64, usize) {
    let files = paths.iter().filter_map(|path| fs::symlink_metadata(path).ok()).filter(fs::Metadata::is_file);
    files.fold((0, 0), |(bytes, files), data| (bytes + data.len(), files + 1))
}

/// A run's name, `<date>-<time>-<process id>`, as `jaxe run` gives it: ordered by when it started.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Run {
    started: String,
    process: u64,
}

/// The files every run writes to the logs folder: its log, the kernel's lines from it, and its record.
const RUN_FILES: [&str; 3] = [".kernel.log", ".log", ".json"];

/// The run whose file `name` is, when it is one of the files every run writes.
fn run_of(name: &str) -> Option<Run> {
    let stem = RUN_FILES.iter().find_map(|kind| name.strip_suffix(kind))?;
    let (started, process) = stem.rsplit_once('-')?;
    let (date, time) = started.split_once('-')?;
    let digits = |text: &str, len: usize| {
        text.len() == len && text.bytes().all(|byte| byte.is_ascii_digit())
    };
    let process_ok = !process.is_empty()
        && process.len() <= 10
        && process.bytes().all(|byte| byte.is_ascii_digit());
    (digits(date, 8) && digits(time, 6) && process_ok).then(|| Run {
        started: started.to_owned(),
        process: process.parse().unwrap_or(0),
    })
}

/// The logs of every run but the newest, and the one `last.log` and `last.json` point to. Only
/// the files a run writes are removed, by their exact names; anything else in the folder, a
/// benchmark's files, captures, GPU dumps and screenshots included, stays.
pub fn logs(folder: &Path) -> Result<Option<Cleanup>> {
    if !folder.is_dir() {
        return Ok(None);
    }
    let mut runs: BTreeMap<Run, Vec<PathBuf>> = BTreeMap::new();
    for entry in fs::read_dir(folder).with_context(|| folder.display().to_string())? {
        let entry = entry.with_context(|| folder.display().to_string())?;
        let Some(run) = entry.file_name().to_str().and_then(run_of) else {
            continue;
        };
        // The entry's own type, so a link is never taken for the file it points to.
        if entry.file_type().is_ok_and(|kind| kind.is_file()) {
            runs.entry(run).or_default().push(entry.path());
        }
    }
    let mut kept: Vec<Run> = runs.keys().next_back().cloned().into_iter().collect();
    for link in ["last.log", "last.json"] {
        if let Some(run) = fs::read_link(folder.join(link)).ok().and_then(|to| {
            to.file_name()
                .and_then(|name| name.to_str())
                .and_then(run_of)
        }) {
            kept.push(run);
        }
    }
    let mut removed: Vec<PathBuf> = runs
        .into_iter()
        .filter(|(run, _)| !kept.contains(run))
        .flat_map(|(_, files)| files)
        .collect();
    if removed.is_empty() {
        return Ok(None);
    }
    removed.sort();
    let commands = removed
        .chunks(FILES_PER_RM)
        .map(|files| {
            let mut command = vec![OsString::from("rm"), OsString::from("--")];
            command.extend(files.iter().map(|file| file.as_os_str().to_owned()));
            command
        })
        .collect();
    let (bytes, files) = measure(&removed);
    Ok(Some(Cleanup {
        folder: folder.to_path_buf(),
        commands,
        removed,
        bytes,
        files,
    }))
}

/// `text` as a shell reads it back: as it is when it holds nothing a shell treats specially, else
/// in single quotes.
fn quoted(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-./=:+,@%".contains(&byte));
    if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path) {
        fs::write(path, b"0123456789").unwrap();
    }

    fn names(cleanup: &Cleanup) -> Vec<String> {
        cleanup
            .removed
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn old_logs_go_and_the_newest_run_the_last_links_and_other_files_stay() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        for name in [
            "20261210-101010-4242.log",
            "20261210-101010-4242.kernel.log",
            "20261210-101010-4242.json",
            "20261211-090000-7.log",
            "20261211-090000-7.json",
            "20261212-120000-99.log",
            "20261218-150000-1.log",
            "20261218-150000-1.json",
            "20261210-101010-4242.gpu.dump",
            "20261210-101010-4242.jxprof",
            "0123456789abcdef0123456789abcdef.log",
            "notes.log",
            "my-20261210-101010-1.log",
        ] {
            write(&dir.join(name));
        }
        fs::create_dir(dir.join("20261210-101010-4242.shots")).unwrap();
        fs::create_dir(dir.join("20261209-101010-1.log")).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        write(&elsewhere.path().join("20261201-000000-1.log"));
        std::os::unix::fs::symlink(
            elsewhere.path().join("20261201-000000-1.log"),
            dir.join("20261201-000000-1.log"),
        )
        .unwrap();
        std::os::unix::fs::symlink("20261211-090000-7.log", dir.join("last.log")).unwrap();

        let cleanup = logs(dir).unwrap().unwrap();

        assert_eq!(
            names(&cleanup),
            [
                "20261210-101010-4242.json",
                "20261210-101010-4242.kernel.log",
                "20261210-101010-4242.log",
                "20261212-120000-99.log",
            ]
        );
        assert_eq!((cleanup.files, cleanup.bytes), (4, 40));
        assert!(elsewhere.path().join("20261201-000000-1.log").is_file());
    }

    #[test]
    fn logs_are_removed_by_their_exact_paths_in_commands_of_bounded_length() {
        let folder = tempfile::tempdir().unwrap();
        for second in 0..=FILES_PER_RM {
            write(&folder.path().join(format!(
                "20261210-1000{:02}-{}.log",
                second % 60,
                second + 1
            )));
        }

        let cleanup = logs(folder.path()).unwrap().unwrap();

        assert_eq!(
            cleanup.commands.len(),
            1,
            "{} files fit one command",
            FILES_PER_RM
        );
        let command = &cleanup.commands[0];
        assert_eq!(&command[..2], ["rm", "--"]);
        assert_eq!(
            command[2..].iter().map(PathBuf::from).collect::<Vec<_>>(),
            cleanup.removed
        );
        let joined: Vec<String> = command
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            cleanup.shown().replace(" \\\n    ", " "),
            joined.join(" "),
            "what is shown is what runs"
        );
        assert!(
            cleanup
                .removed
                .iter()
                .all(|path| path.parent() == Some(folder.path()))
        );
    }

    #[test]
    fn nothing_to_remove_is_no_cleanup() {
        let folder = tempfile::tempdir().unwrap();
        write(&folder.path().join("20261218-150000-1.log"));
        assert_eq!(logs(folder.path()).unwrap(), None);
        assert_eq!(logs(&folder.path().join("missing")).unwrap(), None);
    }

    #[test]
    fn shown_commands_read_back_as_the_same_arguments() {
        let cases = [
            (
                "/home/me/.local/share/Jaxe/target",
                "/home/me/.local/share/Jaxe/target",
            ),
            ("/home/me/My Games/runs", "'/home/me/My Games/runs'"),
            ("/home/me/it's", r"'/home/me/it'\''s'"),
            ("$HOME;rm", "'$HOME;rm'"),
            ("", "''"),
        ];
        for (text, shown) in cases {
            assert_eq!(quoted(text), shown, "case {text:?}");
        }
    }
}
