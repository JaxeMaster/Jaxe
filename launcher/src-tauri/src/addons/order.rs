//! `mods\order.ini`: which mods the engine loads, in which order, and what each one needs first.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{LazyLock, Mutex, PoisonError};

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};

use super::base::Base;
use crate::actions::Refusal;
use crate::files::write_whole;
use crate::text;
use crate::ui::Done;

/// The longest list of names accepted for one mod.
const LONGEST: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Rule {
    pub name: String,
    pub on: bool,
    /// The names of mods that load before it, with commas, as the player typed them.
    pub needs: String,
}

static LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*([^=,\\/]+\.(?:dll|asi))\s*=\s*(on|off)\s*(?:,(.*))?$")
        .expect("a fixed pattern")
});

/// The parts of a line that is a rule: a remark can look like one that is turned off.
fn rule_in(line: &str) -> Option<Captures<'_>> {
    let remark = line.trim_start().starts_with(['#', ';']);
    LINE.captures(line).filter(|_| !remark)
}

fn bytes(base: &Base) -> io::Result<Vec<u8>> {
    match fs::read(base.mods().join("order.ini")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        text => text,
    }
}

fn read(base: &Base) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&bytes(base)?).into_owned())
}

/// The file as the engine reads it: only as UTF-8. Writing back what `read` makes of another one would spoil it.
fn read_whole(base: &Base) -> Done<String> {
    let text = String::from_utf8(bytes(base)?);
    text.map_err(|_| text!("addons.own.notUtf8", r"mods\order.ini").into())
}

/// Whether the engine loads no mod at all because of the file. A rule it cannot use only keeps its own mod out.
pub fn stops_all(base: &Base) -> bool {
    let Ok(text) = read_whole(base) else {
        return true;
    };
    let mut lines = text.trim_start_matches('\u{feff}').lines().map(str::trim);
    lines.any(|line| !line.is_empty() && !line.starts_with(['#', ';']) && !line.contains('='))
}

/// `Get-ModRules`: the rules of the file in their order, then the mods in the folders that have none yet.
fn rules(base: &Base) -> Done<Vec<Rule>> {
    let mut rules: Vec<Rule> = vec![];
    let known = |rules: &[Rule], name: &str| {
        let name = name.to_lowercase();
        rules.iter().any(|r| r.name.to_lowercase() == name)
    };
    for line in read(base)?
        .trim_start_matches('\u{feff}')
        .split(['\r', '\n'])
    {
        if line.trim().is_empty() || line.trim_start().starts_with(['#', ';']) {
            continue;
        }
        let rule = rule_in(line).filter(|c| !known(&rules, &c[1]));
        let Some(rule) = rule else {
            return Err(text!("addons.orderInvalid", r"mods\order.ini", line.trim()).into());
        };
        rules.push(Rule {
            name: rule[1].to_owned(),
            on: rule[2].eq_ignore_ascii_case("on"),
            needs: rule.get(3).map_or("", |m| m.as_str()).to_owned(),
        });
    }
    for dir in base.mod_folders() {
        for name in loaded_from(&dir)? {
            if name.contains(['=', ',']) || name.starts_with(['#', ';']) {
                return Err(text!("addons.orderName", &name).into());
            }
            if !known(&rules, &name) {
                rules.push(Rule {
                    name,
                    on: true,
                    needs: String::new(),
                });
            }
        }
    }
    Ok(rules)
}

/// The mods the engine itself loads from a folder: a ViceHook.dll there loads the .asi files.
fn loaded_from(dir: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        entries => entries?,
    };
    let hosted = dir.join("ViceHook.dll").is_file();
    let mut names = vec![];
    for entry in entries {
        let path = entry?.path();
        let ends = |ending| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ending))
        };
        if path.is_file()
            && (ends("dll") || ends("asi") && !hosted)
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
        {
            names.push(name.to_owned());
        }
    }
    names.sort_by_key(|name| name.to_lowercase());
    Ok(names)
}

/// Whether the file has a rule that turns this mod off. Not when the file cannot be read: then nothing is known.
pub fn is_off(base: &Base, name: &str) -> bool {
    let rules = rules(base).unwrap_or_default();
    let name = name.to_lowercase();
    rules.iter().any(|r| !r.on && r.name.to_lowercase() == name)
}

/// The rules in the order the engine goes by: without one, a mod comes in the order of the folders and of the letters'
/// numbers in them, capitals first.
pub fn effective(base: &Base) -> Done<Vec<Rule>> {
    let text = read_whole(base)?;
    let mut rules = rules(base)?;
    let listed = text.trim_start_matches('\u{feff}').split(['\r', '\n']);
    let listed = listed.filter(|line| rule_in(line).is_some()).count();
    let mut loose = rules.split_off(listed.min(rules.len()));
    let place = loaded(base);
    loose.sort_by_key(|rule| place.iter().position(|name| *name == rule.name));
    rules.append(&mut loose);
    Ok(rules)
}

/// The names of the files the engine finds, in its order.
pub fn loaded(base: &Base) -> Vec<String> {
    let mut all = vec![];
    for dir in base.mod_folders() {
        let mut names = loaded_from(&dir).unwrap_or_default();
        names.sort();
        all.extend(names);
    }
    all
}

/// What keeps a mod that is on out of the game: the first mod it needs that does not load. The engine loads those first
/// and leaves a circle out.
pub fn missing(rules: &[Rule], loaded: &[String], name: &str) -> Option<String> {
    let there: Vec<_> = loaded.iter().map(|name| name.to_lowercase()).collect();
    let find = |name: &str| {
        let name = name.trim().to_lowercase();
        let mut rules = rules.iter().filter(|_| there.contains(&name));
        rules.find(|rule| rule.on && rule.name.to_lowercase() == name)
    };
    first_missing(&find, find(name)?, &mut vec![])
}

fn first_missing<'a>(
    find: &impl Fn(&str) -> Option<&'a Rule>,
    rule: &'a Rule,
    above: &mut Vec<&'a str>,
) -> Option<String> {
    above.push(&rule.name);
    let needs = rule.needs.split(',').map(str::trim);
    let mut needs = needs.filter(|need| !need.is_empty());
    let out = needs.find(|need| match find(need) {
        Some(rule) if !above.contains(&rule.name.as_str()) => {
            first_missing(find, rule, above).is_some()
        }
        _ => true,
    });
    above.pop();
    out.map(str::to_owned)
}

/// One launcher window changes the file in one place after the other.
static CHANGE: Mutex<()> = Mutex::new(());

/// Turns one mod on or off and leaves the rest of the file as it is, with the player's remarks. Mods without a rule get
/// one at the end when this one has none: the order in which they load stays the same.
pub fn switch(base: &Base, name: &str, on: bool) -> Done {
    let _turn = CHANGE.lock().unwrap_or_else(PoisonError::into_inner);
    let rules = effective(base)?;
    let text = read_whole(base)?;
    let key = name.to_lowercase();
    let state = if on { "on" } else { "off" };
    let mut out = String::new();
    let mut listed = 0;
    let mut done = false;
    for line in text.split_inclusive(['\r', '\n']) {
        let own = line.trim_end_matches(['\r', '\n']);
        let own = own.trim_start_matches('\u{feff}');
        let Some(rule) = rule_in(own) else {
            out.push_str(line);
            continue;
        };
        listed += 1;
        if rule[1].to_lowercase() != key {
            out.push_str(line);
            continue;
        }
        done = true;
        let place = rule.get(2).expect("a rule has a state").range();
        let before = line.len() - line.trim_start_matches('\u{feff}').len();
        out.push_str(&line[..before + place.start]);
        out.push_str(state);
        out.push_str(&line[before + place.end..]);
    }
    if !done {
        let end = if text.contains('\n') && !text.contains("\r\n") {
            "\n"
        } else {
            "\r\n"
        };
        if !out.is_empty() && !out.ends_with(['\r', '\n']) {
            out.push_str(end);
        }
        let loose = rules.get(listed..).unwrap_or_default();
        if !loose.iter().any(|rule| rule.name.to_lowercase() == key) {
            return Err(text!("addons.own.gone").into());
        }
        for rule in loose {
            let on = if rule.name.to_lowercase() == key {
                on
            } else {
                true
            };
            let state = if on { "on" } else { "off" };
            out += &format!("{}={state}{end}", rule.name);
        }
    }
    write_whole(&base.mods().join("order.ini"), out.as_bytes())?;
    Ok(())
}

/// Opens the dialog: the rules, whose places in this list name them from now on.
pub fn list(base: &Base) -> Done<Vec<Rule>> {
    let rules = rules(base)?;
    base.session().order = rules.iter().map(|r| r.name.clone()).collect();
    Ok(rules)
}

/// One mod of the dialog, in its new place.
#[derive(Deserialize)]
pub struct Pick {
    /// Its place in the list that was opened.
    id: usize,
    on: bool,
    needs: String,
}

/// The dialog's OK. Every mod of the list must be there once.
pub fn save(base: &Base, picks: &[Pick]) -> Result<(), Refusal> {
    let names = base.session().order.clone();
    let ids: BTreeSet<_> = picks.iter().map(|p| p.id).collect();
    if picks.is_empty() || picks.len() != names.len() || !ids.into_iter().eq(0..names.len()) {
        return Err(Refusal::Unknown);
    }
    let line = |pick: &Pick| {
        let needs = pick.needs.trim();
        if needs.chars().count() > LONGEST || needs.chars().any(char::is_control) {
            return Err(Refusal::Unknown);
        }
        let (name, state) = (&names[pick.id], if pick.on { "on" } else { "off" });
        let comma = if needs.is_empty() { "" } else { "," };
        Ok(format!("{name}={state}{comma}{needs}"))
    };
    let lines: Vec<_> = picks.iter().map(line).collect::<Result<_, _>>()?;
    let _turn = CHANGE.lock().unwrap_or_else(PoisonError::into_inner);
    write_whole(
        &base.mods().join("order.ini"),
        lines.join("\r\n").as_bytes(),
    )?;
    Ok(())
}
