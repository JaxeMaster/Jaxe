//! What older versions of Jaxe put into the install and this one no longer has. An update only copies files over, so
//! leftovers stay.

use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::pins::local;
use super::place::{files_in, remove};
use crate::files::{move_new, sha256};

/// `Remove-OldMods`: Menyoo (the old mod menu, it cost frame time) and the Sprint Everywhere script. Menyoo's
/// `dxgi.dll` in `bin` goes only where it is the launcher's (`bin\menyooStuff\jaxe-copy.txt` holds its hash, or it
/// matches `menyoo\dxgi.dll`): a `dxgi.dll` the player put there (OptiScaler's usual name) stays, and one moved to
/// `bin\yours` for the menu comes back.
pub fn remove_old_mods(root: &Path) {
    let bin = root.join("bin");
    let dll = bin.join("dxgi.dll");
    let mark = bin.join("menyooStuff").join("jaxe-copy.txt");
    let theirs = match fs::read_to_string(mark) {
        Ok(hash) => hash.trim_start_matches('\u{feff}').trim().to_owned(),
        Err(_) => sha256(&root.join("menyoo").join("dxgi.dll")).unwrap_or_default(),
    };
    if sha256(&dll).is_ok_and(|hash| hash.eq_ignore_ascii_case(&theirs)) && remove(&dll).is_ok() {
        let _ = move_new(&bin.join("yours").join("dxgi.dll"), &dll);
    }
    for old in [
        r"bin\menyooStuff",
        "menyoo",
        r"bin\scripts\SprintEverywhere.luau",
        r"vise-scripts\SprintEverywhere.luau",
    ] {
        let _ = remove(&root.join(local(old)));
    }
    remove_bundled_scripts(root);
}

/// `Remove-BundledScripts`: the VISE scripts older releases shipped in `vise-scripts` (Autosave, EarnedIt, Nap Mod). A
/// copy in `bin\scripts` goes only while it is still the shipped file: what the player changed or added stays.
fn remove_bundled_scripts(root: &Path) {
    static SHIPPED: LazyLock<Regex> = LazyLock::new(|| {
        let names = r"(?i)^(autosave\.luau|hotel_dialog\.luau|earnedit\.luau|earnedit_(icons|sounds)/.+|lib/earnedit_\w+\.luau)$";
        Regex::new(names).expect("a fixed pattern")
    });
    let from = root.join("vise-scripts");
    for path in files_in(&from).unwrap_or_default() {
        if !SHIPPED.is_match(&path.to_string_lossy().replace('\\', "/")) {
            continue;
        }
        let shipped = from.join(&path);
        let copy = root.join("bin").join("scripts").join(&path);
        let is_same = || Some(sha256(&copy).ok()? == sha256(&shipped).ok()?);
        // Still in use: the shipped file stays too, so the next start finds both again.
        if is_same() == Some(true) && remove(&copy).is_err() {
            continue;
        }
        let _ = remove(&shipped);
    }
}
