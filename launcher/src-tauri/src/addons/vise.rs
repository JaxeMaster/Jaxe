//! VISE (MIT; github.com/letilav0/VISE): the mod menu and a script extender for Luau mods. Not shipped: fetched into
//! `vise\`, its newest release at most every few hours. Offline, slow or nothing newer: the copy in `vise\` stays in use.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::base::{Base, Download, Release, Web, github, latest_tag, limited, listed_sha, why};
use super::pins::{Pin, local, pins};
use super::place::{Slot, files_in, is_recent, mark_checked, read_word, remove};
use super::turn::Turn;
use super::vise_files::remove_loaders;
use crate::files::{TempDir, copy_tree, unzip};
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Ui};

/// A release has 20 MB; this only keeps a wrong one from filling the drive.
const LARGEST: u64 = 2 << 30;

pub fn dir(base: &Base) -> PathBuf {
    base.root.join("vise")
}

/// `Test-ViseTree`: whether a folder holds a whole copy (an antivirus tool takes single files out, and a copy can stop
/// halfway).
pub fn is_whole(dir: &Path) -> bool {
    pins()
        .vise
        .need
        .iter()
        .all(|file| dir.join(local(file)).is_file())
}

/// The release in `vise\`: its tag, empty when it is not known, `None` when there is no whole copy.
pub fn installed(base: &Base) -> Option<String> {
    is_whole(&dir(base)).then(|| read_word(&dir(base).join("version.txt")))
}

/// `Install-ViseTree`: puts an unpacked copy in the place of `vise\` as a whole. It is copied beside it and checked
/// first, so a copy that stops halfway, or an antivirus tool that takes a file out, leaves the installed one as it was.
pub fn install(base: &Base, ui: &dyn Ui, from: &Path, tag: &str) -> Done<bool> {
    let turn = Turn::wait(base, ui)?;
    if installed(base).is_some_and(|have| have.eq_ignore_ascii_case(tag)) {
        // Another launcher was faster.
        return Ok(true);
    }
    let slot = Slot::new(dir(base));
    let had = slot.live.exists();
    let result = slot.install(&turn, |new| {
        copy_tree(from, new)?;
        fs::write(new.join("version.txt"), format!("{tag}\r\n"))?;
        match is_whole(new) {
            true => Ok(()),
            false => Err(io::Error::other(
                "the copy is not whole (an antivirus tool?)",
            )),
        }
    });
    match &result {
        Ok(()) => {
            // Only now: the previous version's loaders can still be told by the files in the old folder.
            if had {
                remove_loaders(base, &slot.old);
            }
            let _ = remove(&slot.old);
        }
        Err(e) => base.note(&format!(" (install failed: {e})")),
    }
    Ok(result.is_ok())
}

/// What a look for VISE brought.
enum Found {
    Current,
    /// Unpacked in the folder, which goes when this does.
    New {
        tag: String,
        from: PathBuf,
        _temp: TempDir,
    },
    Failed(Text),
}

/// `$ViseFetch` for a release by its pinned hash.
fn fetch_pinned(web: &dyn Web, ui: &dyn Ui, pin: &Pin) -> Found {
    let tag = pin.url.rsplit('/').nth(1).unwrap_or_default().to_owned();
    unpacked(web, ui, tag, &pin.url, &pin.sha).unwrap_or_else(|e| Found::Failed(why(e)))
}

/// `$ViseFetch` for the newest release, checked against that release's `SHA256SUMS.txt`. It is only fetched when it is
/// not the one that is installed.
fn fetch_newest(web: &dyn Web, ui: &dyn Ui, have: Option<&str>) -> Found {
    let release = match newest_release(web) {
        Ok(release) => release,
        Err(e) => return Found::Failed(why(e.into())),
    };
    let tag = release.tag_name.clone();
    if have.is_some_and(|have| !have.is_empty() && have.eq_ignore_ascii_case(&tag)) {
        return Found::Current;
    }
    let is_bundle = |name: &str| {
        let name = name.to_ascii_lowercase();
        name.starts_with("vise-runner-bundle-") && name.ends_with("-windows-x64.zip")
    };
    let bundle = release.assets.iter().find(|a| is_bundle(&a.name));
    let (Some(bundle), Some(sums)) = (bundle, release.asset("SHA256SUMS.txt")) else {
        return Found::Failed(text!("addons.why.viseRelease", &tag));
    };
    let sums = match web.text(&sums.browser_download_url, 30) {
        Ok(sums) => sums,
        Err(e) => return Found::Failed(why(e.into())),
    };
    let Some(sha) = listed_sha(&sums, &bundle.name) else {
        return Found::Failed(text!("addons.why.viseSums", &tag));
    };
    unpacked(web, ui, tag, &bundle.browser_download_url, sha)
        .unwrap_or_else(|e| Found::Failed(why(e)))
}

fn newest_release(web: &dyn Web) -> io::Result<Release> {
    let repo = &pins().vise.repo;
    github(web, repo, "releases/latest", 15).or_else(|_| {
        let tag = latest_tag(web, repo, 15)?;
        let number = tag.strip_prefix('v').filter(|n| {
            n.contains('.')
                && n.split('.')
                    .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        });
        let number = number.ok_or_else(|| io::Error::other("no latest release found"))?;
        let bundle = format!("VISE-Runner-Bundle-{number}-windows-x64.zip");
        Ok(Release::by_tag(repo, &tag, &[&bundle, "SHA256SUMS.txt"]))
    })
}

fn unpacked(web: &dyn Web, ui: &dyn Ui, tag: String, url: &str, sha: &str) -> Done<Found> {
    let temp = TempDir::new("vise")?;
    let zip = temp.path().join("vise.zip");
    let file = Download {
        name: "VISE",
        url,
        sha,
    };
    web.file(ui, file, &zip, 60)?;
    let to = temp.path().join("x");
    unzip(&zip, &to, LARGEST)?;
    let core = files_in(&to)?
        .into_iter()
        .filter(|f| {
            f.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("vise_core.dll"))
        })
        .min_by_key(|f| f.components().count());
    let Some(core) = core else {
        return Ok(Found::Failed(text!("addons.why.viseCore")));
    };
    let from = to.join(core).parent().unwrap_or(&to).to_owned();
    Ok(Found::New {
        tag,
        from,
        _temp: temp,
    })
}

fn is_held_back(tag: &str) -> bool {
    pins()
        .vise
        .held_back
        .iter()
        .any(|held| held.eq_ignore_ascii_case(tag))
}

/// The release to use in place of one that is held back.
fn fetch_instead(web: Arc<dyn Web>, ui: &dyn Ui) -> Done<Option<Found>> {
    limited(ui, 45, move |ui| {
        fetch_pinned(&*web, ui, &pins().vise.instead)
    })
}

/// `Update-Vise`: the newest VISE, at most once in some hours, and once a launcher start. What happened is kept in the
/// note for the run's settings file.
fn update(base: &Base, ui: &dyn Ui) -> Done {
    if std::mem::replace(&mut base.session().vise_checked, true) {
        return Ok(());
    }
    look_for_newer(base, ui).inspect_err(|_| base.session().vise_checked = false)
}

fn look_for_newer(base: &Base, ui: &dyn Ui) -> Done {
    let have = installed(base);
    let name = match have.as_deref() {
        None => "not installed",
        Some("") => "of an unknown release",
        Some(tag) => tag,
    };
    base.session().vise_note = format!("VISE {name}");
    let stamp = dir(base).join("checked.txt");
    let held = have.as_deref().is_some_and(is_held_back);
    let hours = pins().vise.check_hours;
    if have.is_some() && !held && is_recent(&stamp, hours) {
        base.note(&format!(
            "; newer release looked for less than {hours} h ago"
        ));
        return Ok(());
    }
    // A newer VISE is not worth a long wait: the installed one is used.
    let mut found = if held {
        fetch_instead(base.web.clone(), ui)?
    } else {
        let (web, have) = (base.web.clone(), have.clone());
        limited(ui, 45, move |ui| fetch_newest(&*web, ui, have.as_deref()))?
    };
    if matches!(&found, Some(Found::New { tag, .. }) if is_held_back(tag)) {
        found = match &have {
            Some(have) if !have.is_empty() && !held => Some(Found::Current),
            _ => fetch_instead(base.web.clone(), ui)?,
        };
        base.note("; newest release held back (pause map slowdown)");
    }
    match found {
        None => base.note("; update check: no answer in time, installed copy used"),
        Some(Found::Current) => base.note("; update check: up to date"),
        Some(Found::Failed(why)) => {
            base.note(&format!("; update check failed: {}", why.english()));
        }
        Some(Found::New { tag, from, _temp }) => {
            if install(base, ui, &from, &tag)? {
                let how = match have.as_deref() {
                    None => "installed".to_owned(),
                    Some("") => "updated from an earlier copy".to_owned(),
                    Some(old) => format!("updated from {old}"),
                };
                base.session().vise_note = format!("VISE {tag}; {how}");
            } else {
                base.note("; update check: the new copy was not used");
            }
        }
    }
    if dir(base).exists() {
        mark_checked(&stamp);
    }
    Ok(())
}

/// `Get-Vise`: a whole copy in `vise\`, fetched if needed.
pub fn get(base: &Base, ui: &dyn Ui) -> Done<bool> {
    Slot::new(dir(base)).restore(base, ui, is_whole)?;
    update(base, ui)?;
    if is_whole(&dir(base)) {
        return Ok(true);
    }
    let web = base.web.clone();
    let found = limited(ui, 100, move |ui| {
        fetch_pinned(&*web, ui, &pins().vise.first)
    })?;
    let failed = match found {
        None => {
            base.note("; download: no answer in time");
            text!("addons.why.viseLate")
        }
        Some(Found::New { tag, from, _temp }) => {
            if install(base, ui, &from, &tag)? {
                base.session().vise_note = format!("VISE {tag}; installed");
                return Ok(true);
            }
            text!("addons.why.visePlace")
        }
        Some(Found::Failed(why)) => {
            base.note(&format!("; download failed: {}", why.english()));
            text!("addons.why.viseDownload", why)
        }
        // Only a look for the newest release says so.
        Some(Found::Current) => return Ok(false),
    };
    base.session().vise_why = Some(failed);
    Ok(false)
}
