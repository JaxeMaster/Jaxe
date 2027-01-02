//! Multiplayer: FasterMP, sixm's new name (GPL-3.0; github.com/traidy2222/sixm), in the build jaxe makes itself. Its
//! `sixm.dll` and `sixm_host.dll` come with every jaxe release and are fetched on first use into `sixm\`. They are in
//! `mods\` only while the option is on.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use super::base::{
    Base, Download, Release, Web, github, is_sha, latest_tag, limited, listed_sha, why,
};
use super::pins::{local, pins};
use super::place::{Slot, copy_file, files_in, read_word, remove, same_file};
use super::turn::Turn;
use crate::files::{TempDir, copy_tree, write_whole};
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Ui};

/// A tag of jaxe's own releases, `v2026.12.24.1`.
static OUR_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^v\d{4}\.").expect("a fixed pattern"));

fn dir(base: &Base) -> PathBuf {
    base.root.join("sixm")
}

fn is_whole(mods: &Path) -> bool {
    let need = &pins().sixm.need;
    need.iter().all(|file| mods.join(local(file)).is_file())
}

fn version(base: &Base) -> String {
    read_word(&dir(base).join("version.txt"))
}

enum Found {
    Current,
    New { tag: String, temp: TempDir },
}

/// What `Get-Sixm` runs in the background: both files from the newest release that has them.
fn fetch(web: &dyn Web, ui: &dyn Ui, have: Option<&str>) -> Done<Found> {
    let repo = &pins().sixm.repo;
    let files = ["sixm_host.dll", "sixm.dll"];
    let releases = github::<Vec<Release>>(web, repo, "releases?per_page=40", 20).or_else(|_| {
        let tag = latest_tag(web, repo, 20)?;
        if !OUR_TAG.is_match(&tag) || !tag.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(io::Error::other("no latest release found"));
        }
        let names = [files[0], files[1], "SHA256SUMS.txt"];
        Ok(vec![Release::by_tag(repo, &tag, &names)])
    })?;
    let release = releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .find(|r| files.iter().all(|f| r.asset(f).is_some()))
        .ok_or_else(|| text!("addons.why.sixmNone"))?;
    if have.is_some_and(|have| have.eq_ignore_ascii_case(&release.tag_name)) {
        return Ok(Found::Current);
    }
    let sums = match release.asset("SHA256SUMS.txt") {
        Some(sums) => web.text(&sums.browser_download_url, 60)?,
        None => String::new(),
    };
    let temp = TempDir::new("sixm")?;
    for (name, place) in files.iter().zip(&pins().sixm.need) {
        let Some(asset) = release.asset(name) else {
            continue;
        };
        // GitHub's own digest is the check when the release lists none for the file.
        let sha = listed_sha(&sums, name)
            .or(asset.sha())
            .filter(|sha| is_sha(sha))
            .ok_or_else(|| text!("addons.why.sixmSum", name))?;
        let to = temp.path().join(local(place));
        fs::create_dir_all(to.parent().unwrap_or(temp.path()))?;
        let file = Download {
            name: "FasterMP",
            url: &asset.browser_download_url,
            sha,
        };
        web.file(ui, file, &to, 300)?;
    }
    Ok(Found::New {
        tag: release.tag_name,
        temp,
    })
}

/// `Get-Sixm`: the newest build in `sixm\`. Whether there is one; when only the newest could not be had, the reason is
/// kept for `update`.
fn get(base: &Base, ui: &dyn Ui, fresh: bool) -> Done<bool> {
    let slot = Slot::new(dir(base).join("mods"));
    slot.restore(base, ui, is_whole)?;
    let have = is_whole(&slot.live);
    if std::mem::replace(&mut base.session().sixm_checked, true) && have && !fresh {
        return Ok(true);
    }
    let (web, tag) = (base.web.clone(), have.then(|| version(base)));
    let found = limited(ui, 360, move |ui| fetch(&*web, ui, tag.as_deref()))?;
    let reason = match found {
        Some(Ok(Found::Current)) => return Ok(true),
        Some(Ok(Found::New { tag, temp })) => {
            let turn = Turn::wait(base, ui)?;
            if is_whole(&slot.live) && version(base).eq_ignore_ascii_case(&tag) {
                // Another launcher was faster.
                return Ok(true);
            }
            match install(base, &turn, temp.path(), &tag) {
                Ok(()) => return Ok(true),
                Err(e) => why(e.into()),
            }
        }
        Some(Err(stop)) => why(stop),
        None => text!("addons.why.late"),
    };
    base.session().sixm_why = Some(reason);
    Ok(have)
}

fn install(base: &Base, turn: &Turn, from: &Path, tag: &str) -> io::Result<()> {
    let slot = Slot::new(dir(base).join("mods"));
    slot.install(turn, |new| {
        copy_tree(from, new)?;
        match is_whole(new) {
            true => Ok(()),
            false => Err(io::ErrorKind::NotFound.into()),
        }
    })?;
    let _ = remove(&slot.old);
    let version = dir(base).join("version.txt");
    write_whole(&version, format!("{tag}\r\n").as_bytes())
}

/// `Set-Sixm`: multiplayer into `mods\` or out of it. Whether it is in.
pub fn set(base: &Base, ui: &dyn Ui, on: bool) -> Done<bool> {
    let mods = base.mods();
    let is_ready = on && get(base, ui, false)?;
    let _turn = Turn::wait(base, ui)?;
    if !is_ready {
        // Its host goes, so nothing of it loads; its settings and logs in mods\ stay.
        let _ = remove(&mods.join("sixm_host.dll"));
        return Ok(false);
    }
    let from = dir(base).join("mods");
    for path in files_in(&from)? {
        let (new, live) = (from.join(&path), mods.join(&path));
        // A newer sixm.dll that an update in the game put there is kept.
        let is_newer = path == local(r"sixm\sixm.dll")
            && match (modified(&live), modified(&new)) {
                (Some(live), Some(new)) => live > new,
                _ => false,
            };
        if !is_newer && !same_file(&new, &live) {
            let _ = copy_file(&new, &live, true);
        }
    }
    Ok(true)
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

/// `Update-Sixm`: Tools, Update Multiplayer.
pub fn update(base: &Base, ui: &dyn Ui, is_on: bool) -> Done<Option<Text>> {
    if (base.game_open)() {
        ui.say(Kind::Warning, vec![text!("addons.closeForMultiplayer")]);
        return Ok(None);
    }
    base.session().sixm_why = None;
    let have = get(base, ui, true)?;
    let reason = base.session().sixm_why.take();
    let version = version(base);
    let problem = match reason {
        Some(why) if have => Some(text!("addons.sixmStays", why, &version)),
        Some(why) => Some(text!("addons.sixmFailed", why)),
        None if have => None,
        None => Some(text!("addons.sixmFailed", text!("addons.why.offline"))),
    };
    if let Some(problem) = problem {
        ui.say(Kind::Warning, vec![problem]);
        return Ok(None);
    }
    let live = base.mods().join("sixm").join("sixm.dll");
    if live.exists() {
        let _turn = Turn::wait(base, ui)?;
        let new = dir(base).join("mods").join("sixm").join("sixm.dll");
        let _ = copy_file(&new, &live, true);
    }
    if is_on {
        set(base, ui, true)?;
    }
    Ok(Some(text!("addons.sixmUpdated", &version)))
}

/// `Remove-OldSixm`: the official build from before jaxe shipped its own (its tag is not one of jaxe's releases) cannot
/// join servers with jaxe's build. Only its files and the download go; its settings and logs stay.
pub fn remove_old(base: &Base) {
    let live = base.mods().join("sixm").join("sixm.dll");
    let is_old = || {
        let tag = version(base);
        !OUR_TAG.is_match(&tag) && (!tag.is_empty() || live.exists())
    };
    if !is_old() || (base.game_open)() {
        return;
    }
    // Another launcher may just have put the right one there. While it still does, there is a next time.
    let turn = Turn::take(base);
    if turn.is_none() || !is_old() {
        return;
    }
    for old in [
        dir(base).join("mods"),
        dir(base).join("version.txt"),
        live.clone(),
        base.mods().join("sixm_host.dll"),
    ] {
        let _ = remove(&old);
    }
}
