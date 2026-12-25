//! `mods\order.ini`: which mods the engine loads, in which order, and what each one needs first.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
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

/// `Get-ModRules`: the rules of the file in their order, then the mods in the folders that have none yet.
fn rules(base: &Base) -> Done<Vec<Rule>> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*([^=,\\/]+\.(?:dll|asi))\s*=\s*(on|off)\s*(?:,(.*))?$")
            .expect("a fixed pattern")
    });
    let mut rules: Vec<Rule> = vec![];
    let known = |rules: &[Rule], name: &str| {
        let name = name.to_lowercase();
        rules.iter().any(|r| r.name.to_lowercase() == name)
    };
    let text = match fs::read(base.mods().join("order.ini")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
        text => text?,
    };
    let text = String::from_utf8_lossy(&text);
    for line in text.trim_start_matches('\u{feff}').split(['\r', '\n']) {
        if line.trim().is_empty() || line.trim_start().starts_with(['#', ';']) {
            continue;
        }
        let rule = LINE.captures(line).filter(|c| !known(&rules, &c[1]));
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
    write_whole(
        &base.mods().join("order.ini"),
        lines.join("\r\n").as_bytes(),
    )?;
    Ok(())
}
