//! Kerosene (MIT, github.com/ACDevkit/Kerosene). The pinned and optional upstream
//! caches stay separate. Only a matching managed package can use the Jaxe rebuild.
use super::channel::{self, Package};
use super::place::{is_recent, mark_checked};
use std::io;
use std::path::{Path, PathBuf};

use super::base::{Base, Download, github, limited};
use super::pins::pins;
use super::place::{Slot, keep, merge, place_all, read_word, remove};
use super::turn::Turn;
use crate::files::{TempDir, copy_tree, sha256, unzip};
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Ui};

const LARGEST: u64 = 2 << 30;
const FILES: [&str; 2] = ["ViceHook.dll", "Kerosene.asi"];

fn directory(base: &Base, upstream: bool) -> PathBuf {
    base.root.join(if upstream {
        "kerosene.upstream"
    } else {
        "kerosene"
    })
}

fn complete(root: &Path) -> bool {
    let mods = root.join("mods");
    !crate::files::is_link(root)
        && !crate::files::is_link(&mods)
        && FILES.iter().all(|name| {
            let path = mods.join(name);
            path.is_file() && !crate::files::is_link(&path)
        })
        && mods.join("Kerosene").is_dir()
        && !crate::files::is_link(&mods.join("Kerosene"))
}

fn managed() -> Package {
    let p = &pins().kerosene;
    Package {
        tag: p.tag.clone(),
        url: p.file.url.clone(),
        sha: p.file.sha.clone(),
    }
}

fn newest(base: &Base, ui: &dyn Ui) -> Done<Option<Package>> {
    let web = base.web.clone();
    limited(ui, 20, move |_| {
        let response =
            github::<serde_json::Value>(&*web, "ACDevkit/Kerosene", "releases/latest", 15).ok()?;
        if response["draft"].as_bool() == Some(true) {
            return None;
        }
        let assets = response["assets"].as_array()?;
        channel::upstream(
            response["tag_name"].as_str()?,
            assets.iter().map(|f| {
                (
                    f["name"].as_str().unwrap_or_default(),
                    f["id"].as_u64(),
                    f["digest"].as_str(),
                )
            }),
        )
    })
    .map(Option::flatten)
}

fn fetch(base: &Base, ui: &dyn Ui, pin: Package) -> Done<Option<TempDir>> {
    let web = base.web.clone();
    let product = base.product_version;
    let found = limited(ui, 310, move |ui| -> Done<TempDir> {
        let temp = TempDir::new("kerosene")?;
        let zip = temp.path().join("p.zip");
        let file = Download {
            name: "Kerosene",
            url: &pin.url,
            sha: &pin.sha,
        };
        web.file(ui, file, &zip, 300)?;
        let dir = temp.path().join("x");
        unzip(&zip, &dir, LARGEST)?;
        if !complete(&dir)
            || !channel::matches_product(&pin.tag, &product(&dir.join("mods").join(FILES[1])))
        {
            return Err(text!("pkg.menuFailed", &pin.tag).into());
        }
        Ok(temp)
    })?;
    Ok(found.and_then(Result::ok))
}

/// Hold the add-on turn only while replacing the cache and deploying files.
/// A failed manual refresh must never be reported as a successful offline start.
fn prepare(base: &Base, ui: &dyn Ui, upstream: bool, force: bool) -> Done<Option<String>> {
    let slot = Slot::new(directory(base, upstream));
    slot.restore(base, ui, complete)?;
    let stamp = slot.live.join("checked.txt");
    let version = slot.live.join("version.txt");
    let before = read_word(&version);
    let have = complete(&slot.live);
    let pinned = managed();
    if !channel::refresh(
        upstream,
        force,
        have,
        before.eq_ignore_ascii_case(&pinned.tag),
        is_recent(&stamp, 6),
    ) {
        return Ok(Some(before));
    }
    let chosen = if upstream {
        newest(base, ui)?
    } else {
        Some(pinned)
    };
    if force && let Some(pin) = &chosen {
        let source = if upstream {
            "Latest upstream"
        } else {
            "Jaxe managed"
        };
        if !ui.confirm(vec![text!("pkg.menuForce", &pin.tag, source)]) {
            return Err(crate::ui::Stop::Cancelled);
        }
    }
    let fetched = match &chosen {
        Some(pin) if force || !have || !pin.tag.eq_ignore_ascii_case(&before) => {
            fetch(base, ui, pin.clone())?
        }
        _ => None,
    };
    ui.check()?;
    let turn = Turn::wait(base, ui)?;
    if (base.game_open)() {
        return Err(text!("addons.closeForKerosene").into());
    }
    let current = read_word(&version);
    let ready = complete(&slot.live);
    if ready && (current != before || !have) {
        // A later concurrent refresh wins. Never replace it with an earlier download.
        if force && !chosen.as_ref().is_some_and(|p| p.tag == current) {
            return Ok(None);
        }
        return Ok(Some(current));
    }
    if let (Some(temp), Some(pin)) = (fetched, chosen) {
        let put = slot.install(&turn, |stage| {
            copy_tree(&temp.path().join("x/mods"), &stage.join("mods"))?;
            if !complete(stage) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            std::fs::write(stage.join("version.txt"), format!("{}\r\n", pin.tag))?;
            if upstream {
                std::fs::write(stage.join("checked.txt"), pin.tag.as_bytes())?;
            }
            Ok(())
        });
        if put.is_ok() {
            let _ = remove(&slot.old);
            return Ok(Some(pin.tag));
        }
    }
    if !force && complete(&slot.live) {
        if upstream {
            mark_checked(&stamp);
        }
        return Ok(Some(current));
    }
    Ok(None)
}

#[cfg(test)]
pub fn set(base: &Base, ui: &dyn Ui, on: bool) -> Done<bool> {
    set_channel(base, ui, on, false)
}

pub fn set_channel(base: &Base, ui: &dyn Ui, on: bool, upstream: bool) -> Done<bool> {
    let previous = sha256(&directory(base, upstream).join("mods").join(FILES[0])).ok();
    if on && prepare(base, ui, upstream, false)?.is_none() {
        return Ok(false);
    }
    activate(base, ui, on, upstream, previous)
}

fn activate(
    base: &Base,
    ui: &dyn Ui,
    on: bool,
    upstream: bool,
    previous: Option<String>,
) -> Done<bool> {
    let turn = Turn::wait(base, ui)?;
    if (base.game_open)() {
        return Err(text!("addons.closeForKerosene").into());
    }
    let mods = base.mods();
    let from = directory(base, upstream).join("mods");
    let live = mods.join(FILES[0]);
    let known =
        [false, true].map(|mode| sha256(&directory(base, mode).join("mods").join(FILES[0])).ok());
    let is_ours = |hash: String| {
        known
            .iter()
            .flatten()
            .chain(previous.iter())
            .any(|h| h == &hash)
    };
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
    if !complete(&directory(base, upstream)) {
        return Ok(false);
    }
    if sha256(&live).is_ok_and(|hash| !is_ours(hash)) {
        keep(&live, &live.with_file_name("yours").join(FILES[0]))?;
    }
    let stock = from.join(FILES[1]);
    let rebuilt = base.root.join("kerosene-patched").join(FILES[1]);
    let menu = if !upstream
        && rebuilt.is_file()
        && !crate::files::is_link(&rebuilt)
        && channel::patch_allowed(
            upstream,
            &pins().kerosene.tag,
            &(base.product_version)(&stock),
            &(base.product_version)(&rebuilt),
        ) {
        rebuilt
    } else {
        stock
    };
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

/// Tools always refreshes explicitly. Play alone can reuse an offline copy.
pub fn update(base: &Base, ui: &dyn Ui, is_on: bool, upstream: bool) -> Done<Option<Text>> {
    if (base.game_open)() {
        return Err(text!("addons.closeForKerosene").into());
    }
    let previous = sha256(&directory(base, upstream).join("mods").join(FILES[0])).ok();
    let Some(tag) = prepare(base, ui, upstream, true)? else {
        let label = if upstream {
            "Latest upstream"
        } else {
            pins().kerosene.tag.as_str()
        };
        return Err(text!("pkg.menuFailed", label).into());
    };
    if is_on && !activate(base, ui, true, upstream, previous)? {
        return Err(text!("pkg.menuLocked").into());
    }
    let ready = text!("pkg.menuReady", &tag);
    if !upstream {
        ui.step(text!("addons.looking"), None);
        if let Some(release) = newest(base, ui)?
            && release.tag != tag
        {
            ui.say(
                Kind::Info,
                vec![ready, text!("addons.keroseneNewer", &release.tag)],
            );
            return Ok(None);
        }
    }
    Ok(Some(ready))
}
