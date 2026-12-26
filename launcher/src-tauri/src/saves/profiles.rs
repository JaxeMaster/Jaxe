//! Save profiles: independent saves and backups, each in a folder of its own that is named by an id. Only the id is
//! used in paths, so a rename cannot move a save, a backup or a recovery snapshot.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use super::tree::{self, Links, Stage};
use super::{Place, closed};
use crate::files::{is_link, patiently};
use crate::install::Install;
use crate::text;
use crate::ui::{Done, Ui};

pub const DEFAULT: &str = "default";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub data: PathBuf,
    pub backups: PathBuf,
}

/// `$IdentityHome`.
fn home(install: &Install) -> PathBuf {
    install.shared().join("save-identities")
}

fn is_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9'))
}

fn is_name(text: &str) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern =
        PATTERN.get_or_init(|| Regex::new(r"^[\p{L}\p{N} _.-]{1,24}$").expect("a valid pattern"));
    // .NET looks at UTF-16 units, of which none beyond this is a letter.
    pattern.is_match(text) && text.chars().all(|c| c <= '\u{ffff}')
}

/// A record of one line. `None` when there is no such file.
fn record(path: &Path) -> io::Result<Option<String>> {
    match patiently(|| fs::read(path)) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            Ok(Some(text.trim_start_matches('\u{feff}').trim().to_owned()))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// `Get-ActiveIdentity`. Empty when the record cannot be read: that is no reason to play with the default's saves.
pub fn active_id(install: &Install) -> String {
    match record(&home(install).join("active.txt")) {
        Ok(Some(id)) => id,
        Ok(None) => DEFAULT.to_owned(),
        Err(_) => String::new(),
    }
}

fn profile(install: &Install, id: &str, name: String) -> Profile {
    let folder = match id {
        DEFAULT => install.shared(),
        id => home(install).join(id),
    };
    Profile {
        id: id.to_owned(),
        name,
        data: folder.join("data"),
        backups: folder.join("backups"),
    }
}

/// The custom profile with this id, if its record is complete. One that cannot be read is not there: nothing may be
/// done with it, and least of all with another one in its place.
fn custom(install: &Install, id: &str) -> Option<Profile> {
    // First of all: anything else could lead out of the folder, also to another computer.
    if !is_id(id) {
        return None;
    }
    let folder = home(install).join(id);
    let name = record(&folder.join("name.txt")).ok()??;
    if !is_name(&name) || is_link(&folder) {
        return None;
    }
    let found = profile(install, id, name);
    let own = found.data.is_dir() && !is_link(&found.data) && !is_link(&found.backups);
    own.then_some(found)
}

/// `Get-SaveIdentities`: the default one first.
pub fn all(install: &Install) -> io::Result<Vec<Profile>> {
    let mut ids = vec![];
    match fs::read_dir(home(install)) {
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        entries => {
            for entry in entries? {
                ids.push(entry?.file_name().to_string_lossy().into_owned());
            }
        }
    }
    ids.sort();
    let custom = ids.iter().filter_map(|id| custom(install, id));
    Ok([default(install)].into_iter().chain(custom).collect())
}

fn default(install: &Install) -> Profile {
    profile(install, DEFAULT, "Default".to_owned())
}

/// The profile `active.txt` names. It fails when that one is not there: nothing may then be done to another's saves.
pub fn active(install: &Install) -> Done<Profile> {
    by_id(install, &active_id(install))
}

pub fn by_id(install: &Install, id: &str) -> Done<Profile> {
    let found = match id {
        DEFAULT => Some(default(install)),
        id => custom(install, id),
    };
    Ok(found.ok_or_else(|| text!("saves.unavailable"))?)
}

/// The folders of the active profile, also when it is not available: then those it had, or ones that nothing uses.
pub fn folders(install: &Install) -> Profile {
    let id = active_id(install);
    let known = id == DEFAULT || is_id(&id);
    let id = if known { id.as_str() } else { "unavailable" };
    profile(install, id, String::new())
}

/// `Set-SaveIdentity`.
pub fn set(install: &Install, id: &str, persist: bool) -> Done {
    let profile = by_id(install, id)?;
    if persist {
        closed(text!("saves.closeToSwitch"))?;
        tree::write(&home(install).join("active.txt"), &profile.id)?;
    }
    Ok(())
}

/// `Get-IdentityList`: `id=name|id=name`, the active one first.
pub fn list(install: &Install) -> Done<String> {
    let active = active(install)?;
    let others = all(install)?.into_iter().filter(|p| p.id != active.id);
    let list: Vec<_> = [active.clone()]
        .into_iter()
        .chain(others)
        .map(|p| format!("{}={}", p.id, p.name))
        .collect();
    Ok(list.join("|"))
}

fn checked_name(install: &Install, name: &str, own: Option<&str>) -> Done<String> {
    let name = name.trim();
    if !is_name(name) {
        return Err(text!("saves.nameRule").into());
    }
    let same = |p: &Profile| p.name.to_lowercase() == name.to_lowercase();
    if all(install)?
        .iter()
        .any(|p| Some(p.id.as_str()) != own && same(p))
    {
        return Err(text!("saves.nameUsed").into());
    }
    Ok(name.to_owned())
}

/// `New-SaveIdentity`: an empty profile, or with `copy` one with the saves of that place. Returns its id.
pub fn create(install: &Install, name: &str, copy: Option<&Place>, ui: &dyn Ui) -> Done<String> {
    closed(text!("saves.closeToChange"))?;
    let name = checked_name(install, name, None)?;
    if copy.is_some_and(|from| is_link(&from.saves())) {
        return Err(text!("saves.linked").into());
    }
    if copy.is_some_and(|from| !from.saves().is_dir()) {
        return Err(text!("saves.nothingToCopy").into());
    }
    let id = tree::new_id();
    // It gets its place when it is complete. Until then neither launcher takes it for a profile.
    let stage = Stage::new(&home(install), ".new-")?;
    let data = stage.path().join("data");
    tree::make(&data)?;
    if let Some(from) = copy {
        let _lock = tree::Lock::take(&from.here())?;
        let to = data.join(&from.title).join("saves");
        tree::copy(&from.saves(), &to, Links::Refuse, ui)?;
    }
    tree::write(&stage.path().join("name.txt"), &name)?;
    stage.publish(&home(install).join(&id))?;
    Ok(id)
}

/// `New-SaveIdentity -RenameId`.
pub fn rename(install: &Install, id: &str, name: &str) -> Done {
    closed(text!("saves.closeToChange"))?;
    let name = checked_name(install, name, Some(id))?;
    if custom(install, id).is_none() {
        return Err(text!("saves.renameDefault").into());
    }
    tree::write(&home(install).join(id).join("name.txt"), &name)?;
    Ok(())
}
