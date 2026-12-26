//! VISE in `bin\`, where the game finds it: its proxy `xinput1_4.dll` lies beside the engine only while the option is on.
//! Its own keyboard layer (vise-mnk) and sample plugin stay out: jaxe maps the keyboard.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use regex::bytes::Regex;
use serde_json::Value;

use super::base::Base;
use super::pins::{local, pins};
use super::place::{copy_file, keep, merge, remove};
use super::turn::Turn;
use super::{vise, vise_menu};
use crate::files::{is_link, sha256, write_whole};
use crate::text;
use crate::ui::{Done, Ui};

/// Both names can belong to another mod, so each file is looked at by itself.
const LOADERS: [&str; 2] = ["xinput1_4.dll", "vise_core.dll"];
/// The files that are VISE's own, and the folder they are in.
const FILES: [(&str, &str); 7] = [
    ("", "xinput1_4.dll"),
    ("", "vise_core.dll"),
    ("", "ViceHook.dll"),
    ("", "vise-bundle.json"),
    ("plugins", "vise-luau.asi"),
    ("plugins", "vise-menu.asi"),
    ("plugins", "vise-vfs.asi"),
];
/// Not wanted: its sample trainer (F4-F11 and Page Up/Down quick actions: F10 teleported to the waypoint) and the
/// reminder (a log line a second).
const SAMPLES: [&str; 2] = ["vise_trainer.luau", "reminder.luau"];

fn patched(base: &Base, file: &str) -> std::path::PathBuf {
    base.root.join("vise-patched").join(file)
}

/// Without the rebuilt core the mod menu stays out while multiplayer is on: together they crashed at start.
pub fn works_with_multiplayer(base: &Base) -> bool {
    patched(base, "vise_core.dll").is_file()
}

/// `Test-ViseLoader`: whether a file in `bin` with this hash is one the launcher put there. A matching core says nothing
/// about the proxy.
fn is_ours(base: &Base, name: &'static str, hash: &str, bundle: &Path) -> bool {
    base.session().loaders.get(name).is_some_and(|h| h == hash)
        || sha256(&bundle.join(name)).is_ok_and(|h| h == hash)
        || name == "vise_core.dll" && sha256(&patched(base, name)).is_ok_and(|h| h == hash)
}

/// `Remove-ViseLoaders`: takes them out of `bin` where they are the launcher's.
pub fn remove_loaders(base: &Base, bundle: &Path) {
    for name in LOADERS {
        let path = base.bin().join(name);
        if is_link(&path) || !path.is_file() {
            continue;
        }
        let result = sha256(&path).and_then(|hash| match is_ours(base, name, &hash, bundle) {
            true => remove(&path),
            false => Ok(()),
        });
        if result.is_err() {
            base.session().vise_remove_failed = true;
            base.note(&format!("; could not verify or remove {name}"));
        }
    }
}

/// The bundle actually put in bin this start. A release tag or a leftover plugin tells us neither.
#[derive(Default)]
pub struct Active {
    version: Vec<u32>,
    pub luau: bool,
}

impl Active {
    pub fn meets(&self, minimum: &[u32]) -> bool {
        self.version.as_slice() >= minimum
    }
}

// As with PowerShell's [version], a missing or invalid component cannot qualify a bundle.
fn version_parts(value: &str) -> Vec<u32> {
    let parts: Result<Vec<_>, _> = value.split('.').map(str::parse::<u32>).collect();
    match parts {
        Ok(parts)
            if (2..=4).contains(&parts.len()) && parts.iter().all(|n| *n <= i32::MAX as u32) =>
        {
            parts
        }
        _ => vec![],
    }
}

/// `Set-Vise`: the menu into `bin` or out of it. Whether it is in.
pub fn set(base: &Base, ui: &dyn Ui, on: bool) -> Done<bool> {
    set_for_play(base, ui, on, false)
}

pub fn set_for_play(base: &Base, ui: &dyn Ui, on: bool, multiplayer: bool) -> Done<bool> {
    {
        let mut session = base.session();
        session.vise_conflict = None;
        session.active_vise = Active::default();
        session.vise_remove_failed = false;
    }
    let bundle = vise::dir(base);
    let is_ready = on && vise::get(base, ui)?;
    let _turn = Turn::wait(base, ui)?;
    if !is_ready {
        // Files that are not known, settings and scripts stay as they are.
        remove_loaders(base, &bundle);
        return Ok(false);
    }
    // Both names are looked at before anything is copied.
    let mut loaders = HashMap::new();
    for name in LOADERS {
        match known_loader(base, name, &bundle) {
            Ok(None) => {}
            Ok(Some(hash)) => {
                loaders.insert(name, hash);
            }
            Err(_) => {
                {
                    let mut session = base.session();
                    session.vise_why = Some(text!("msg.viseConflict", name));
                    session.vise_conflict = Some(name);
                }
                remove_loaders(base, &bundle);
                return Ok(false);
            }
        }
    }
    let version = fs::read(bundle.join("vise-bundle.json"))
        .ok()
        .and_then(|text| {
            let json = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
            serde_json::from_slice::<Value>(json).ok()
        })
        .and_then(|all| Some(all["version"].as_str()?.to_owned()))
        .unwrap_or_default();
    // A patch for another bundle cannot make the unpatched core safe for multiplayer.
    let patch = version == "0.4.0" && works_with_multiplayer(base);
    if multiplayer && !patch {
        remove_loaders(base, &bundle);
        base.session().vise_why = Some(text!("msg.visePatchMismatch"));
        base.note("; skipped for multiplayer");
        return Ok(false);
    }
    let (active, bad) = copy_files(base, &bundle, &mut loaders, &version, patch);
    // Only checked hashes: a later repair in this session still knows the loaders when their source is gone.
    base.session().loaders = loaders;
    if !bad.is_empty() {
        remove_loaders(base, &bundle);
        let why = text!("addons.why.viseCopy", &bad.join("; "));
        base.note(&format!("; not used: {}", why.english()));
        base.session().vise_why = Some(why);
        return Ok(false);
    }
    base.session().active_vise = active;
    vise_menu::initialize(base);
    copy_extras(base, &bundle);
    if let Err(e) = enable_overlay(&base.bin().join("vise.ini")) {
        base.note(&format!("; vise.ini not changed: {e}"));
    }
    Ok(true)
}

/// The hash of a loader that is in `bin` already, an error when it is not the launcher's.
fn known_loader(base: &Base, name: &'static str, bundle: &Path) -> io::Result<Option<String>> {
    let path = base.bin().join(name);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(m) if !m.is_file() => return Err(io::ErrorKind::InvalidData.into()),
        Ok(_) => {}
    }
    let hash = sha256(&path)?;
    match is_ours(base, name, &hash, bundle) {
        true => Ok(Some(hash)),
        false => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// Copies every file and says which ones failed (a file the previous game still holds, or one an antivirus tool took
/// out, used to stay behind silently: an old core with a new menu, or a proxy with no core).
fn copy_files(
    base: &Base,
    bundle: &Path,
    loaders: &mut HashMap<&'static str, String>,
    version: &str,
    patch: bool,
) -> (Active, Vec<String>) {
    let mut bad = vec![];
    let mut active = Active {
        version: version_parts(version),
        luau: false,
    };
    for (folder, name) in FILES {
        let place = Path::new(folder).join(name);
        // Each rebuilt file goes with its own bundle only.
        let from = match (name, version) {
            ("vise-menu.asi", "0.6.0") if patched(base, "vise-menu-0.6.0.asi").is_file() => {
                patched(base, "vise-menu-0.6.0.asi")
            }
            ("vise_core.dll", _) if patch => patched(base, name),
            _ => bundle.join(&place),
        };
        if !from.is_file() {
            // A file can go missing after the copy was checked.
            let need = pins().vise.need.iter().find(|n| local(n) == place);
            bad.extend(need.map(|need| format!("{need} (missing)")));
            continue;
        }
        let is_loader = LOADERS.contains(&name);
        let previous = loaders.get(name).map(String::as_str);
        match copy_one(&from, &base.bin().join(&place), is_loader, previous) {
            Ok(hash) if is_loader => {
                loaders.insert(name, hash);
            }
            Ok(_) if name == "vise-luau.asi" => active.luau = true,
            Ok(_) => {}
            Err(e) => bad.push(format!("{name} ({e})")),
        }
    }
    (active, bad)
}

/// Copies one file and returns its hash once it is right at its new place.
fn copy_one(from: &Path, to: &Path, is_loader: bool, previous: Option<&str>) -> io::Result<String> {
    let hash = sha256(from)?;
    let there = || sha256(to).ok();
    if is_loader {
        if previous != Some(&hash) {
            // Only a loader that was looked at is replaced, never a file that came since.
            if previous.is_some() && there().as_deref() == previous {
                remove(to)?;
            }
            copy_file(from, to, false)?;
        }
    } else if there().as_ref() != Some(&hash) {
        copy_file(from, to, true)?;
    }
    match there().as_ref() == Some(&hash) {
        true => Ok(hash),
        false => Err(io::Error::other("differs after the copy")),
    }
}

/// What the menu works with. A part that cannot be copied does not keep it from working.
fn copy_extras(base: &Base, bundle: &Path) {
    let bin = base.bin();
    let _ = copy_file(&bundle.join("vise.ini"), &bin.join("vise.ini"), false);
    for folder in ["profiles", "licenses"] {
        let _ = merge(&bundle.join(folder), &bin.join(folder), true, &[]);
    }
    // The menu's languages (VISE 0.7 and newer) and its scripts: the player's own files are never overwritten.
    let plugins = Path::new("plugins").join("locales");
    let _ = merge(&bundle.join(&plugins), &bin.join(&plugins), false, &[]);
    let scripts = bin.join("scripts");
    let skip = ["examples", SAMPLES[0], SAMPLES[1]];
    let _ = merge(&bundle.join("scripts"), &scripts, false, &skip);
    let _ = fs::create_dir_all(&scripts);
    for sample in SAMPLES {
        let live = scripts.join(sample);
        let theirs = sha256(&bundle.join("scripts").join(sample)).ok();
        match sha256(&live) {
            Ok(hash) if Some(&hash) == theirs.as_ref() => drop(remove(&live)),
            // An older release's, or a script of the player's with this name.
            Ok(_) => drop(keep(&live, &bin.join("yours").join("scripts").join(sample))),
            Err(_) => {}
        }
    }
}

/// VISE's overlay and its look for changed scripts are on unless the player set them. The rest of the file stays byte
/// for byte.
fn enable_overlay(ini: &Path) -> io::Result<()> {
    let old = match fs::read(ini) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        text => text?,
    };
    if old.contains(&0) {
        return Err(io::Error::other("not a UTF-8 file"));
    }
    let mut text = old.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&old).to_vec();
    let mut changed = false;
    for (key, value) in [
        ("enable_overlay", "true"),
        ("enable_luau_watch", "true"),
        ("max_scripts", "64"),
    ] {
        if pattern(&format!(r"(?im)^[ \t]*{key}[ \t]*="))?.is_match(&text) {
            continue;
        }
        let line = format!("{key} = {value}\r\n");
        let section = pattern(r"(?im)^\[vise\][ \t]*(\r?\n|$)")?;
        match section
            .find(&text)
            .map(|m| (m.end(), m.as_bytes().ends_with(b"\n")))
        {
            Some((at, true)) => drop(text.splice(at..at, line.bytes())),
            Some((at, false)) => drop(text.splice(at..at, format!("\r\n{line}").bytes())),
            None => drop(text.splice(0..0, format!("[vise]\r\n{line}").bytes())),
        }
        changed = true;
    }
    if changed {
        write_whole(ini, &text)
    } else {
        Ok(())
    }
}

fn pattern(text: &str) -> io::Result<Regex> {
    Regex::new(text).map_err(io::Error::other)
}

/// `Get-ViseInfo`: one line for the run's settings file. Which VISE the game was started with (its release, and the
/// first digits of the hash of the core and the menu in `bin`), and what the look for a newer one found.
pub fn info(base: &Base, deployed: bool) -> String {
    let hash = |file: &str| match sha256(&base.bin().join(local(file))) {
        Ok(hash) => hash[..12].to_owned(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => "missing".to_owned(),
        Err(_) => "unreadable".to_owned(),
    };
    let (note, conflict) = {
        let session = base.session();
        (session.vise_note.clone(), session.vise_conflict)
    };
    let status = match conflict {
        _ if deployed => format!("menu key: {}", vise_menu::logged(base)),
        Some(file) => format!(r"conflict in bin\{file}; deployment failed"),
        None => "deployment failed".to_owned(),
    };
    format!(
        r"vise: {note}; {status}; in bin\: vise_core.dll {}, vise-menu.asi {}; its own log is bin\vise.log",
        hash("vise_core.dll"),
        hash(r"plugins\vise-menu.asi"),
    )
}
