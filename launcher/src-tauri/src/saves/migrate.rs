//! `Initialize-TitleData`: the data an older install kept beside itself comes into the folder all installs share, once.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::slots::has_saves;
use super::tree::{self, Links, Stage, is_there};
use crate::text;
use crate::ui::{Console, Done, Stop};

/// Brings the title folder `legacy` over to `target`. What is made ready goes there last, and progress that is there
/// already is never touched. The older install keeps its own.
pub fn bring(legacy: &Path, target: &Path) -> Done {
    let saves = target.join("saves");
    let dead = tree::is_dead(legacy);
    let there = legacy.is_dir() || dead;
    if !there || tree::real(legacy) == tree::real(target) || has_saves(&saves)? {
        return Ok(());
    }
    if dead {
        return Err(tree::unreachable(legacy));
    }
    let brought = copy_over(legacy, target);
    // Another launcher may have been faster.
    if brought.is_err() && has_saves(&saves)? {
        return Ok(());
    }
    brought
}

fn copy_over(legacy: &Path, target: &Path) -> Done {
    let existing = target.is_dir();
    if existing && !has_saves(&legacy.join("saves"))? {
        return Ok(());
    }
    // A run outside the launcher leaves an empty saves folder. It stays until its replacement is complete.
    let replace_empty = existing && target.join("saves").is_dir();
    let stage = Stage::new(target.parent().unwrap_or(target), ".migration-")?;
    if existing && !replace_empty {
        // A start with settings only made the folder. The saves go last: without them the next start tries again.
        for part in ["storage", "saves"] {
            let (from, to) = (legacy.join(part), target.join(part));
            if (from.is_dir() || tree::is_dead(&from)) && !is_there(&to) {
                let ready = stage.path().join(part);
                tree::copy(&from, &ready, Links::Follow, &Console)?;
                tree::place(&ready, &to)?;
            }
        }
        return Ok(());
    }

    for entry in fs::read_dir(legacy)? {
        let entry = entry?;
        let (from, to) = (entry.path(), stage.path().join(entry.file_name()));
        if entry.file_name().eq_ignore_ascii_case("temp") {
            continue;
        }
        if from.is_dir() || tree::is_dead(&from) {
            tree::copy(&from, &to, Links::Follow, &Console)?;
        } else if from.is_file() {
            tree::copy_file(&from, &to)?;
        }
    }
    if !replace_empty {
        return Ok(stage.publish(target)?);
    }
    keep_choices(target, stage.path())?;
    if has_saves(&target.join("saves"))? || !has_saves(&stage.path().join("saves"))? {
        return Ok(());
    }
    let aside = tree::beside(target, "-empty-");
    tree::place(target, &aside)?;
    // Another install may have put saves there since the last look.
    let published = match has_saves(&aside.join("saves")) {
        Ok(false) => stage.publish(target),
        Ok(true) => Err(ErrorKind::AlreadyExists.into()),
        Err(error) => Err(error),
    };
    let Err(error) = published else {
        return Ok(());
    };
    let mut lines = vec![text!("app.fileError", &error)];
    if tree::place(&aside, target).is_err() {
        lines.push(text!("saves.notUndone", &aside.display()));
    }
    Err(Stop::Failed(lines))
}

/// The choices made in the game (F10) stay, and with its settings the record of what the launcher wrote there. The
/// choices for the controller and the display are in files of their own, also without `settings.ini`.
fn keep_choices(target: &Path, stage: &Path) -> Done {
    let has = |name: &str| target.join(name).is_file();
    for (name, ours) in [
        ("settings.ini", has("settings.ini")),
        ("launcher-wrote.ini", has("settings.ini")),
        ("pad.ini", has("pad.ini")),
        ("hud.ini", has("hud.ini")),
    ] {
        if !ours {
            continue;
        }
        // Also when there is none here: a record of other settings would be wrong.
        if stage.join(name).is_file() {
            fs::remove_file(stage.join(name))?;
        }
        if has(name) {
            tree::copy_file(&target.join(name), &stage.join(name))?;
        }
    }
    Ok(())
}
