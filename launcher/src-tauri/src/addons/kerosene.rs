//! Kerosene (MIT; github.com/ACDevkit/Kerosene): a second mod menu (F12), off by default. Its host `ViceHook.dll` and
//! data come from the pinned release into `kerosene\`. The menu itself is jaxe's rebuild in `kerosene-patched\`: no
//! controller buttons open it, and its quick actions have no key unless the player picks one.

use std::io;
use std::path::{Path, PathBuf};

use super::base::{Base, Download, Release, github, limited};
use super::pins::pins;
use super::place::{Slot, keep, merge, place_all, read_word, remove};
use super::turn::Turn;
use crate::files::{TempDir, copy_tree, sha256, unzip};
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Ui};

const LARGEST: u64 = 2 << 30;
const FILES: [&str; 2] = ["ViceHook.dll", "Kerosene.asi"];

fn dir(base: &Base) -> PathBuf {
    base.root.join("kerosene")
}

/// `Test-KeroseneTree`.
fn is_whole(dir: &Path) -> bool {
    let mods = dir.join("mods");
    FILES.iter().all(|file| mods.join(file).is_file()) && mods.join("Kerosene").is_dir()
}

fn is_current(dir: &Path) -> bool {
    is_whole(dir) && read_word(&dir.join("version.txt")).eq_ignore_ascii_case(&pins().kerosene.tag)
}

/// The download of `Get-Kerosene`: the pinned release, `None` when it could not be had or is installed already. `fresh`
/// fetches it all the same.
fn fetch(base: &Base, ui: &dyn Ui, fresh: bool) -> Done<Option<TempDir>> {
    Slot::new(dir(base)).restore(base, ui, is_whole)?;
    if !fresh && is_current(&dir(base)) {
        return Ok(None);
    }
    let pin = &pins().kerosene;
    let web = base.web.clone();
    let found = limited(ui, 120, move |ui| -> Done<TempDir> {
        let temp = TempDir::new("kerosene")?;
        let zip = temp.path().join("p.zip");
        let file = Download {
            name: "Kerosene",
            url: &pin.file.url,
            sha: &pin.file.sha,
        };
        web.file(ui, file, &zip, 110)?;
        unzip(&zip, &temp.path().join("x"), LARGEST)?;
        Ok(temp)
    })?;
    Ok(found.and_then(Result::ok))
}

/// The rest of `Get-Kerosene`: what was fetched into `kerosene\`. Whether there is a copy to use. A start may use a
/// whole older one when there is no connection; a refresh that failed must be said.
fn install(base: &Base, turn: &Turn, fetched: Option<TempDir>, fresh: bool) -> bool {
    let slot = Slot::new(dir(base));
    if !fresh && is_current(&slot.live) {
        return true;
    }
    let is_new = fetched.is_some_and(|temp| {
        let put = slot.install(turn, |new| {
            copy_tree(&temp.path().join("x").join("mods"), &new.join("mods"))?;
            let tag = &pins().kerosene.tag;
            std::fs::write(new.join("version.txt"), format!("{tag}\r\n"))?;
            match is_whole(new) {
                true => Ok(()),
                false => Err(io::ErrorKind::NotFound.into()),
            }
        });
        put.is_ok()
    });
    if is_new {
        let _ = remove(&slot.old);
    }
    is_new || !fresh && is_whole(&slot.live)
}

/// `Set-Kerosene`: its host, its menu and its data into `mods\` or out of it. Whether it is in.
pub fn set(base: &Base, ui: &dyn Ui, on: bool) -> Done<bool> {
    let fetched = match on {
        true => fetch(base, ui, false)?,
        false => None,
    };
    // One turn for both: the file in mods\ is told by the release in kerosene\.
    let turn = Turn::wait(base, ui)?;
    let mods = base.mods();
    let (from, live) = (dir(base).join("mods"), mods.join(FILES[0]));
    // Before a newer release takes the place of the one the file in mods\ is from.
    let known = sha256(&from.join(FILES[0])).ok();
    let is_ours = |hash: String| Some(&hash) == known.as_ref();
    if !on {
        // Its settings in mods\Kerosene stay.
        let _ = remove(&mods.join(FILES[1]));
        if sha256(&live).is_ok_and(is_ours) {
            let _ = remove(&live);
        } else {
            keep_other_host(&live);
        }
        return Ok(false);
    }
    if !install(base, &turn, fetched, false) {
        return Ok(false);
    }
    let new = sha256(&from.join(FILES[0])).ok();
    if sha256(&live).is_ok_and(|hash| Some(&hash) != new.as_ref() && !is_ours(hash)) {
        keep_other_host(&live);
    }
    // An update of the launcher alone may lack the rebuilt menu. Then the host and the menu of the release stay together.
    let rebuilt = base.root.join("kerosene-patched").join(FILES[1]);
    let menu = Some(rebuilt).filter(|menu| menu.is_file());
    let menu = menu.unwrap_or_else(|| from.join(FILES[1]));
    let placed = merge(
        &from.join("Kerosene"),
        &mods.join("Kerosene"),
        true,
        &["settings.ini"],
    )
    .and_then(|()| {
        let host = (from.join(FILES[0]), mods.join(FILES[0]));
        place_all(&mods, &[host, (menu, mods.join(FILES[1]))])
    });
    Ok(placed.is_ok())
}

/// ViceHook.dll is also what other mods come with. One that is not Kerosene's goes to `mods\yours`, where nothing loads
/// it, instead of being lost.
fn keep_other_host(live: &Path) {
    if live.is_file() {
        let _ = keep(live, &live.with_file_name("yours").join(FILES[0]));
    }
}

/// `Update-Kerosene`: Tools, Update Kerosene.
pub fn update(base: &Base, ui: &dyn Ui, is_on: bool) -> Done<Option<Text>> {
    let tag = &pins().kerosene.tag;
    if (base.game_open)() {
        ui.say(Kind::Warning, vec![text!("addons.closeForKerosene")]);
        return Ok(None);
    }
    let fetched = fetch(base, ui, true)?;
    let is_ready = {
        let turn = Turn::wait(base, ui)?;
        install(base, &turn, fetched, true)
    };
    if !is_ready {
        ui.say(Kind::Warning, vec![text!("pkg.menuFailed", tag)]);
        return Ok(None);
    }
    if is_on && !set(base, ui, true)? {
        ui.say(Kind::Warning, vec![text!("pkg.menuLocked")]);
        return Ok(None);
    }
    ui.step(text!("addons.looking"), None);
    let web = base.web.clone();
    let newest = limited(ui, 25, move |_| {
        github::<Release>(&*web, "ACDevkit/Kerosene", "releases/latest", 20)
    })?;
    let ready = text!("pkg.menuReady", tag);
    match newest {
        Some(Ok(newest)) if !newest.tag_name.is_empty() && newest.tag_name != *tag => {
            let newer = text!("addons.keroseneNewer", &newest.tag_name);
            ui.say(Kind::Info, vec![ready, newer]);
            Ok(None)
        }
        _ => Ok(Some(ready)),
    }
}
