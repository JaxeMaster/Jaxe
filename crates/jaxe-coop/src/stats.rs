//! The numbers file: one line of JSON a second, and one for each thing that happens.
//!
//! The log's status line is for reading; this is for a program (or a person with `jq`)
//! to judge a run with: every number of [`crate::report`] for both sides, the checks,
//! and the datagram counts, each line stamped with the wall clock so that the two
//! computers' files can be laid side by side. It is `coop-<role>.jsonl` in the `logs`
//! folder beside the program's own (`<package>\logs`), or the file `JAXE_COOP_STATS`
//! names (`off`: none). The run before is kept as `coop-<role>.prev.jsonl`.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Where the file goes: what the environment says, else `logs` beside the folder the
/// program is in, if there is one.
pub fn path(role: &str, env: Option<&str>, exe: Option<&Path>) -> Option<PathBuf> {
    match env.map(str::trim) {
        Some(off) if ["off", "0", "no", "false"].contains(&off.to_ascii_lowercase().as_str()) => {
            None
        }
        Some(file) if !file.is_empty() => Some(PathBuf::from(file)),
        _ => {
            let logs = exe?.parent()?.parent()?.join("logs");
            logs.is_dir()
                .then(|| logs.join(format!("coop-{role}.jsonl")))
        }
    }
}

/// A string as JSON.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[derive(Debug, Default)]
pub struct Recorder {
    file: Option<BufWriter<File>>,
    pub path: Option<PathBuf>,
    pub lines: u64,
}

impl Recorder {
    /// Opens the file for this run (the one before is renamed aside). Without a place
    /// for it, or if it cannot be made, nothing is written.
    pub fn open(role: &str) -> Self {
        let env = std::env::var("JAXE_COOP_STATS").ok();
        let exe = std::env::current_exe().ok();
        let Some(path) = path(role, env.as_deref(), exe.as_deref()) else {
            return Self::default();
        };
        Self::at(path)
    }

    pub fn at(path: PathBuf) -> Self {
        // Loaded again (a live reload): the run goes on in the same file.
        let file = if crate::entry::resumed() {
            std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(&path)
        } else {
            if path.is_file() {
                let _ = std::fs::rename(&path, path.with_extension("prev.jsonl"));
            }
            File::create(&path)
        };
        match file {
            Ok(file) => Self {
                file: Some(BufWriter::new(file)),
                path: Some(path),
                lines: 0,
            },
            Err(_) => Self::default(),
        }
    }

    /// One line: `{"unix_ms":...,"kind":"<kind>",<members>}`, written through at once (a
    /// game that stops has said all it knew).
    pub fn line(&mut self, kind: &str, members: &str) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        let comma = if members.is_empty() { "" } else { "," };
        let ok = writeln!(
            file,
            "{{\"unix_ms\":{},\"kind\":{}{comma}{members}}}",
            unix_ms(),
            quote(kind)
        )
        .is_ok()
            && file.flush().is_ok();
        if ok {
            self.lines += 1;
        } else {
            self.file = None;
        }
    }

    /// A thing that happened: `{"kind":"event","what":"<what>","detail":"<detail>"}`.
    pub fn event(&mut self, what: &str, detail: &str) {
        self.line(
            "event",
            &format!("\"what\":{},\"detail\":{}", quote(what), quote(detail)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_goes_where_asked_or_beside_the_program_or_nowhere() {
        assert_eq!(path("host", Some("off"), None), None);
        assert_eq!(
            path("host", Some("C:/x/y.jsonl"), None),
            Some(PathBuf::from("C:/x/y.jsonl"))
        );
        assert_eq!(path("host", None, None), None);
        let root = std::env::temp_dir().join(format!("jaxe-coop-stats-{}", std::process::id()));
        std::fs::create_dir_all(root.join("bin")).expect("folder");
        let exe = root.join("bin").join("jaxe.exe");
        // No `logs` beside `bin`: nowhere.
        assert_eq!(path("guest", None, Some(&exe)), None);
        std::fs::create_dir_all(root.join("logs")).expect("folder");
        assert_eq!(
            path("guest", Some(" "), Some(&exe)),
            Some(root.join("logs").join("coop-guest.jsonl"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn lines_are_json_and_the_run_before_is_kept() {
        let root =
            std::env::temp_dir().join(format!("jaxe-coop-stats-lines-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("folder");
        let file = root.join("coop-host.jsonl");
        let mut first = Recorder::at(file.clone());
        first.event("connected", "to \"Kite\"\n");
        first.line("second", "\"a\":1");
        assert_eq!(first.lines, 2);
        drop(first);
        let text = std::fs::read_to_string(&file).expect("file");
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines[0].starts_with("{\"unix_ms\":")
                && lines[0].ends_with(
                    ",\"kind\":\"event\",\"what\":\"connected\",\"detail\":\"to \\\"Kite\\\"\\n\"}"
                ),
            "{}",
            lines[0]
        );
        assert!(lines[1].ends_with(",\"kind\":\"second\",\"a\":1}"));
        let mut second = Recorder::at(file.clone());
        second.line("start", "");
        drop(second);
        assert_eq!(
            std::fs::read_to_string(root.join("coop-host.prev.jsonl")).expect("kept"),
            text
        );
        assert!(
            std::fs::read_to_string(&file)
                .expect("file")
                .trim_end()
                .ends_with(",\"kind\":\"start\"}")
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
