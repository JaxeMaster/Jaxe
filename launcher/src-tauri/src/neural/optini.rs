//! `OptiScaler.ini`: single values changed, every other line left as its author wrote it.

use std::fs;
use std::io;
use std::path::Path;

use crate::pairs::Pairs;

/// The file with one character for each byte, so that text in any encoding comes back unchanged. (`jaxe.ps1` writes
/// ASCII, with a `?` for everything else.)
pub fn read(path: &Path) -> io::Result<String> {
    let bytes = fs::read(path)?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    Ok(bytes.iter().map(|b| *b as char).collect())
}

/// The bytes of a text from `read`, with lines ending as Windows ends them.
pub fn bytes(lines: &[String]) -> Vec<u8> {
    lines
        .iter()
        .flat_map(|line| line.chars().chain("\r\n".chars()))
        .map(|c| u8::try_from(c).unwrap_or(b'?'))
        .collect()
}

/// Values by section and key, both without regard to case.
#[derive(Default)]
pub struct Changes(Vec<(&'static str, Pairs)>);

impl Changes {
    /// Replaces what was set for the section.
    pub fn section(&mut self, name: &'static str, values: &[(&str, &str)]) {
        self.0.retain(|(n, _)| *n != name);
        self.0.push((name, values.iter().copied().collect()));
    }

    pub fn set(&mut self, name: &'static str, key: &str, value: &str) {
        match self.0.iter_mut().find(|(n, _)| *n == name) {
            Some((_, values)) => values.set(key, value),
            None => self.section(name, &[(key, value)]),
        }
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        let (_, values) = self
            .0
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(section))?;
        values.get(key)
    }
}

/// How the two builds of OptiScaler write their file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// `Key=value`, as in `optiscaler\OptiScaler.ini`. Sections with other than letters and digits are not seen.
    Tight,
    /// `Key = value`, as in `amdnr\OptiScaler.ini`.
    Spaced,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `^\[(\w+)\]`, or `^\[([^\]]+)\]` for `Form::Spaced`.
pub fn header(line: &str, form: Form) -> Option<&str> {
    let (name, _) = line.strip_prefix('[')?.split_once(']')?;
    let fits = !name.is_empty() && (form == Form::Spaced || name.chars().all(is_word));
    fits.then_some(name)
}

/// `^(\w+)\s*=\s*(.*)$`: the key, whether spaces follow it, and the value.
pub fn entry(line: &str) -> Option<(&str, bool, &str)> {
    let end = line.find(|c| !is_word(c)).filter(|end| *end > 0)?;
    let (key, rest) = line.split_at(end);
    let value = rest.trim_start().strip_prefix('=')?;
    Some((key, !rest.starts_with('='), value.trim()))
}

/// The lines of `text` with `changes` put in. Keys that are not there stay away: OptiScaler has its defaults.
pub fn rewrite(text: &str, changes: &Changes, form: Form) -> Vec<String> {
    if text.is_empty() {
        return vec![];
    }
    let mut section = "";
    let lines = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l));
    lines
        .map(|line| {
            if let Some(name) = header(line, form) {
                section = name;
            } else if let Some((key, spaced, _)) = entry(line)
                && (form == Form::Spaced || !spaced)
                && let Some(value) = changes.get(section, key)
            {
                return match form {
                    Form::Tight => format!("{key}={value}"),
                    Form::Spaced => format!("{key} = {value}"),
                };
            }
            line.to_owned()
        })
        .collect()
}
