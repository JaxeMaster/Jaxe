//! `logs\launcher\play-history.csv`: the last 20 starts and how they ended, `Write-PlayHistory`. Never Advanced
//! variables or paths.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::files;
use crate::ini;
use crate::install::Install;
use crate::launch::Plan;
use crate::pairs::Pairs;

use super::linked::one_of;
use super::recovery::Recovery;

const COLUMNS: [&str; 11] = [
    "Run",
    "State",
    "ExitCode",
    "LastBoot",
    "BootMs",
    "FrameRate",
    "Upscaler",
    "FrameGen",
    "LastFps",
    "Ge100ms",
    "Ge500ms",
];
const KEPT: usize = 20;
/// The reports about the device and the shaders can take more than 200 KiB before the first scene.
const HEAD: u64 = 524_288;
const TAIL: u64 = 65_536;

fn path(install: &Install) -> PathBuf {
    install.logs().join("launcher").join("play-history.csv")
}

/// The time in the name of a run's log, which stands for the run.
fn stamp(log: &Path) -> Option<&str> {
    let stamp = log
        .file_name()?
        .to_str()?
        .strip_prefix("run-")?
        .strip_suffix(".log.err")?;
    let (day, time) = stamp.split_once('-')?;
    let digits =
        |text: &str, count| text.len() == count && text.bytes().all(|b| b.is_ascii_digit());
    (digits(day, 8) && digits(time, 6)).then_some(stamp)
}

/// A start: `state` is `started` or `failed`. History is never in the way of the game, so nothing is said when it
/// cannot be written.
pub fn began(install: &Install, log: &Path, state: &str, plan: &Plan) {
    let Some(stamp) = stamp(log) else { return };
    let _ = (|| {
        let mut rows = vec![row(stamp, state, plan)];
        let before = read(&path(install))?;
        rows.extend(
            before
                .into_iter()
                .filter(|row| row.text("Run") != stamp)
                .take(KEPT - 1),
        );
        write(&path(install), &rows)
    })();
}

/// A run that ended. Its log also says whether its settings work, for `recovery`.
pub fn ended(install: &Install, log: &Path, code: Option<i32>, recovery: Option<Recovery>) {
    let Some(stamp) = stamp(log) else { return };
    let _ = (|| {
        let mut rows = read(&path(install))?;
        let Some(row) = rows.iter_mut().find(|row| row.text("Run") == stamp) else {
            return Ok(());
        };
        row.set("State", "exited");
        if let Some(code) = code {
            row.set("ExitCode", code);
        }
        if let Some(text) = read_log(log)? {
            for (names, values) in facts(&text) {
                for (name, value) in names.iter().zip(values) {
                    row.set(name, value);
                }
            }
            if let Some(recovery) = recovery {
                recovery.complete(&text, code);
            }
        }
        write(&path(install), &rows)
    })();
}

fn row(stamp: &str, state: &str, plan: &Plan) -> Pairs {
    let digit = |text: &str| matches!(text.as_bytes(), [b'2'..=b'9']);
    let rate = plan.game.text("frame_rate");
    let (upscaler, xess) = (
        plan.env.text("JAXE_UPSCALER"),
        plan.env.text("JAXE_XESS_FG"),
    );
    let generator = plan.env.text("JAXE_FRAME_GENERATOR");
    let count = plan.env.text("JAXE_FRAME_GENERATION");
    let mut row: Pairs = COLUMNS.iter().map(|name| (*name, "")).collect();
    row.set("Run", stamp);
    row.set("State", state);
    if (1..=4).contains(&rate.len()) && rate.bytes().all(|b| b.is_ascii_digit()) {
        row.set("FrameRate", rate);
    }
    if one_of(upscaler, &["fsr", "xess", "off", "dlss"]) {
        row.set("Upscaler", upscaler);
    }
    let frames = if digit(xess) {
        format!("xess-{xess}x")
    } else if one_of(generator, &["fsr", "dlss"])
        && count.strip_suffix(['x', 'X']).is_some_and(digit)
    {
        format!("{generator}-{count}")
    } else {
        "off".to_owned()
    };
    row.set("FrameGen", frames);
    row
}

/// The start and the end of a log, without colours. `None` when there is none.
fn read_log(log: &Path) -> io::Result<Option<String>> {
    static COLOURS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("\x1b\\[[0-9;]*m").expect("a valid pattern"));
    let mut file = match File::open(log) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut head = vec![];
    file.by_ref().take(HEAD).read_to_end(&mut head)?;
    let mut tail = vec![];
    let size = file.metadata()?.len();
    if size > HEAD {
        head.truncate(
            head.iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |at| at + 1),
        );
        file.seek(SeekFrom::Start(size - TAIL))?;
        file.take(TAIL).read_to_end(&mut tail)?;
    }
    head.push(b'\n');
    head.extend(tail);
    let text = String::from_utf8_lossy(&head);
    Ok(Some(COLOURS.replace_all(&text, "").into_owned()))
}

/// The last word of a log on how far the start came, how often it stuttered and how fast it was.
fn facts(log: &str) -> impl Iterator<Item = (&'static [&'static str], Vec<String>)> {
    static PATTERNS: LazyLock<[(&[&str], Regex); 3]> = LazyLock::new(|| {
        let pattern = |text| Regex::new(text).expect("a valid pattern");
        [
            (
                &["LastBoot", "BootMs"],
                pattern(
                    r"jaxe_gpu::session: boot stage=(start|prepared|mapped|device|title|first_present|first_scene) elapsed_ms=([0-9]+)",
                ),
            ),
            (
                &["Ge100ms", "Ge500ms"],
                pattern(r"jaxe_gpu::host: hitch totals ge100_ms=([0-9]+) ge500_ms=([0-9]+)"),
            ),
            (
                &["LastFps"],
                pattern(r"jaxe_gpu::host: ([0-9]+\.[0-9]+) fps,"),
            ),
        ]
    });
    PATTERNS.iter().filter_map(|(names, pattern)| {
        let last = pattern.captures_iter(log).last()?;
        let values = last.iter().skip(1).flatten().map(|m| m.as_str().to_owned());
        Some((*names, values.collect()))
    })
}

/// `Import-Csv`. A line without a value for a column has "" there.
fn read(path: &Path) -> io::Result<Vec<Pairs>> {
    let text = match fs::read(path) {
        Ok(bytes) => ini::decode_text(&bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let mut lines = split(&text).into_iter();
    let Some(names) = lines.next() else {
        return Ok(vec![]);
    };
    let row = |values: Vec<String>| {
        let mut row: Pairs = names.iter().map(|name| (name.as_str(), "")).collect();
        for (name, value) in names.iter().zip(values) {
            row.set(name, value);
        }
        row
    };
    Ok(lines.map(row).collect())
}

fn split(text: &str) -> Vec<Vec<String>> {
    let mut lines = vec![];
    let mut line = vec![];
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                value.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => line.push(std::mem::take(&mut value)),
            '\r' | '\n' if !quoted => {
                if !line.is_empty() || !value.is_empty() {
                    line.push(std::mem::take(&mut value));
                    lines.push(std::mem::take(&mut line));
                }
            }
            c => value.push(c),
        }
    }
    if !line.is_empty() || !value.is_empty() {
        line.push(value);
        lines.push(line);
    }
    lines
}

/// `Export-Csv -Encoding UTF8`, with the columns of the first row.
fn write(path: &Path, rows: &[Pairs]) -> io::Result<()> {
    let Some(first) = rows.first() else {
        return Ok(());
    };
    let names: Vec<_> = first.iter().map(|(name, _)| name).collect();
    let line = |values: Vec<&str>| {
        let quoted = |value: &&str| format!("\"{}\"", value.replace('"', "\"\""));
        values.iter().map(quoted).collect::<Vec<_>>().join(",") + "\r\n"
    };
    let mut text = "\u{feff}".to_owned() + &line(names.clone());
    for row in rows {
        text += &line(names.iter().map(|name| row.text(name)).collect());
    }
    files::write_whole(path, text.as_bytes())
}
