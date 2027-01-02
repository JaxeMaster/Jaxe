//! The zip with the newest logs and settings: whole and local for the player's desktop, or the ends of the logs, made
//! safe, to send. The names in it must fit what the report relay takes (`ZIP_ENTRY_NAME` in
//! tools/report-relay/src/worker.js): one other name and it refuses the whole upload.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use chrono::{Datelike, Timelike};
use regex::Regex;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::headline::{Session, history};
use super::logs::{copy, tail, without_colours};
use super::pattern;
use super::private::Shield;
use super::timeline::Timeline;
use crate::files::{TempDir, stamp};
use crate::settings::Settings;
use crate::transfer;

/// A file as the report chooses it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub changed: SystemTime,
    /// When it was made, or changed last where that is not known.
    pub made: SystemTime,
    pub length: u64,
}

pub fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl Entry {
    /// `Get-Item`, for files only.
    pub fn at(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
        let changed = meta.modified().ok()?;
        Some(Self {
            path: path.to_owned(),
            name: name_of(path),
            changed,
            made: meta.created().unwrap_or(changed),
            length: meta.len(),
        })
    }
}

/// The files of a folder whose names fit, the newest first.
pub fn newest(folder: &Path, fits: impl Fn(&str) -> bool) -> Vec<Entry> {
    let mut found: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| fits(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| Entry::at(&entry.path()))
        .collect();
    found.sort_by_cached_key(|entry| Reverse((entry.changed, entry.name.to_lowercase())));
    found
}

fn is_like(name: &str, start: &str, end: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.len() >= start.len() + end.len() && name.starts_with(start) && name.ends_with(end)
}

/// `run-*.log.err`.
pub fn is_run(name: &str) -> bool {
    is_like(name, "run-", ".log.err")
}

/// `*.crash.log`, the game's own report.
pub fn is_title_crash(name: &str) -> bool {
    is_like(name, "", ".crash.log")
}

/// The time in the name of a run's log, `run-<stamp>.log.err`.
pub fn run_stamp(name: &str) -> Option<&str> {
    static RUN: LazyLock<Regex> = pattern!(r"(?i)^run-([0-9]{8}-[0-9]{6})\.log\.err$");
    Some(RUN.captures(name)?.get(1)?.as_str())
}

/// The names of what one start wrote.
fn names_of_run(stamp: &str) -> [String; 3] {
    [
        format!("run-{stamp}.log.err"),
        format!("run-{stamp}.log"),
        format!("settings-{stamp}.txt"),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// For the player's own desktop: everything.
    Whole,
    /// `-Compact`: the ends of the logs, this many characters of each, for the player to share.
    Share(usize),
    /// For the relay.
    Send(usize),
}

pub struct Bundle<'a> {
    pub logs: PathBuf,
    /// The active save profile's folder of this title, when the title is known.
    pub title: Option<PathBuf>,
    pub settings: &'a Settings,
    pub shield: Shield,
    /// Where the zip is made.
    pub temp: PathBuf,
}

/// What goes in, before anything is read.
#[derive(Debug, Default, PartialEq, Eq)]
struct Choice {
    /// Byte for byte.
    captures: Vec<Entry>,
    files: Vec<Entry>,
    /// The records of this session, in place of the whole `crashes.log`.
    records: Option<String>,
    /// `launcher-<stamp>.jaxe.ini` is there, so the settings of now need not go in.
    snapshot: bool,
}

/// A finished zip in the temporary folder. Gone when dropped, unless it was moved.
#[derive(Debug)]
pub struct Zip(pub PathBuf);

impl Drop for Zip {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Bundle<'_> {
    /// `New-LogBundle`. `None` when there is nothing to put in.
    pub fn make(
        &self,
        size: Size,
        session: Option<&Session>,
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<Option<Zip>> {
        let Some(choice) = self.choose(size, session)? else {
            return Ok(None);
        };
        fs::create_dir_all(&self.temp)?;
        let mut number = [0; 4];
        super::random(&mut number)?;
        let number = u32::from_le_bytes(number) >> 1;
        let zip = Zip(self
            .temp
            .join(format!("jaxe-logs-{}-{number}.zip", stamp())));
        let file = File::create_new(&zip.0)?;
        self.fill(file, &choice, size, session, stopped)?;
        Ok(Some(zip))
    }

    fn choose(&self, size: Size, session: Option<&Session>) -> io::Result<Option<Choice>> {
        let logs = &self.logs;
        let mut choice = Choice::default();
        let run = match (session, size) {
            (Some(session), _) => {
                let run = session.path.as_deref().and_then(Entry::at);
                if let Some(run) = &run
                    && let Some(stamp) = run_stamp(&run.name)
                {
                    choice.files = self.run_files(run, stamp, matches!(size, Size::Share(_)));
                }
                run
            }
            (None, Size::Share(_)) => {
                // The latest two runs with their settings, even if measurements are newer.
                for run in newest(logs, |name| run_stamp(name).is_some())
                    .iter()
                    .take(2)
                {
                    let stamp = run_stamp(&run.name).unwrap_or_default();
                    choice.files.extend(self.run_files(run, stamp, true));
                }
                None
            }
            (None, Size::Send(_)) => {
                choice.files = self.newest_to_send();
                None
            }
            (None, Size::Whole) => {
                let (files, run) = self.newest_whole();
                choice.files = files;
                run
            }
        };
        if size == Size::Whole
            && let Some(run) = &run
        {
            choice.captures = self.captures(&run.name);
        }
        self.add_title(&mut choice, size, session, run.as_ref())?;
        if session.is_none() && !matches!(size, Size::Send(_)) {
            choice.files.extend(self.last_compile());
        }
        let has_log = |files: &[Entry]| {
            files.iter().any(|f| {
                let name = f.name.to_ascii_lowercase();
                name.ends_with(".err") || name.ends_with(".log")
            })
        };
        if (choice.files.is_empty() && session.is_none())
            || (matches!(size, Size::Share(_)) && !has_log(&choice.files))
        {
            return Ok(None);
        }
        if size == Size::Whole {
            self.add_snapshots(&mut choice);
        }
        if !matches!(size, Size::Send(_)) {
            choice
                .files
                .extend(Entry::at(&logs.join("launcher").join("crash-prompt.log")));
        }
        // One name cannot be in a zip twice.
        let mut names = HashSet::new();
        choice.files.retain(|f| names.insert(f.name.to_lowercase()));
        Ok((!choice.files.is_empty()).then_some(choice))
    }

    fn snapshot(&self, stamp: &str) -> Option<Entry> {
        let name = format!("launcher-{stamp}.jaxe.ini");
        Entry::at(&self.logs.join("launcher").join(name))
    }

    /// A run's own files, the log first.
    fn run_files(&self, run: &Entry, stamp: &str, snapshot: bool) -> Vec<Entry> {
        let [_, output, settings] = names_of_run(stamp);
        let mut files = vec![run.clone()];
        files.extend(Entry::at(&self.logs.join(output)));
        files.extend(Entry::at(&self.logs.join(settings)));
        files.extend(snapshot.then(|| self.snapshot(stamp)).flatten());
        files
    }

    /// The six newest that the relay takes. The newest run stays among them even when measurements are newer.
    fn newest_to_send(&self) -> Vec<Entry> {
        let recent = newest(&self.logs, fits_relay);
        let run = recent.iter().find(|entry| is_run(&entry.name));
        let (Some(run), true) = (run, recent.len() > 6) else {
            return recent.into_iter().take(6).collect();
        };
        let names = match run_stamp(&run.name) {
            Some(stamp) => names_of_run(stamp).to_vec(),
            None => vec![run.name.clone()],
        };
        let (mut files, others): (Vec<_>, Vec<_>) = recent
            .into_iter()
            .partition(|entry| is_among(&names, &entry.name));
        let room = 6 - files.len();
        files.extend(others.into_iter().take(room));
        files
    }

    /// The six newest, and what of the newest run is not among them. Captures come by themselves.
    fn newest_whole(&self) -> (Vec<Entry>, Option<Entry>) {
        static CAPTURE: LazyLock<Regex> =
            pattern!(r"(?i)^(?:cull-.*\.(?:bin|inputs)|journal-.*\.bin)$");
        let recent = newest(&self.logs, |name| !CAPTURE.is_match(name));
        let of_run = |entry: &&Entry| run_stamp(&entry.name).is_some();
        let Some(run) = recent.iter().find(of_run).cloned() else {
            // Older versions stamped their logs in another way.
            let run = recent.iter().find(|entry| is_run(&entry.name)).cloned();
            return (recent.into_iter().take(6).collect(), run);
        };
        let names = names_of_run(run_stamp(&run.name).unwrap_or_default());
        let mut place = 0..;
        let files = recent
            .into_iter()
            .filter(|entry| place.next().is_some_and(|i| i < 6) || is_among(&names, &entry.name));
        (files.collect(), Some(run))
    }

    fn captures(&self, run: &str) -> Vec<Entry> {
        let Some(stamp) = is_run(run).then(|| &run[4..run.len() - 8]) else {
            return vec![];
        };
        let names = [
            format!("cull-{stamp}.bin"),
            format!("cull-{stamp}.inputs"),
            format!("journal-{stamp}.bin"),
        ];
        names
            .iter()
            .filter_map(|name| Entry::at(&self.logs.join(name)))
            .collect()
    }

    /// The game's own crash reports, jaxe's record of crashes and the game's settings. For a session only what was
    /// written in it.
    fn add_title(
        &self,
        choice: &mut Choice,
        size: Size,
        session: Option<&Session>,
        run: Option<&Entry>,
    ) -> io::Result<()> {
        let Some(title) = &self.title else {
            return Ok(());
        };
        let since = session.and_then(|s| s.started.or(run.map(|run| run.made)));
        // Some drives keep times only to two seconds.
        let since = since.and_then(|at| at.checked_sub(Duration::from_secs(2)));
        let in_session = |entry: &Entry| {
            session.is_none_or(|s| {
                s.before.is_none_or(|before| entry.changed < before)
                    && since.is_none_or(|since| entry.changed >= since)
            })
        };
        let named = |name: &str| is_title_crash(name) && (size == Size::Whole || fits_relay(name));
        let crashes = newest(&title.join("temp"), named)
            .into_iter()
            .filter(in_session)
            .take(3);
        choice.files.extend(crashes);
        for name in ["crashes.log", "settings.ini"] {
            choice
                .files
                .extend(Entry::at(&title.join(name)).filter(in_session));
        }
        if let (Some(session), Size::Send(limit)) = (session, size)
            && let Some(at) = choice.files.iter().position(|f| f.name == "crashes.log")
        {
            let text = tail(&choice.files[at].path, limit, false, &self.shield)?;
            let records = history(&text, session, run.map(|run| run.made));
            if records.is_empty() {
                choice.files.remove(at);
            } else {
                choice.records = Some(records);
            }
        }
        Ok(())
    }

    /// The last finished shader compile, for a report the player makes by hand.
    fn last_compile(&self) -> Vec<Entry> {
        static RESULT: LazyLock<Regex> =
            pattern!(r"(?i)^precompile-[0-9]{8}-[0-9]{6}-[0-9]{3}\.txt$");
        let folder = self.logs.join("compile");
        let results = newest(&folder, |name| RESULT.is_match(name));
        let Some(result) = results
            .into_iter()
            .max_by_key(|entry| entry.name.to_lowercase())
        else {
            return vec![];
        };
        let stem = result.name[..result.name.len() - 4].to_owned();
        let mut files = vec![result];
        for end in ["log", "err"] {
            files.extend(Entry::at(&folder.join(format!("{stem}.{end}"))));
        }
        files
    }

    /// The launcher's settings of every run that is in the zip.
    fn add_snapshots(&self, choice: &mut Choice) {
        static STAMP: LazyLock<Regex> =
            pattern!(r"(?i)^(?:run|settings)-([0-9]{8}-[0-9]{6})\.(?:log(?:\.err)?|txt)$");
        let mut stamps: Vec<_> = choice
            .files
            .iter()
            .filter_map(|f| Some(STAMP.captures(&f.name)?[1].to_owned()))
            .collect();
        stamps.sort();
        stamps.dedup();
        let found: Vec<_> = stamps
            .iter()
            .filter_map(|stamp| self.snapshot(stamp))
            .collect();
        choice.snapshot = !found.is_empty();
        choice.files.extend(found);
    }

    fn fill(
        &self,
        file: File,
        choice: &Choice,
        size: Size,
        session: Option<&Session>,
        stopped: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        // `Optimize-ReportZip` packs the zip a second time with Windows' tar for the smallest size, which PowerShell 5.1
        // cannot make by itself. Here it is made that way at once.
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(9))
            .last_modified_time(now());
        let mut zip = ZipWriter::new(file);
        // The extra fields for more than 4 GB only where they can be needed.
        let begin = |zip: &mut ZipWriter<File>, name: &str, length: u64| {
            zip.start_file(name, options.large_file(length > 2 << 30))
                .map_err(io::Error::other)
        };
        for capture in &choice.captures {
            begin(&mut zip, &capture.name, capture.length)?;
            copy_bytes(&capture.path, &mut zip, stopped)?;
        }
        let mut indexed: Vec<&Entry> = choice
            .files
            .iter()
            .filter(|f| run_stamp(&f.name).is_some())
            .collect();
        indexed.sort_by_cached_key(|f| Reverse((f.changed, f.name.to_lowercase())));
        indexed.truncate(2);
        for entry in &choice.files {
            if stopped() {
                return Err(io::Error::other("stopped"));
            }
            let mut timeline = indexed.contains(&entry).then(Timeline::default);
            begin(&mut zip, &entry.name, entry.length)?;
            match size {
                Size::Whole => copy(
                    &entry.path,
                    &mut zip,
                    timeline.as_mut(),
                    &self.shield,
                    stopped,
                )?,
                Size::Share(limit) | Size::Send(limit) => {
                    let text = self.excerpt(choice, entry, size, limit)?;
                    if let Some(timeline) = &mut timeline {
                        timeline.add(&text);
                    }
                    zip.write_all(text.as_bytes())?;
                }
            }
            let text = timeline.and_then(|t| t.text(&entry.name, size != Size::Whole));
            let name = format!(
                "timeline-{}.txt",
                run_stamp(&entry.name).unwrap_or_default()
            );
            if let Some(text) = text
                && !choice
                    .files
                    .iter()
                    .any(|f| f.name.eq_ignore_ascii_case(&name))
            {
                begin(&mut zip, &name, 0)?;
                zip.write_all(text.as_bytes())?;
            }
        }
        if size == Size::Whole && !choice.snapshot && session.is_none() {
            begin(&mut zip, "current.jaxe.ini", 0)?;
            zip.write_all(self.settings_now()?.as_bytes())?;
        }
        zip.finish().map_err(io::Error::other)?.sync_all()
    }

    fn excerpt(
        &self,
        choice: &Choice,
        entry: &Entry,
        size: Size,
        limit: usize,
    ) -> io::Result<String> {
        if let Some(records) = choice
            .records
            .as_ref()
            .filter(|_| entry.name == "crashes.log")
        {
            return Ok(records.clone());
        }
        let share = matches!(size, Size::Share(_));
        let hardware = share && run_stamp(&entry.name).is_some();
        let text = tail(&entry.path, limit, hardware, &self.shield)?;
        Ok(if share { without_colours(&text) } else { text })
    }

    /// The settings that may be shared, as *Export Settings* writes them. Never `jaxe.ini` itself: it has the tester's
    /// key, paths and Advanced switches.
    fn settings_now(&self) -> io::Result<String> {
        let folder = TempDir::inside(&self.temp, "settings")?;
        let file = folder.path().join("current.jaxe.ini");
        transfer::write_settings(self.settings, &file)?;
        let text = match fs::read_to_string(&file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            text => text?,
        };
        Ok(text.trim_start_matches('\u{feff}').to_owned())
    }
}

fn fits_relay(name: &str) -> bool {
    static NAME: LazyLock<Regex> = pattern!(r"^[A-Za-z0-9_ .()+-]{1,120}\.(?i:log|err|txt|ini)$");
    NAME.is_match(name)
}

fn is_among(names: &[String], name: &str) -> bool {
    names.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// Now in local time, as other programs write it into a zip.
fn now() -> zip::DateTime {
    let now = chrono::Local::now();
    let part = |n: u32| u8::try_from(n).unwrap_or_default();
    zip::DateTime::from_date_and_time(
        u16::try_from(now.year()).unwrap_or_default(),
        part(now.month()),
        part(now.day()),
        part(now.hour()),
        part(now.minute()),
        part(now.second()),
    )
    .unwrap_or_default()
}

fn copy_bytes(from: &Path, to: &mut dyn Write, stopped: &dyn Fn() -> bool) -> io::Result<()> {
    let mut file = File::open(from)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        if stopped() {
            return Err(io::Error::other("stopped"));
        }
        match io::Read::read(&mut file, &mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => to.write_all(&buffer[..n])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}
