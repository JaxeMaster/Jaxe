//! Putting a set of saves in the place of the current one, which goes into a backup: `Install-SaveSet`.

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use super::tree::{self, Links, Lock, is_there};
use super::{Place, closed};
use crate::text;
use crate::ui::{Done, Stop, Ui};

/// Says in a backup that there was no storage: a restore then takes away the one that is there.
pub const NO_STORAGE: &str = "no-storage";

/// A place in `folder` for a new backup, by the name both launchers use: `save-20261224-190501-123`.
pub fn new_backup(folder: &Path) -> PathBuf {
    loop {
        let name = chrono::Local::now().format("save-%Y%m%d-%H%M%S-%3f");
        let path = folder.join(name.to_string());
        if !is_there(&path) {
            return path;
        }
        sleep(Duration::from_millis(2));
    }
}

/// Moves `saves` and `storage` from `stage` into the title's folder and the current ones into a new backup, whose
/// folder it returns. With `clear_storage` the storage goes even when the stage has none. When a step fails, the
/// current saves come back.
pub fn install(
    place: &Place,
    stage: &Path,
    clear_storage: bool,
    ui: &dyn Ui,
) -> Done<Option<PathBuf>> {
    closed(text!("saves.close"))?;
    let here = place.here();
    let _lock = Lock::take(&here)?;
    // The game may have been started from the other launcher while this one waited.
    closed(text!("saves.close"))?;
    let new_storage = is_there(&stage.join("storage"));
    let parts: &[&str] = if clear_storage || new_storage {
        &["saves", "storage"]
    } else {
        &["saves"]
    };
    let old: Vec<_> = parts.iter().filter(|p| is_there(&here.join(p))).collect();
    let mut backup = None;
    if !old.is_empty() {
        let folder = place.backups.join(&place.title);
        tree::make_all(&folder)?;
        let folder = new_backup(&folder);
        tree::make(&folder)?;
        if let Err(stop) = note_storage(&here, &folder, parts.len() == 1, ui) {
            // Nothing was moved yet: only what this wrote is in it.
            let _ = tree::discard(&folder);
            return Err(stop);
        }
        backup = Some(folder);
    }

    // The old saves go first and the new ones come last. Wherever a power cut stops this, the backup holds the saves and
    // can be restored, and no saves are left with a storage they do not belong to.
    let out = old.iter().filter_map(|part| {
        let to = backup.as_ref()?.join(part);
        Some((here.join(part), to))
    });
    let new = parts
        .iter()
        .rev()
        .map(|part| (stage.join(part), here.join(part)));
    let moves: Vec<_> = out.chain(new.filter(|(from, _)| is_there(from))).collect();
    for (at, (from, to)) in moves.iter().enumerate() {
        if let Err(error) = tree::place(from, to) {
            let undone = undo(&moves[..at]);
            return Err(tell(error.into(), undone, backup.as_deref()));
        }
    }
    Ok(backup)
}

/// A later restore needs the storage these saves were made with, also when that stays where it is.
fn note_storage(here: &Path, backup: &Path, stays: bool, ui: &dyn Ui) -> Done {
    let storage = here.join("storage");
    if !is_there(&storage) {
        tree::write(&backup.join(NO_STORAGE), "")?;
    } else if stays {
        tree::copy(&storage, &backup.join("storage"), Links::Follow, ui)?;
    }
    Ok(())
}

/// Moves everything back, the last first. Goes on when one cannot be moved, and says whether all were.
fn undo(moves: &[(PathBuf, PathBuf)]) -> bool {
    let mut all = true;
    for (from, to) in moves.iter().rev() {
        all &= tree::place(to, from).is_ok();
    }
    all
}

fn tell(stop: Stop, undone: bool, backup: Option<&Path>) -> Stop {
    let Some(backup) = backup else { return stop };
    if undone {
        // What is left in it are a copy and the mark. Without saves nobody could restore it.
        if !is_there(&backup.join("saves")) {
            let _ = tree::discard(backup);
        }
        return stop;
    }
    let mut lines = match stop {
        Stop::Failed(lines) => lines,
        Stop::Cancelled => vec![],
    };
    lines.push(text!("saves.notUndone", &backup.display()));
    Stop::Failed(lines)
}
