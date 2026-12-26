//! Community mods with a switch each on the Mods page. Nothing of them is shipped but the two that are on by default: a
//! mod is fetched from its author's own GitHub release, checked against the SHA-256 GitHub lists for the file, and kept
//! in `addons\<key>\files`. Its files are in `mods\` or `bin\` only while its switch is on.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::base::{Base, Download, Release, Web, github, limited, why};
use super::mod_files::{unpack, unpack_one};
use super::pins::{Mod, pins};
use super::place::{
    Slot, copy_file, files_in, is_recent, keep, mark_checked, read_word, remove, same_file,
};
use super::turn::Turn;
use crate::files::{TempDir, move_new, sha256, write_whole};
use crate::settings::Settings;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Question, Stop, Ui};

pub fn find(key: &str) -> Option<&'static Mod> {
    pins().mods.iter().find(|m| m.key == key)
}

pub fn dir(base: &Base, m: &Mod) -> PathBuf {
    base.root.join("addons").join(&m.key)
}

/// Puts a mod's files back where an update was cut off between its two renamings.
fn restore(base: &Base, ui: &dyn Ui, m: &Mod) -> Done {
    Slot::new(dir(base, m).join("files")).restore(base, ui, Path::is_dir)
}

/// Which files a release has, in `addons\<key>\files.json`. The PowerShell launcher neither writes nor reads it: it is
/// for the release that it names only.
#[derive(Default, Deserialize, Serialize)]
struct Listed {
    tag: String,
    files: Vec<PathBuf>,
}

/// What there is in `addons\<key>`.
enum Copy {
    None,
    /// This release, without some or all of its files: an antivirus tool takes single ones out.
    Broken(String),
    Whole(String),
}

fn installed(base: &Base, m: &Mod) -> Copy {
    let dir = dir(base, m);
    let (tag, files) = (read_word(&dir.join("version.txt")), dir.join("files"));
    if tag.is_empty() || !files.is_dir() {
        return Copy::None;
    }
    let listed = fs::read(dir.join("files.json")).unwrap_or_default();
    let listed: Listed = serde_json::from_slice(&listed).unwrap_or_default();
    let is_whole = match listed.tag == tag {
        true => listed.files.iter().all(|file| files.join(file).is_file()),
        false => files_in(&files).is_ok_and(|files| !files.is_empty()),
    };
    match is_whole {
        true => Copy::Whole(tag),
        false => Copy::Broken(tag),
    }
}

/// `Get-AddonVersion`: the installed release, empty when there is none or not all of it.
pub fn version(base: &Base, m: &Mod) -> String {
    match installed(base, m) {
        Copy::Whole(tag) => tag,
        _ => String::new(),
    }
}

/// Whether there is anything to delete, also of a copy that misses some of its files.
pub fn is_there(base: &Base, m: &Mod) -> bool {
    !matches!(installed(base, m), Copy::None)
}

/// `Test-AddonIn`: whether any file of the mod is where the game loads it.
fn is_in(base: &Base, m: &Mod) -> bool {
    let from = dir(base, m).join("files");
    let files = files_in(&from).unwrap_or_default();
    files
        .iter()
        .any(|file| same_file(&from.join(file), &base.root.join(file)))
}

/// `Set-Addon`: puts one mod's files in place, or takes out those that are still as installed. Settings the player
/// changed stay. A different copy of a program file that was there already (installed by hand) is moved to
/// `addons\<key>\yours`. Only in the launcher's turn.
pub fn set(base: &Base, _: &Turn, m: &Mod, on: bool) -> bool {
    let from = dir(base, m).join("files");
    if !from.is_dir() {
        return !on;
    }
    let Ok(files) = files_in(&from) else {
        return false;
    };
    let mut ok = true;
    for file in files {
        let (new, live) = (from.join(&file), base.root.join(&file));
        let same = same_file(&new, &live);
        let result = match on {
            true if same => Ok(()),
            true => put_in(&new, &live, &dir(base, m).join("yours").join(&file)),
            false if same => remove(&live),
            false => Ok(()),
        };
        ok &= result.is_ok();
    }
    if !on {
        for script in &m.made {
            ok &= remove(&base.bin().join("scripts").join(script)).is_ok();
        }
    }
    ok
}

fn put_in(new: &Path, live: &Path, yours: &Path) -> io::Result<()> {
    let is_settings = new.extension().is_some_and(|e| {
        ["ini", "cfg", "json", "txt"]
            .iter()
            .any(|s| e.eq_ignore_ascii_case(s))
    });
    let mut kept = None;
    // A folder of the player's with this name is left alone, and the mod's file has no place.
    if live.is_file() {
        if is_settings {
            return Ok(());
        }
        kept = Some(keep(live, yours)?);
    }
    fs::create_dir_all(live.parent().unwrap_or(live))?;
    // Big files are linked, not stored twice. A copy where the drive has no links.
    let is_big = !is_settings && fs::metadata(new)?.len() > 1 << 20;
    if is_big && fs::hard_link(new, live).is_ok() {
        return Ok(());
    }
    copy_file(new, live, false).inspect_err(|_| {
        if let Some(kept) = kept {
            let _ = move_new(&kept, live);
        }
    })
}

/// A release's file that can be checked.
struct Offer {
    tag: String,
    name: String,
    url: String,
    sha: String,
}

/// `$AddonCheck`: the newest release's file.
fn newest(web: &dyn Web, m: &Mod) -> Result<Offer, Text> {
    let name = regex::RegexBuilder::new(&m.asset)
        .case_insensitive(true)
        .build()
        .map_err(|e| why(io::Error::other(e).into()))?;
    let releases: Vec<Release> =
        github(web, &m.repo, "releases?per_page=10", 15).map_err(|e| why(e.into()))?;
    releases
        .iter()
        .filter(|r| !r.draft && (!r.prerelease || m.pre))
        .flat_map(|r| r.assets.iter().map(move |a| (r, a)))
        .find_map(|(r, a)| {
            let sha = a.sha().filter(|_| name.is_match(&a.name))?;
            Some(Offer {
                tag: r.tag_name.clone(),
                name: a.name.clone(),
                url: a.browser_download_url.clone(),
                sha: sha.to_owned(),
            })
        })
        .ok_or_else(|| text!("addons.why.modFile"))
}

/// `Install-Addon`: installs a mod, or its newer release. The inner error is why not. An installed copy stays when
/// anything fails. `pinned` takes the release Jaxe was tested with, where there is one.
pub(super) fn install(
    base: &Base,
    ui: &dyn Ui,
    m: &'static Mod,
    pinned: bool,
) -> Done<Result<(), Text>> {
    let mut packed = None;
    let offer = if let Some(pin) = m.pin.as_ref().filter(|_| pinned) {
        let zip = base
            .root
            .join("preinstalled")
            .join(format!("{}.zip", m.key));
        packed = Some((zip, &pin.packed)).filter(|(zip, _)| zip.is_file());
        Offer {
            tag: pin.tag.clone(),
            name: pin.name.clone(),
            url: pin.url.clone(),
            sha: pin.sha.clone(),
        }
    } else {
        let web = base.web.clone();
        match limited(ui, 25, move |_| newest(&*web, m))? {
            None => return Ok(Err(text!("addons.why.github"))),
            Some(Err(why)) => return Ok(Err(why)),
            Some(Ok(offer)) => offer,
        }
    };
    let (dir, have) = (dir(base, m), version(base, m));
    let tag = offer.tag.clone();
    if have != tag {
        let (web, folder) = (base.web.clone(), base.root.join("addons"));
        let fetched = limited(ui, 3600, move |ui| -> Done<TempDir> {
            // On the same drive, so that gigabytes are not written twice.
            let temp = TempDir::inside(&folder, &m.key)?;
            fetch(&*web, ui, m, &offer, packed, temp.path())?;
            Ok(temp)
        })?;
        let temp = match fetched {
            None => return Ok(Err(text!("addons.why.unfinished"))),
            Some(Err(Stop::Cancelled)) => return Err(Stop::Cancelled),
            Some(Err(stop)) => return Ok(Err(why(stop))),
            Some(Ok(temp)) => temp,
        };
        if (base.game_open)() {
            return Ok(Err(text!("addons.why.gameOpen")));
        }
        let turn = Turn::wait(base, ui)?;
        // What another launcher installed meanwhile is no older than the pinned release.
        let now = version(base, m);
        if now != tag && (now.is_empty() || !pinned) {
            let put = replace(base, &turn, m, &temp.path().join("files"));
            if let Err(why) = put.and_then(|files| note(&dir, tag, files)) {
                return Ok(Err(why));
            }
        }
    }
    mark_checked(&dir.join("checked.txt"));
    Ok(Ok(()))
}

/// Puts `new` in the place of the mod's files, the old ones out of the game first, and says which files it has.
fn replace(base: &Base, turn: &Turn, m: &Mod, new: &Path) -> Result<Vec<PathBuf>, Text> {
    let was_in = is_in(base, m);
    let slot = Slot::new(dir(base, m).join("files"));
    let result = if !set(base, turn, m, false) {
        Err(text!("addons.why.inUse"))
    } else {
        let put = files_in(new).and_then(|files| {
            slot.install(turn, |to| {
                fs::remove_dir(to)?;
                fs::rename(new, to)
            })?;
            Ok(files)
        });
        put.map_err(|e| why(e.into()))
    };
    if result.is_ok() {
        let _ = remove(&slot.old);
    } else if was_in {
        set(base, turn, m, true);
    }
    result
}

/// Notes which release is installed.
fn note(dir: &Path, tag: String, files: Vec<PathBuf>) -> Result<(), Text> {
    let write = || -> io::Result<()> {
        let listed = serde_json::to_vec(&Listed {
            tag: tag.clone(),
            files,
        })?;
        write_whole(&dir.join("files.json"), &listed)?;
        write_whole(&dir.join("version.txt"), tag.as_bytes())
    };
    write().map_err(|e| why(e.into()))
}

/// `$AddonFetch`: the offered file, checked, with only the mapped files unpacked into `to\files`.
fn fetch(
    web: &dyn Web,
    ui: &dyn Ui,
    m: &Mod,
    offer: &Offer,
    packed: Option<(PathBuf, &String)>,
    to: &Path,
) -> Done {
    let (files, download) = (to.join("files"), to.join("download"));
    fs::create_dir_all(&files)?;
    let from = match packed {
        Some((zip, sha)) => {
            if !sha256(&zip)?.eq_ignore_ascii_case(sha) {
                return Err(text!("addons.why.checksum").into());
            }
            zip
        }
        None => {
            let file = Download {
                name: &m.name,
                url: &offer.url,
                sha: &offer.sha,
            };
            web.file(ui, file, &download, 60)?;
            download
        }
    };
    let count = if offer.name.to_ascii_lowercase().ends_with(".zip") {
        ui.step(text!("addons.unpacking", &m.name), None);
        unpack(ui, &m.map, &from, &files)?
    } else {
        unpack_one(&m.map, &offer.name, &from, &files)?
    };
    match count {
        0 => Err(text!("addons.why.packed").into()),
        _ => Ok(()),
    }
}

/// Why a mod whose switch is on stays out of the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Out {
    Off,
    Multiplayer,
    Benchmark,
    App,
    Vise,
    Mods,
}

impl Out {
    pub fn text(self) -> Text {
        match self {
            Self::Off => text!("addons.out.off"),
            Self::Multiplayer => text!("addons.out.multiplayer"),
            Self::Benchmark => text!("addons.out.benchmark"),
            Self::App => text!("addons.out.spotify"),
            Self::Vise => text!("addons.out.vise"),
            Self::Mods => text!("addons.out.mods"),
        }
    }
}

/// What decides about all mods of one start.
#[derive(Clone, Copy)]
pub struct Start<'a> {
    pub settings: &'a Settings,
    pub bench: bool,
    /// VISE's files are in place.
    pub vise_in: bool,
}

/// `Get-AddonBlock`, with the switch itself.
pub fn stays_out(base: &Base, m: &Mod, start: Start) -> Option<Out> {
    let s = start.settings;
    let needs_vise = m.vise == "Needed";
    [
        (!s.on(&m.key), Out::Off),
        (s.on("Multiplayer"), Out::Multiplayer),
        (start.bench, Out::Benchmark),
        (
            m.app.as_ref().is_some_and(|app| !(base.has_app)(app)),
            Out::App,
        ),
        (needs_vise && !start.vise_in, Out::Vise),
        (!needs_vise && s.is("Mods", "Off"), Out::Mods),
    ]
    .into_iter()
    .find_map(|(is_so, out)| is_so.then_some(out))
}

/// `Set-Addons`: before the game starts, every mod in or out. `Err(Stop::Cancelled)` when the player chose not to start
/// without a mod their save needs.
pub fn set_all(base: &Base, ui: &dyn Ui, start: Start) -> Done {
    for m in &pins().mods {
        restore(base, ui, m)?;
        let Some(loses) = m.loses.as_ref().filter(|_| is_in(base, m)) else {
            continue;
        };
        let Some(out) = stays_out(base, m, start) else {
            continue;
        };
        // No is the first button: it is what Enter and `-NoGui` take, and nothing is lost by it.
        let answer = ui.ask(Question {
            kind: Kind::Warning,
            lines: vec![
                text!("addons.losesOut", &m.name, out.text()),
                text!("addons.losesWhat", loses),
                text!("addons.losesAsk"),
            ],
            buttons: vec![text!("ui.btn.No"), text!("ui.btn.Yes")],
        });
        if answer != Some(1) {
            return Err(Stop::Cancelled);
        }
    }
    let mut said = vec![];
    for m in &pins().mods {
        said.extend(set_one(base, ui, m, start)?);
    }
    if !said.is_empty() {
        said.insert(0, text!("addons.notInStart"));
        ui.say(Kind::Warning, said);
    }
    ui.check()
}

/// `set` in a turn of its own, which a mod that is not installed does not need.
fn set_files(base: &Base, ui: &dyn Ui, m: &Mod, on: bool) -> Done<bool> {
    if !dir(base, m).join("files").is_dir() {
        return Ok(!on);
    }
    Ok(set(base, &Turn::wait(base, ui)?, m, on))
}

/// One mod in or out, and what the player should know about it.
fn set_one(base: &Base, ui: &dyn Ui, m: &'static Mod, start: Start) -> Done<Option<Text>> {
    if let Some(out) = stays_out(base, m, start) {
        if !set_files(base, ui, m, false)? {
            return Ok(Some(text!("addons.notTakenOut", &m.name)));
        }
        let expected = matches!(out, Out::Off | Out::Multiplayer | Out::Benchmark);
        let tell = m.pin.is_none() && !expected;
        return Ok(tell.then(|| text!("addons.modOut", &m.name, out.text())));
    }
    let have = installed(base, m);
    let is_due = || !is_recent(&dir(base, m).join("checked.txt"), pins().mod_check_hours);
    let (fetch, pinned) = match &have {
        Copy::None => (true, true),
        // Not at every start: the antivirus tool may take the same file out again.
        Copy::Broken(tag) => (is_due(), m.pin.as_ref().is_some_and(|pin| pin.tag == *tag)),
        Copy::Whole(_) => (start.settings.on("AddAutoUpdate") && is_due(), false),
    };
    // One that is on by default is not worth a message at every start.
    let tell = m.pin.is_none();
    if fetch {
        let result = install(base, ui, m, pinned)?;
        if let (Copy::None, Err(why)) = (&have, result) {
            return Ok(tell.then(|| text!("addons.modNotInstalled", &m.name, why)));
        }
    }
    if !set_files(base, ui, m, true)? {
        return Ok(Some(text!("addons.notPutIn", &m.name)));
    }
    let is_broken = tell && matches!(installed(base, m), Copy::Broken(_));
    Ok(is_broken.then(|| text!("addons.modBroken", &m.name)))
}

/// `Update-Addon`: the row's button, and turning a mod on for the first time.
pub fn update(
    base: &Base,
    ui: &dyn Ui,
    m: &'static Mod,
    settings: &Settings,
) -> Done<Option<Text>> {
    let name = &m.name;
    if (base.game_open)() {
        ui.say(Kind::Warning, vec![text!("addons.closeForMod", name)]);
        return Ok(None);
    }
    restore(base, ui, m)?;
    let had = version(base, m);
    ui.step(text!("addons.modLooking", name), None);
    if let Err(why) = install(base, ui, m, false)? {
        let failed = match had.is_empty() {
            true => text!("addons.modNotInstalled", name, why),
            false => text!("addons.modNotUpdated", name, why),
        };
        ui.say(Kind::Warning, vec![failed]);
        return Ok(None);
    }
    let now = version(base, m);
    let done = match had == now {
        true => text!("addons.modNewest", name, &now),
        false => text!("addons.modInstalled", name, &now),
    };
    let start = Start {
        settings,
        bench: false,
        vise_in: settings.on("ModMenu"),
    };
    Ok(Some(match stays_out(base, m, start) {
        None => done,
        Some(Out::Off) => text!("addons.sentences", done, text!("addons.turnOn")),
        Some(out) => text!(
            "addons.sentences",
            done,
            text!("addons.outForNow", out.text())
        ),
    }))
}
