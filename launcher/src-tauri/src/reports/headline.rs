//! What crashed: the line that names it, a signature that is the same for every player who hits it, and what is known
//! of the run it belongs to.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use regex::Regex;
use sha2::{Digest, Sha256};

use super::bundle::{Entry, name_of, run_stamp};
use super::logs::{after_units, head, tail, without_colours};
use super::pattern;
use super::private::Shield;
use crate::hardware::Hardware;

/// A session of the game a report is about: `$script:crashSession`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// `run-<stamp>.log.err`.
    pub path: Option<PathBuf>,
    pub started: Option<SystemTime>,
    /// When the next game started, whose files are not this one's.
    pub before: Option<SystemTime>,
    pub process: Option<u32>,
}

fn unix_seconds(time: SystemTime) -> i64 {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_secs()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

/// The records of `crashes.log` that can be this session's, the newest first. The file only grows, so a fresh time of
/// change does not make every record in it new. A record that the reading cut in half is left out.
fn records<'a>(text: &'a str, session: &Session, made: Option<SystemTime>) -> Vec<&'a str> {
    static RECORD: LazyLock<Regex> =
        pattern!(r"(?m)^unix time ([0-9]{1,12}), process ([0-9]{1,10})\r?$");
    let first = session
        .started
        .or(made)
        .map(unix_seconds)
        .filter(|n| *n != 0);
    let before = session.before.map(unix_seconds).filter(|n| *n != 0);
    let process = session.process.filter(|id| *id != 0).map(i64::from);
    let found: Vec<_> = RECORD.captures_iter(text).collect();
    let mut end = text.len();
    let mut matching = vec![];
    for record in found.iter().rev() {
        let start = record.get(0).map_or(end, |m| m.start());
        let entry = &text[start..end];
        end = start;
        let number = |i: usize| record[i].parse::<i64>().unwrap_or(0);
        if first.is_some_and(|first| number(1) < first)
            || before.is_some_and(|before| number(1) >= before)
            || process.is_some_and(|process| number(2) != process)
        {
            continue;
        }
        matching.push(entry);
        if first.is_none() && process.is_none() {
            break;
        }
    }
    matching
}

/// `Select-CrashHistory`: the session's records, the oldest first. `made`: when the run's log began, for a session whose
/// start nobody saw.
pub fn history(text: &str, session: &Session, made: Option<SystemTime>) -> String {
    let mut found = records(text, session, made);
    found.reverse();
    found.concat()
}

/// `Select-CrashHistory -Headline`: the line under the head of the session's newest record. A stack or something the
/// game printed must not lead to an older failure.
pub fn latest(text: &str, session: &Session, made: Option<SystemTime>) -> Option<String> {
    let newest = records(text, session, made).into_iter().next()?;
    let line = newest.split('\n').nth(1).unwrap_or_default();
    Some(line.strip_suffix('\r').unwrap_or(line).to_owned())
}

/// `Get-CrashContext`: the build and PC a run began with, from that run's own files. Never guessed from what is
/// installed now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub version: String,
    pub engine: String,
    pub profile: String,
    pub mode: String,
    pub started: String,
    pub cpu: String,
    pub gpu: String,
    pub ram_gb: u32,
    pub vram_gb: u32,
}

pub fn context(session: &Session, logs: &Path, hardware: &Hardware, shield: &Shield) -> Context {
    static PC: LazyLock<Regex> = pattern!(concat!(
        r"(?i)^([a-z0-9 .()+_@/-]{1,80}) \| \d+ threads \| ([0-9]{1,4}) GB RAM \| ([a-z0-9 .()+_@/-]{1,80}) ",
        r"(?:RDNA[0-9.]+|Other) ([0-9]{1,4}) GB$",
    ));
    static PROFILE: LazyLock<Regex> =
        pattern!(r"(?i)^(RX [679]000|RX 400/500|Other)(?: \(lighter\))? +\|");
    static ENGINE: LazyLock<Regex> = pattern!(r"(?i)^engine=.+ sha256=([a-f0-9]{64}) rxStamp=");
    static RELEASE: LazyLock<Regex> = pattern!(concat!(
        r"^release=([0-9]{4}\.[0-9]{2}\.[0-9]{2}\.[0-9]{1,6}|unknown) mode=(play|benchmark|tune|script) ",
        r"startedUtc=([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z)$",
    ));
    // A PC with two cards need not use the first in the list: only the line about the one that was chosen counts.
    static ADAPTER: LazyLock<Regex> = pattern!(concat!(
        r"(?im)^[0-9T:.-]+Z +INFO jaxe_gpu::host: host device: selected high-performance adapter ",
        r"adapter=([a-z0-9 .()+_@/-]{1,80}) vendor=0x[0-9a-f]{4} vram_mb=([0-9]{1,7})\r?$",
    ));
    let mut context = Context {
        version: "unknown".to_owned(),
        engine: String::new(),
        profile: String::new(),
        mode: String::new(),
        started: String::new(),
        cpu: hardware.cpu.clone(),
        gpu: hardware.gpu.clone(),
        ram_gb: hardware.ram_gb,
        vram_gb: hardware.vram_gb,
    };
    let Some(path) = &session.path else {
        return context;
    };
    let Some(stamp) = run_stamp(&name_of(path)).map(str::to_owned) else {
        return context;
    };
    let settings = head(&logs.join(format!("settings-{stamp}.txt")), 8192);
    let lines: Vec<&str> = settings
        .splitn(6, '\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let line = |i: usize| lines.get(i).copied().unwrap_or_default();
    let number = |text: &str| text.parse().unwrap_or(0);
    if let Some(pc) = PC.captures(line(0)) {
        context.cpu = shield.text(&pc[1]);
        context.ram_gb = number(&pc[2]);
        context.gpu = shield.text(&pc[3]);
        context.vram_gb = number(&pc[4]);
    }
    if let Some(profile) = PROFILE.captures(line(1)) {
        context.profile = profile[1].to_owned();
    }
    if let Some(engine) = ENGINE.captures(line(3)) {
        context.engine = engine[1].to_ascii_lowercase();
    }
    if let Some(release) = RELEASE.captures(line(4)) {
        context.version = release[1].to_owned();
        context.mode = release[2].to_owned();
        context.started = release[3].to_owned();
    }
    if let Some(adapter) = ADAPTER.captures(&without_colours(&head(path, 262_144))) {
        context.gpu = shield.text(&adapter[1]);
        context.vram_gb = (f64::from(number(&adapter[2])) / 1024.0).round_ties_even() as u32;
    }
    context
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headline {
    pub summary: String,
    pub signature: String,
}

const REMOVED_BY_GPU: &str = r"host GPU device removed after (?:\d+ submissions|a submission)\b";

/// `Get-CrashHeadline`. `crashes`: the title's `crashes.log`.
pub fn headline(
    session: &Session,
    context: &Context,
    crashes: Option<&Path>,
    shield: &Shield,
) -> std::io::Result<Headline> {
    static REMOVED: LazyLock<Regex> = pattern!(&format!("(?i){REMOVED_BY_GPU}"));
    static TIME: LazyLock<Regex> = pattern!(r"(?i)^\d{4}-\d\d-\d\dT\S+Z\s+\w+\s+");
    static ADDRESS: LazyLock<Regex> = pattern!("(?i)0x[0-9a-f]{9,}");
    let line = failure(session, crashes, shield)?;
    let line = without_colours(line.trim());
    let line = TIME.replace(&line, "").into_owned();
    if line.is_empty() {
        return Ok(Headline::default());
    }
    let build = format!("{}|{}", context.version, context.engine);
    let (mut summary, key) = if REMOVED.is_match(&line) {
        device_removed(&line, &build, &context.gpu)
    } else {
        let key = line.find('(').map_or(&*line, |at| line[..at].trim_end());
        let key = ADDRESS.replace_all(key, "0x#");
        let known = !context.engine.is_empty() || context.version != "unknown";
        let key = if known {
            format!("{build}|{key}")
        } else {
            key.into_owned()
        };
        (line, key)
    };
    summary.truncate(after_units(&summary, 300));
    let hash = Sha256::digest(lower_invariant(&key));
    Ok(Headline {
        summary,
        signature: hash[..8].iter().map(|b| format!("{b:02x}")).collect(),
    })
}

/// `ToLowerInvariant`: each letter by itself.
fn lower_invariant(text: &str) -> String {
    let lower = |c: char| {
        let mut one = c.to_lowercase();
        match (one.next(), one.next()) {
            (Some(l), None) => l,
            _ => c,
        }
    };
    text.chars().map(lower).collect()
}

/// The line that names the crash, from the run's log or else its record in `crashes.log`.
fn failure(session: &Session, crashes: Option<&Path>, shield: &Shield) -> std::io::Result<String> {
    // The last line of a run that ended by itself, before the earlier traces and the driver's messages.
    static TERMINAL: LazyLock<Regex> = pattern!(
        r"(?im)^jaxe: (?:host GPU failure:|unhandled exception\b|panic on thread\b)[^\r\n]*"
    );
    static ANY: LazyLock<Regex> = pattern!(concat!(
        r"(?im)^[^\r\n]*?(?:host GPU failure:|host GPU device removed (?:after|while)\b|unhandled exception|panic on thread",
        r"|panicked|host abort \(|(?:copies back: |mips: the title's branch )[^\r\n]*; stopping",
        r"|title: (?:aborts|calls terminate|passed an invalid parameter)\b)[^\r\n]*",
    ));
    let find = |pattern: &Regex, text: &str| pattern.find(text).map(|m| m.as_str().to_owned());
    let run = session.path.as_deref().and_then(Entry::at);
    if let Some(run) = &run {
        let text = tail(&run.path, 400_000, false, shield)?;
        if let Some(line) = find(&TERMINAL, &text).or_else(|| find(&ANY, &text)) {
            return Ok(line);
        }
    }
    // Without a log or a process the record could be any other start's.
    let known =
        run.is_some() || session.started.is_some() || session.process.is_some_and(|p| p != 0);
    match crashes {
        Some(crashes) if known && crashes.is_file() => {
            let text = tail(crashes, 400_000, false, shield)?;
            let line = latest(&text, session, run.map(|run| run.made)).unwrap_or_default();
            Ok(find(&ANY, &line).unwrap_or_default())
        }
        _ => Ok(String::new()),
    }
}

/// The summary and the key of a device removal. Queue lengths and counts of submissions change with every run, so what
/// is compared is the build, the card, the reason and the pipeline that stopped first.
fn device_removed(line: &str, build: &str, gpu: &str) -> (String, String) {
    static REASON: LazyLock<Regex> = pattern!(r"(?i)device removed:[^;]*?(0x887a[0-9a-f]{4})");
    static CODE: LazyLock<Regex> = pattern!("(?i)0x887a[0-9a-f]{4}");
    static STOP: LazyLock<Regex> = pattern!(r"stopped at command (\d+) of \d+ \(op (\d+)\)");
    static FAULT: LazyLock<Regex> = pattern!("(?i)page fault");
    static NO_BREADCRUMBS: LazyLock<Regex> = pattern!("(?i)no breadcrumbs");
    let first = |pattern: &Regex, text: &str, group: usize| {
        pattern
            .captures(text)
            .map_or_else(String::new, |c| c[group].to_owned())
    };
    // A failed question about the breadcrumbs can come before the reason. Its code is not the driver's.
    let prefix = line.split(';').next().unwrap_or(line);
    let mut reason = first(&REASON, line, 1);
    if reason.is_empty() {
        reason = first(&CODE, prefix, 0);
    }
    let stops: Vec<_> = STOP.captures_iter(line).collect();
    // Several lists can be in the queue before the one that was begun.
    let index = stops.iter().position(|stop| &stop[1] != "0").unwrap_or(0);
    let (mut op, mut pipeline, mut stopped, mut queued) = ("", String::new(), "", false);
    if let Some(stop) = stops.get(index) {
        let place = |stop: &regex::Captures| stop.get(0).map_or(0, |m| m.start());
        let command = stop.get(1).map_or("", |m| m.as_str());
        op = stop.get(2).map_or("", |m| m.as_str());
        stopped = stop.get(0).map_or("", |m| m.as_str());
        queued = command == "0";
        let end = stops.get(index + 1).map_or(line.len(), place);
        let commands = &line[place(stop)..end];
        const STAGE: &str = "(?:compute|mesh|vertex|pixel) [a-fA-F0-9]{16}";
        let program = format!(r"\[({STAGE}(?:, {STAGE})*)\]");
        let looked_for = if !queued {
            Some(format!(
                r"; command {command} \(op {op}\): [^;\[]*?{program}"
            ))
        } else {
            // Only one list with one pipeline leaves no doubt.
            (stops.len() == 1).then(|| format!(r#"its pipelines \{{"{program}"\}}"#))
        };
        if let Some(looked_for) = looked_for.and_then(|text| Regex::new(&text).ok()) {
            pipeline = first(&looked_for, commands, 1);
        }
    }
    let fault = FAULT.is_match(line);
    let key = format!("gpu removed|{build}|{gpu}|{reason}|{op}|{pipeline}|{fault}");
    let mut summary = prefix.to_owned();
    if !reason.is_empty() && !prefix.contains(&reason) {
        summary += &format!("; device removed: {reason}");
    }
    if fault {
        summary += "; page fault";
    }
    if !op.is_empty() {
        summary += &format!("; {stopped}");
    }
    if !pipeline.is_empty() {
        summary += &format!("{} [{pipeline}]", if queued { " queued" } else { "" });
    }
    if NO_BREADCRUMBS.is_match(line) && op.is_empty() {
        summary += "; no breadcrumbs";
    }
    (summary, key)
}
