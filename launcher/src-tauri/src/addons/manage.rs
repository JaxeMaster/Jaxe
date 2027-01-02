//! The mods in the folders the engine loads from, for the list on the Mods page: what each one is, whether the next
//! start loads it, and its switch, which is its rule in `mods\order.ini`.

use std::cell::LazyCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::add::{Taken, version_info};
use super::base::Base;
use super::{delete, order};
use crate::actions::Refusal;
use crate::open;
use crate::text;
use crate::text::Text;
use crate::ui::Stop;

/// What a file said about itself, for as long as it is the same file.
pub struct Said {
    size: u64,
    changed: Option<SystemTime>,
    version: String,
    product: String,
}

/// The files the page knows by a number. A number stays with its path until the launcher closes, so a list that is out
/// of date can never name another file.
#[derive(Default)]
pub struct Known {
    paths: Vec<PathBuf>,
    said: HashMap<PathBuf, Said>,
}

impl Known {
    fn id(&mut self, path: &Path) -> usize {
        let at = self.paths.iter().position(|own| own == path);
        at.unwrap_or_else(|| {
            self.paths.push(path.to_owned());
            self.paths.len() - 1
        })
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Installed {
    id: usize,
    name: String,
    /// `mods`, `bin` or `shared`: the engine looks in this order.
    folder: &'static str,
    size: u64,
    version: String,
    product: String,
    /// Its switch. `None` when it has none: `why` says so.
    on: Option<bool>,
    /// Why the next start does not load it although it is on, or why it has no switch here.
    why: Option<Text>,
    /// The next start loads it, as far as the files say. Unknown when `broken` is there: false then.
    loads: bool,
    /// It can be deleted from the list. What Jaxe puts there goes with its own switch.
    own: bool,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct List {
    mods: Vec<Installed>,
    /// Why the switches do not work.
    broken: Option<Vec<Text>>,
    /// The engine then loads no mod at all, and not only leaves out what the rule in question names.
    stops: bool,
}

pub fn list(base: &Base) -> List {
    let (rules, broken) = match order::effective(base) {
        Ok(rules) => (rules, None),
        Err(Stop::Failed(lines)) => (vec![], Some(lines)),
        Err(Stop::Cancelled) => (vec![], Some(vec![])),
    };
    // Reads the folders of the community mods.
    let taken = LazyCell::new(|| Taken::new(base));
    let loaded = order::loaded(base);
    let loads = |name: &str| {
        let name = name.to_lowercase();
        let rule = rules.iter().find(|rule| rule.name.to_lowercase() == name);
        rule.is_some_and(|rule| rule.on) && order::missing(&rules, &loaded, &name).is_none()
    };
    let folders = base.mod_folders();
    let mut mods = vec![];
    let mut seen = HashSet::new();
    for (folder, dir) in ["mods", "bin", "shared"].into_iter().zip(&folders) {
        let hosted = dir.join("ViceHook.dll").is_file();
        for path in delete::mods_in(dir).unwrap_or_default() {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let (key, file) = (name.to_lowercase(), Path::new(name));
            // Those are only put into the first folder.
            let community = (folder == "mods")
                .then(|| taken.of_catalogue(file))
                .flatten();
            let jaxes = folder == "mods" && Taken::is_jaxes(file);
            let by_host = hosted && key.ends_with(".asi");
            // The engine takes the first file of a name.
            let hidden = !by_host && !seen.insert(key.clone());
            let on = rules.iter().find(|rule| rule.name.to_lowercase() == key);
            let on = on.map(|rule| rule.on);
            let (on, why) = if let Some(m) = community {
                (None, Some(text!("addons.own.community", &m.name)))
            } else if jaxes {
                (None, Some(text!("addons.own.jaxe")))
            } else if by_host {
                (None, Some(text!("addons.own.hosted")))
            } else if hidden {
                (None, Some(text!("addons.own.hidden")))
            } else {
                let missing = on
                    .filter(|on| *on)
                    .and_then(|_| order::missing(&rules, &loaded, name));
                (on, missing.map(|need| text!("addons.own.needs", &need)))
            };
            let mut session = base.session();
            let (size, version, product) = said(&mut session.known, &path);
            mods.push(Installed {
                id: session.known.id(&path),
                name: name.to_owned(),
                folder,
                size,
                version,
                product,
                on: on.filter(|_| broken.is_none()),
                why,
                loads: !hidden && loads(if by_host { "ViceHook.dll" } else { name }),
                own: community.is_none() && !jaxes,
            });
        }
    }
    let stops = broken.is_some() && order::stops_all(base);
    List {
        mods,
        broken,
        stops,
    }
}

/// The list is made again after every change of a setting: a file is only read when it is another one.
fn said(known: &mut Known, path: &Path) -> (u64, String, String) {
    let now = fs::metadata(path).ok();
    let size = now.as_ref().map_or(0, fs::Metadata::len);
    let changed = now.and_then(|now| now.modified().ok());
    let old = known.said.get(path);
    if !old.is_some_and(|old| old.size == size && old.changed == changed) {
        let (version, product) = version_info(path);
        let said = Said {
            size,
            changed,
            version,
            product,
        };
        known.said.insert(path.to_owned(), said);
    }
    let said = &known.said[path];
    (size, said.version.clone(), said.product.clone())
}

/// Why a number does not work: the page's list was out of date, or never had it.
fn outdated(base: &Base, id: usize) -> Refusal {
    if base.session().known.paths.len() <= id {
        return Refusal::Unknown;
    }
    Refusal::Failed {
        lines: vec![text!("addons.own.changed")],
    }
}

/// A file of the list, when it is still there and the player's own.
pub fn own_file(base: &Base, id: usize) -> Result<PathBuf, Refusal> {
    let now = list(base);
    if !now.mods.iter().any(|one| one.id == id && one.own) {
        return Err(outdated(base, id));
    }
    Ok(base.session().known.paths[id].clone())
}

#[derive(Deserialize)]
pub struct Switch {
    id: usize,
    on: bool,
}

/// The switch of a mod in the list. The next start goes by it.
pub fn switch(base: &Base, Switch { id, on }: Switch) -> Result<(), Refusal> {
    let now = list(base);
    let one = now.mods.iter().find(|one| one.id == id && one.on.is_some());
    let one = one.ok_or_else(|| outdated(base, id))?;
    order::switch(base, &one.name, on)?;
    Ok(())
}

/// A mod on the page's list of others to get, `schema/discover.json`.
#[derive(Deserialize)]
struct Found {
    id: String,
    /// On GitHub.
    repo: String,
    /// The file that shows that it is there.
    file: String,
}

fn found() -> &'static [Found] {
    static FOUND: OnceLock<Vec<Found>> = OnceLock::new();
    FOUND.get_or_init(|| {
        serde_json::from_str(include_str!("../../../schema/discover.json"))
            .expect("schema/discover.json is in the repository")
    })
}

/// Those whose file is in one of the folders that mods load from.
pub fn there(base: &Base) -> Vec<&'static str> {
    let bin = base.bin();
    let mut folders = base.mod_folders().to_vec();
    folders.extend(["plugins", "scripts"].map(|name| bin.join(name)));
    let is_there = |one: &&Found| folders.iter().any(|dir| dir.join(&one.file).is_file());
    let there = found().iter().filter(is_there);
    there.map(|one| one.id.as_str()).collect()
}

/// Its page on GitHub, in the browser: nothing is downloaded by Jaxe.
pub fn open_page(id: &str) -> Result<(), Refusal> {
    let one = found().iter().find(|one| one.id == id);
    let one = one.ok_or(Refusal::Unknown)?;
    open::browse(&page(one)).map_err(|_| Refusal::Failed {
        lines: vec![text!("app.openFailed")],
    })
}

fn page(one: &Found) -> String {
    format!("https://github.com/{}", one.repo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mod_to_find_has_a_page_of_its_own_on_github() {
        let part = |text: &str| {
            let plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
            !text.is_empty() && text.chars().all(plain) && !text.starts_with('.')
        };
        let mut ids = HashSet::new();
        for one in found() {
            let names: Vec<_> = one.repo.split('/').collect();
            assert!(names.len() == 2 && names.iter().all(|name| part(name)));
            assert!(ids.insert(&one.id) && part(&one.file), "{}", one.id);
        }
        assert!(matches!(
            open_page("https://example.com"),
            Err(Refusal::Unknown)
        ));
    }
}
