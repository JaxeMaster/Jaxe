//! Mods to the Recycle Bin: a file the player picks in Delete Mod, with what was added with it, and a community mod that
//! Jaxe installed. Nothing goes without a Yes, and not while the game runs.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::add::Taken;
use super::added::{self, Package};
use super::base::Base;
use super::catalog;
use super::pins::Mod;
use super::place::{Slot, files_in, remove};
use super::turn::Turn;
use crate::files::{is_link, passes_link, write_whole};
use crate::shaders::to_recycle_bin;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Question, Stop, Ui};

/// The files `Show-DeleteMod` offers, as the player reads them. Their places in this list name them from now on.
pub fn list(base: &Base) -> Done<Vec<String>> {
    let mut files = vec![];
    for folder in base.mod_folders() {
        files.extend(mods_in(&folder)?);
    }
    let names = files.iter().map(|file| file.display().to_string());
    let names = names.collect();
    base.session().files = files;
    Ok(names)
}

/// The mods right in a folder: no links, and nothing of the folders below.
pub fn mods_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = vec![];
    if folder.is_dir() {
        for entry in fs::read_dir(folder)? {
            files.push(entry?.path());
        }
    }
    files.retain(|file| {
        let is = |ending| {
            file.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ending))
        };
        (is("dll") || is("asi")) && is_plain(file)
    });
    files.sort_by_key(|file| file.to_string_lossy().to_lowercase());
    Ok(files)
}

/// A file itself, not a link to one.
fn is_plain(file: &Path) -> bool {
    fs::symlink_metadata(file).is_ok_and(|m| m.is_file())
}

/// The file at this place of the list that was opened.
pub fn listed(base: &Base, id: usize) -> Option<PathBuf> {
    base.session().files.get(id).cloned()
}

/// Whether a folder has a link somewhere in it, or cannot be read. Links are not followed.
fn has_link(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return true;
    };
    entries.into_iter().any(|entry| {
        let Ok(kind) = entry.and_then(|e| Ok((e.path(), e.file_type()?))) else {
            return true;
        };
        kind.1.is_symlink() || kind.1.is_dir() && has_link(&kind.0)
    })
}

/// How many of the files that go with a mod the question names one by one.
const NAMED: usize = 12;

/// What Delete Mod knows of a mod that was added from a file (`add.rs`).
struct Added {
    /// What goes with it.
    with: Vec<PathBuf>,
    /// Mods it came with that stay, because it came with others too.
    users: Vec<String>,
    /// The packages of the record that go with it.
    leaving: Vec<Package>,
}

/// What is still there of the things that were added with a mod: the other mods of its package, its files and the
/// folders that were made for it. Never what another added mod has too, nor what a link leads to, nor anything that Jaxe
/// or a community mod puts there: the record is a file that anyone can change. `None` for a mod that was not added.
fn added_with(base: &Base, file: &Path) -> Option<Added> {
    let mods = base.mods();
    let name = file.file_name()?.to_str()?;
    let packages = added::present(base, added::read(base));
    let having = packages.iter().filter(|p| p.has_mod(name)).count();
    if file.parent() != Some(&mods) || having == 0 {
        return None;
    }
    // A file that several mods came with, such as a library, goes without them.
    let leaves =
        |p: &Package| p.has_mod(name) && (having == 1 || p.there(base, name, &packages).is_none());
    let (leaving, staying): (Vec<_>, Vec<_>) = packages.iter().cloned().partition(leaves);
    let users = staying.iter().filter(|p| p.has_mod(name));
    let users = users.filter_map(|p| p.there(base, name, &packages).cloned());
    let users = users.collect();

    let taken = Taken::new(base);
    let mut found = vec![];
    for with in leaving.iter().flat_map(|p| p.mods.iter().chain(&p.with)) {
        let Some((path, is_folder)) = added::entry(with) else {
            continue;
        };
        if added::key(with) == added::key(name) || staying.iter().any(|p| p.shares(with)) {
            continue;
        }
        let full = mods.join(&path);
        let theirs = |file: &Path| taken.of_catalogue(file).is_some() || Taken::is_jaxes(file);
        let is_theirs = match is_folder {
            // Nor a folder with a link or something of theirs in it.
            true => {
                let inside = |dir: &Path| {
                    let files = files_in(dir).unwrap_or_default();
                    has_link(dir) || files.iter().any(|f| theirs(&path.join(f)))
                };
                taken.has_folder(&path) || !is_link(&full) && full.is_dir() && inside(&full)
            }
            false => theirs(&path),
        };
        let through_link = full.parent().is_some_and(|p| passes_link(&base.root, p));
        if through_link || is_theirs || Taken::is_jaxes(&path) || found.contains(&full) {
            continue;
        }
        let is_there = match fs::symlink_metadata(&full) {
            // No link, which no add has made and which the Recycle Bin might follow.
            Ok(m) => !m.is_symlink() && m.is_dir() == is_folder,
            Err(_) => false,
        };
        if is_there {
            found.push(full);
        }
    }
    Some(Added {
        with: found,
        users,
        leaving,
    })
}

/// The button of `Show-DeleteMod`. A mod that was added from a file goes with what was added with it.
pub fn delete_file(base: &Base, ui: &dyn Ui, file: &Path) -> Done {
    let added = added_with(base, file);
    let mut lines = vec![text!("msg.deleteMod"), named(file)];
    if let Some(Added { with, users, .. }) = &added {
        if !with.is_empty() {
            lines.push(text!("addons.add.goesToo"));
            lines.extend(with.iter().take(NAMED).map(|path| named(path)));
        }
        if with.len() > NAMED {
            lines.push(text!("addons.add.more", &(with.len() - NAMED)));
        }
        if !users.is_empty() {
            lines.push(text!("addons.add.usedBy", &users.join(", ")));
        }
    }
    sure(ui, lines)?;
    game_closed(base, ui)?;
    // The list and the answer took their time.
    if !is_plain(file) {
        return Err(Stop::Failed(vec![text!("addons.fileChanged"), named(file)]));
    }
    let Some(shown) = added else {
        return recycle(file);
    };
    let _turn = Turn::wait(base, ui)?;
    game_closed(base, ui)?;
    // Only what the question named, and of that what is still as it was. The mod itself goes last: while it is there,
    // it is in the list, and what failed half way can be tried again.
    let (with, leaving) = match added_with(base, file) {
        Some(now) => (now.with, now.leaving),
        None => (vec![], vec![]),
    };
    for path in shown.with.iter().filter(|path| with.contains(path)) {
        recycle(path)?;
    }
    recycle(file)?;
    let mut left = added::read(base);
    left.retain(|package| !leaving.contains(package));
    let left = added::bytes(added::present(base, left));
    // A record that could not be written names files that are gone, which harms nothing.
    let _ = added::keep_damaged(base).and_then(|()| write_whole(&added::path(base), &left));
    Ok(())
}

/// `Remove-Addon`: a community mod out of the game, and what was downloaded of it to the Recycle Bin. A file it had
/// replaced stays in `yours`, and the copy that comes with Jaxe in `preinstalled`. `turn_off` sets its switch to Off. What
/// fails half way can be tried again: the mod counts as installed for as long as its files are there.
pub fn delete_mod(base: &Base, ui: &dyn Ui, m: &Mod, turn_off: impl FnOnce() -> Done) -> Done {
    if !catalog::is_there(base, m) {
        return Ok(());
    }
    game_closed(base, ui)?;
    let mut lines = vec![text!("msg.deleteAddon", &m.name)];
    lines.extend(
        m.loses
            .as_ref()
            .map(|loses| text!("addons.losesForGood", loses)),
    );
    sure(ui, lines)?;
    let turn = Turn::wait(base, ui)?;
    game_closed(base, ui)?;
    turn_off()?;
    if !catalog::set(base, &turn, m, false) {
        return Err(text!("addons.notRemoved", &m.name).into());
    }
    let dir = catalog::dir(base, m);
    let files = Slot::new(dir.join("files"));
    // Left by an update. It would take the place of the deleted files at the next start.
    remove(&files.old)?;
    if is_link(&files.live) {
        remove(&files.live)?;
    } else if files.live.exists() {
        recycle(&files.live)?;
    }
    for note in ["version.txt", "checked.txt", "files.json"] {
        remove(&dir.join(note))?;
    }
    Ok(())
}

/// No is the first button, which Enter takes: `-DefaultNo`.
fn sure(ui: &dyn Ui, lines: Vec<Text>) -> Done {
    let answer = ui.ask(Question {
        kind: Kind::Warning,
        lines,
        buttons: vec![text!("ui.btn.No"), text!("ui.btn.Yes")],
    });
    match answer {
        Some(1) => Ok(()),
        _ => Err(Stop::Cancelled),
    }
}

/// A path as a paragraph of its own.
fn named(path: &Path) -> Text {
    text!("addons.file", &path.display())
}

pub fn game_closed(base: &Base, ui: &dyn Ui) -> Done {
    if (base.game_open)() {
        ui.say(Kind::Info, vec![text!("msg.closeModGame")]);
        return Err(Stop::Cancelled);
    }
    Ok(())
}

fn recycle(path: &Path) -> Done {
    to_recycle_bin(path).map_err(|stop| match stop {
        Stop::Failed(_) => Stop::Failed(vec![text!("addons.notRecycled"), named(path)]),
        // The player gave up in a message of Windows itself, such as whether to delete it for good.
        Stop::Cancelled => Stop::Cancelled,
    })
}
