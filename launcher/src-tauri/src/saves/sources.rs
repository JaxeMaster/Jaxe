//! The saves and backups to choose from: `Get-LauncherRoots` and `Get-SaveSources`. The paths stay here; the window
//! gets a list with a number and answers with that and the place of the item in it.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use chrono::{DateTime, Local};
use serde::Serialize;

use super::slots::{self, name_of};
use super::{Place, header, import, tree};
use crate::ctx::Ctx;
use crate::text;
use crate::text::Arg;
use crate::title;

/// Lists that can still be answered. Another one is only made when a window asks again.
const LISTS: usize = 4;

#[derive(Clone, Debug)]
pub struct Source {
    /// The launcher's name, or a text for a kind of backup.
    pub name: Arg,
    pub path: PathBuf,
    pub date: SystemTime,
    pub slots: String,
    pub story: Vec<Story>,
}

/// A story slot, and what its save says about itself when that can be read.
#[derive(Clone, Debug, PartialEq)]
pub struct Story {
    pub slot: String,
    pub about: Option<header::About>,
}

/// Where other launchers may be.
pub struct Homes {
    /// Installs that are known: this one, the game's folder, and the ones named by a variable.
    pub known: Vec<PathBuf>,
    /// The folder this install is in, with others beside it.
    pub around: Option<PathBuf>,
    /// The folders where programs keep their data.
    pub apps: Vec<PathBuf>,
}

impl Homes {
    pub fn of(ctx: &Ctx) -> Self {
        let named = |name| std::env::var_os(name).map(PathBuf::from);
        let game = title::current(&ctx.install, &ctx.settings()).map(|(folder, _)| folder);
        let known = [
            Some(ctx.install.root.clone()),
            game,
            named("LARP_DATA_DIR"),
            named("DARNER_HOME"),
        ];
        let local = ctx.install.local();
        let low = local.parent().map(|folder| folder.join("LocalLow"));
        Self {
            known: known
                .into_iter()
                .flatten()
                .filter(|p| p.is_absolute())
                .collect(),
            around: ctx.install.root.parent().map(Path::to_owned),
            apps: [Some(local.to_owned()), named("APPDATA"), low]
                .into_iter()
                .flatten()
                .collect(),
        }
    }

    /// `Get-LauncherRoots`: each program's folder, and for data folders one level more, for a vendor's or a build's.
    fn roots(&self) -> Vec<PathBuf> {
        let mut roots = self.known.clone();
        let programs = |parent: &Path| {
            let other = ["Temp", "Microsoft", "Packages", "Windows", "CrashDumps"];
            folders(parent, &other).into_iter()
        };
        if let Some(around) = &self.around {
            roots.extend(programs(around));
        }
        for app in self.apps.iter().flat_map(|parent| programs(parent)) {
            let other = [
                "cache",
                "logs",
                "backups",
                "temp",
                "saves",
                "webview",
                "GPUCache",
                "node_modules",
            ];
            let builds = folders(&app, &other);
            roots.push(app);
            roots.extend(builds);
        }
        roots.retain(|root| !import::is_excluded(root));
        roots
    }
}

/// The folders in `parent` without some, by name. None when it cannot be read, as many in AppData.
fn folders(parent: &Path, without: &[&str]) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(parent) else {
        return vec![];
    };
    let mut found: Vec<_> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            let name = name_of(path);
            path.is_dir() && !without.iter().any(|n| n.eq_ignore_ascii_case(&name))
        })
        .collect();
    found.sort_by_key(|path| name_of(path).to_lowercase());
    found
}

/// `Get-SaveSources`: saves of other launchers with a story in them, the newest first.
pub fn others(place: &Place, homes: &Homes) -> Vec<Source> {
    let title = &place.title;
    let mut seen = vec![tree::real(&place.saves())];
    let mut found = vec![];
    for root in homes.roots() {
        for folder in [
            root.join("data").join(title),
            root.join(title),
            root.clone(),
        ] {
            let path = folder.join("saves");
            if !path.join(place.account()).is_dir() {
                continue;
            }
            let real = tree::real(&path);
            if seen.contains(&real) {
                continue;
            }
            seen.push(real);
            // One that cannot be read is not offered.
            let Ok(slots) = slots::read(&path.join(place.account()), false) else {
                continue;
            };
            let story = slots.iter().filter(|slot| slots::is_story(&slot.name));
            if let Some(date) = story.map(|slot| slot.date).max() {
                found.push(Source {
                    name: Arg::Plain(label(&root, title)),
                    slots: names(&slots),
                    story: details(&slots),
                    path,
                    date,
                });
            }
        }
    }
    found.sort_by_key(|source| std::cmp::Reverse(source.date));
    found
}

/// `Get-SaveSources -Restore`: the backups of these saves, the newest first.
pub fn backups(place: &Place) -> Vec<Source> {
    // Backups of older launchers have the accounts right in the folder.
    let older = place.here().join("auto-backups");
    let mut found = vec![];
    for (base, saves, name) in [
        (
            place.backups.join(&place.title),
            "saves",
            text!("saves.beforeImport"),
        ),
        (place.auto(), "saves", text!("saves.beforeLaunch")),
        (older, "", text!("saves.beforeLaunch")),
    ] {
        for folder in folders(&base, &[]) {
            if !name_of(&folder).to_lowercase().starts_with("save-") {
                continue;
            }
            let path = match saves {
                "" => folder.clone(),
                saves => folder.join(saves),
            };
            let about = fs::metadata(&folder).and_then(|a| a.created().or_else(|_| a.modified()));
            if let (Ok(date), Ok(slots)) = (about, slots::read(&path.join(place.account()), false))
                && !slots.is_empty()
            {
                found.push(Source {
                    name: Arg::Text(name.clone()),
                    slots: names(&slots),
                    story: details(&slots),
                    path,
                    date,
                });
            }
        }
    }
    found.sort_by_key(|source| std::cmp::Reverse(source.date));
    found
}

/// The story slots, or that there is only the one of the player's settings.
fn names(slots: &[slots::Slot]) -> String {
    let story = slots.iter().filter(|slot| slots::is_story(&slot.name));
    let names: Vec<_> = story.map(|slot| slot.name.as_str()).collect();
    if names.is_empty() {
        "Player".to_owned()
    } else {
        names.join(", ")
    }
}

/// The story slots with what the newest complete version of each says.
fn details(slots: &[slots::Slot]) -> Vec<Story> {
    let now = SystemTime::now();
    let story = slots.iter().filter(|slot| slots::is_story(&slot.name));
    story
        .map(|slot| Story {
            slot: slot.name.clone(),
            about: header::read(&slot.version, &slot.name, now),
        })
        .collect()
}

/// The launcher's name after its folder.
fn label(root: &Path, title: &str) -> String {
    let own = name_of(root);
    let general = ["data", "saved", title]
        .iter()
        .any(|n| own.eq_ignore_ascii_case(n));
    let name = match root.parent() {
        Some(parent) if general => name_of(parent),
        _ => own,
    };
    match name.to_lowercase().as_str() {
        "app.skuza.vodka" => "VODKA".to_owned(),
        "larp" => "LarpCity".to_owned(),
        "revictory" => "ReVIctory".to_owned(),
        _ => name,
    }
}

struct Shown {
    number: u64,
    place: Place,
    restore: bool,
    paths: Vec<PathBuf>,
}

static SHOWN: Mutex<(u64, Vec<Shown>)> = Mutex::new((0, vec![]));

/// What the window shows of a source.
#[derive(Serialize)]
struct Item {
    name: Arg,
    date: String,
    slots: String,
    /// The story slots one by one. Empty when there is none.
    story: Vec<Slot>,
    path: String,
}

/// What the window shows of a story slot.
#[derive(Serialize)]
struct Slot {
    slot: String,
    about: Option<About>,
}

#[derive(Serialize)]
struct About {
    /// Text from a file: the window shows it as text.
    title: String,
    /// With one decimal.
    percent: f32,
    saved: String,
    autosave: bool,
}

#[derive(Serialize)]
pub struct List {
    list: u64,
    items: Vec<Item>,
}

/// With one decimal, and 100 only for a game that is complete.
fn tenths(percent: f32) -> f32 {
    let rounded = (percent * 10.0).round() / 10.0;
    if percent < 100.0 {
        rounded.min(99.9)
    } else {
        rounded
    }
}

/// Remembers a list and returns it as the window gets it.
pub fn show(place: Place, restore: bool, sources: Vec<Source>) -> List {
    let paths = sources.iter().map(|source| source.path.clone()).collect();
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    shown.0 += 1;
    let number = shown.0;
    shown.1.push(Shown {
        number,
        place,
        restore,
        paths,
    });
    if shown.1.len() > LISTS {
        shown.1.remove(0);
    }
    let about = |about: header::About| About {
        title: about.title,
        percent: tenths(about.percent),
        saved: DateTime::<Local>::from(about.saved)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        autosave: about.autosave,
    };
    let slot = |story: Story| Slot {
        slot: story.slot,
        about: story.about.map(about),
    };
    let item = |source: Source| Item {
        name: source.name,
        date: DateTime::<Local>::from(source.date)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
        slots: source.slots,
        story: source.story.into_iter().map(slot).collect(),
        path: source.path.display().to_string(),
    };
    List {
        list: number,
        items: sources.into_iter().map(item).collect(),
    }
}

/// The place, the path and whether it is a backup of an item. `None` when there is no such list or item.
pub fn picked(list: u64, item: usize) -> Option<(Place, PathBuf, bool)> {
    let shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let list = shown.1.iter().find(|shown| shown.number == list)?;
    Some((
        list.place.clone(),
        list.paths.get(item)?.clone(),
        list.restore,
    ))
}

#[cfg(test)]
mod tests {
    use super::tenths;

    #[test]
    fn a_game_that_is_almost_complete_does_not_show_as_complete() {
        for (percent, shown) in [
            (0.0, 0.0),
            (2.97, 3.0),
            (70.29, 70.3),
            (99.94, 99.9),
            (99.96, 99.9),
            (100.0, 100.0),
        ] {
            assert!((tenths(percent) - shown).abs() < 1e-4, "{percent}");
        }
    }
}
