//! Copies of the saves before each start, and the private copy a benchmark plays with.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::slots::{self, name_of};
use super::tree::{self, Links, Lock, Stage};
use super::{Place, swap};
use crate::files::is_link;
use crate::text;
use crate::ui::{Console, Done};

/// How many backups of starts are kept.
const KEPT: usize = 3;

/// `Backup-LaunchSave`. Within: whether the older ones could be removed, once there is nothing left to copy.
pub fn before_start(place: &Place) -> Done<Done> {
    let here = place.here();
    match fs::read_dir(place.saves()) {
        Err(_) if tree::is_dead(&place.saves()) => return Err(tree::unreachable(&place.saves())),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Ok(())),
        // One that cannot be read is no reason to go on without a word.
        entries => {
            if entries?.next().is_none() {
                return Ok(Ok(()));
            }
        }
    }
    let base = place.auto();
    let _lock = Lock::take(&here)?;
    let stage = Stage::new(&base, ".pending-")?;
    for part in ["saves", "storage"] {
        let from = here.join(part);
        // Also a dead link: the copy fails, and with it the backup, before an older one goes.
        if from.is_dir() || tree::is_dead(&from) {
            tree::copy(&from, &stage.path().join(part), Links::Follow, &Console)?;
        }
    }
    // A save that is not complete does not push out a good backup. A slot that never had a version is no save: it goes
    // along in the copy and does not stop the backup of the others.
    let account = stage.path().join("saves").join(place.account());
    if !account.is_dir() || slots::read(&account, false)?.is_empty() {
        return Ok(Ok(()));
    }
    if !stage.path().join("storage").is_dir() {
        tree::write(&stage.path().join(swap::NO_STORAGE), "")?;
    }
    let made = swap::new_backup(&base);
    stage.publish(&made)?;
    Ok(rotate(&base, &made))
}

/// Removes all but the newest. `made` stays whatever its name says: a clock that was set back gives it an older one.
fn rotate(base: &Path, made: &Path) -> Done {
    let mut old: Vec<PathBuf> = vec![];
    for entry in fs::read_dir(base)? {
        let path = entry?.path();
        if is_backup(&name_of(&path)) && path != made && path.is_dir() && !is_link(&path) {
            old.push(path);
        }
    }
    old.sort();
    for path in old.iter().rev().skip(KEPT - 1) {
        // Its name goes first: half of a backup must not look like one.
        let gone = base.join(format!(".pending-{}", tree::new_id()));
        tree::place(path, &gone)?;
        let _ = tree::discard(&gone);
    }
    Ok(())
}

/// `^save-\d{8}-\d{6}-\d{3}$`: folders the player named otherwise are theirs.
fn is_backup(name: &str) -> bool {
    let Some(stamp) = name.strip_prefix("save-") else {
        return false;
    };
    let digits = |part: &str| {
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then_some(part.len())
    };
    let lengths: Vec<_> = stamp.split('-').map(digits).collect();
    lengths == [Some(8), Some(6), Some(3)]
}

/// The one slot the benchmark starts from.
const BENCHMARK: &str = "SARC0015";

/// `Initialize-BenchmarkSave`.
pub fn benchmark(place: &Place, root: &Path, data: &Path) -> Done {
    let account = place.account();
    let from = root.join("bench").join("save").join(&account);
    let title = data.join(&place.title);
    let to = title.join("saves").join(&account);
    // Another slot, or an older version of this one, would start somewhere else and measure something else.
    let check = |profile: &Path| -> Done {
        let slots = slots::read(profile, true)?;
        let story: Vec<_> = slots.iter().filter(|s| slots::is_story(&s.name)).collect();
        if story.len() != 1 || story[0].name != BENCHMARK {
            return Err(text!("saves.benchmark").into());
        }
        Ok(())
    };
    check(&from)?;
    tree::copy(&from, &to, Links::Refuse, &Console)?;
    check(&to)?;
    // The benchmark's settings go into copies. The player's own stay as they are.
    for name in ["settings.ini", "launcher-wrote.ini"] {
        let own = place.here().join(name);
        if own.is_file() {
            tree::copy_file(&own, &title.join(name))?;
        }
    }
    Ok(())
}
