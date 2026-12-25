//! Mods to the Recycle Bin: a file the player picks in Delete Mod, and a community mod that Jaxe installed. Nothing goes
//! without a Yes, and not while the game runs.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::base::Base;
use super::catalog;
use super::pins::Mod;
use super::place::{Slot, remove};
use super::turn::Turn;
use crate::files::is_link;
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
fn mods_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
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

/// The button of `Show-DeleteMod`.
pub fn delete_file(base: &Base, ui: &dyn Ui, file: &Path) -> Done {
    sure(ui, vec![text!("msg.deleteMod"), named(file)])?;
    game_closed(base, ui)?;
    // The list and the answer took their time.
    if !is_plain(file) {
        return Err(Stop::Failed(vec![text!("addons.fileChanged"), named(file)]));
    }
    recycle(file)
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

fn game_closed(base: &Base, ui: &dyn Ui) -> Done {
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
