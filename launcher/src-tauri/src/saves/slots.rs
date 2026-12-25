//! What a folder of saves holds, read as the engine reads it (`crates/jaxe-hle/src/modules/xgamesave.rs`).

use std::fs::{self, File};
use std::io::{self, BufReader, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

use regex::Regex;

use super::tree::Links;
use crate::files::is_link;
use crate::text;
use crate::ui::{Done, Stop};

/// How deep and through how many folders `walk` looks: a junction in a circle makes a new path at every level.
const DEEPEST: usize = 64;
const MOST: usize = 20_000;
/// The longest name in a manifest.
const LONGEST: u32 = 65536;

/// `SARC0001` or `Player` for a slot's folder, `^(SARC\d+|Player)~`.
pub fn slot_name(folder: &str) -> Option<&str> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern =
        PATTERN.get_or_init(|| Regex::new(r"(?i)^(SARC\d+|Player)~").expect("a valid pattern"));
    Some(pattern.captures(folder)?.get(1)?.as_str())
}

pub fn is_story(name: &str) -> bool {
    name.get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case("SARC"))
}

/// `Get-SaveDirectories`: every folder below `path`, in the order of the PowerShell launcher, given to `see` until that
/// answers false. False when there were too many to look at.
pub fn walk(path: &Path, links: Links, mut see: impl FnMut(&Path) -> bool) -> io::Result<bool> {
    let (mut folders, mut seen, mut whole) = (vec![(path.to_owned(), 0)], 0, true);
    while let Some((folder, depth)) = folders.pop() {
        if depth >= DEEPEST || seen >= MOST {
            whole = false;
            continue;
        }
        seen += 1;
        for (path, link) in folders_in(&folder)? {
            if !see(&path) {
                return Ok(true);
            }
            if !link || links == Links::Follow {
                folders.push((path, depth + 1));
            }
        }
    }
    Ok(whole)
}

/// The folders in a folder by name, and whether each is a link. A dead link is one of them, as for the script: there is
/// something, and who looks into it gets the error.
fn folders_in(path: &Path) -> io::Result<Vec<(PathBuf, bool)>> {
    let mut found = vec![];
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let shows_folder = || fs::metadata(entry.path()).map_or(true, |about| about.is_dir());
        if kind.is_dir() || kind.is_symlink() && shows_folder() {
            found.push((entry.path(), kind.is_symlink()));
        }
    }
    found.sort_by_key(|(path, _)| name_of(path).to_lowercase());
    Ok(found)
}

pub fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// `Test-HasSaves`: whether a saves folder holds at least one slot. One that could not be looked through to its end, or
/// is or has a link to a drive that is not there now, counts as one with saves: an empty one may be replaced.
pub fn has_saves(saves: &Path) -> io::Result<bool> {
    match fs::metadata(saves) {
        Ok(about) if about.is_dir() => {}
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(is_link(saves)),
        Err(e) => return Err(e),
    }
    let mut found = false;
    let whole = walk(saves, Links::Follow, |folder| {
        found = slot_name(&name_of(folder)).is_some();
        !found
    });
    match whole {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(true),
        whole => Ok(!whole? || found),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub name: String,
    /// When the game saved.
    pub date: SystemTime,
    /// `v6` when a newer version is incomplete and this one is used instead.
    pub recovered: Option<String>,
    /// The folder of the version that counts.
    pub version: PathBuf,
}

/// Why a version cannot be used.
enum Bad {
    /// An interrupted copy: the version before it counts.
    Incomplete(Stop),
    /// Anything else must not be passed over, such as a file another program has open.
    Stop(Stop),
}

impl From<io::Error> for Bad {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound | ErrorKind::UnexpectedEof => Self::Incomplete(error.into()),
            _ => Self::Stop(error.into()),
        }
    }
}

/// `Get-SaveSlots`: the slots of an account's folder with the newest complete version of each. `latest`: the newest
/// one there is has to be complete.
///
/// Not as the script: a slot's folder without any version is no slot. The engine writes a version as `v<n>.new` and
/// gives it its name at the end, so a first save that a crash or a full disk cut off leaves such a folder, and the game
/// finds no save in it either (`current` in `xgamesave.rs`). A folder with versions of which none is complete was a
/// save once and stops the work, as there.
pub fn read(profile: &Path, latest: bool) -> Done<Vec<Slot>> {
    let mut slots = vec![];
    for (folder, _) in folders_in(profile)? {
        let folder_name = name_of(&folder);
        let Some(name) = slot_name(&folder_name) else {
            continue;
        };
        let mut versions: Vec<u64> = folders_in(&folder)?
            .iter()
            .filter_map(|(path, _)| version(&name_of(path)))
            .collect();
        versions.sort_unstable_by(|a, b| b.cmp(a));
        if versions.is_empty() {
            continue;
        }
        let mut good = None;
        for number in &versions {
            match manifest_date(&folder.join(format!("v{number}")), name) {
                Ok(date) => {
                    good = Some((*number, date));
                    break;
                }
                Err(Bad::Incomplete(_)) if !latest => {}
                Err(Bad::Incomplete(stop) | Bad::Stop(stop)) => return Err(stop),
            }
        }
        let (number, date) = good.ok_or_else(|| text!("saves.noVersion", name))?;
        slots.push(Slot {
            name: name.to_owned(),
            date,
            recovered: (number != versions[0]).then(|| format!("v{number}")),
            version: folder.join(format!("v{number}")),
        });
    }
    Ok(slots)
}

/// 7 for `v7`, and nothing for a spelling the engine does not write.
fn version(folder: &str) -> Option<u64> {
    let number: u64 = folder.strip_prefix('v')?.parse().ok()?;
    (number > 0 && folder == format!("v{number}")).then_some(number)
}

/// Reads a version's `manifest`, which names the slot, how it is shown and the files `0`, `1`, ..., and checks that
/// they are there. Returns its time.
fn manifest_date(version: &Path, name: &str) -> Result<SystemTime, Bad> {
    let invalid = || Bad::Incomplete(text!("saves.badManifest", name).into());
    let stop = |text: text::Text| Bad::Stop(text.into());
    let file = File::open(version.join("manifest"))?;
    let about = file.metadata()?;
    let (mut left, mut file) = (about.len(), BufReader::new(file));
    let mut count = 0_u64;
    while left > 0 {
        let mut length = [0; 4];
        file.read_exact(&mut length)?;
        let length = u32::from_le_bytes(length);
        left = left.saturating_sub(4);
        if length > LONGEST || u64::from(length) > left {
            return Err(invalid());
        }
        left -= u64::from(length);
        let mut value = vec![0; length as usize];
        file.read_exact(&mut value)?;
        let value = String::from_utf8(value).map_err(|_| invalid())?;
        if count == 0 && value != name {
            return Err(stop(text!("saves.wrongName", name)));
        }
        if count >= 2 {
            let blob = fs::metadata(version.join((count - 2).to_string()))?;
            if blob.is_dir() {
                return Err(invalid());
            }
            if value.eq_ignore_ascii_case("Save Game Data") && blob.len() == 0 {
                return Err(stop(text!("saves.noData", name)));
            }
        }
        count += 1;
    }
    match count {
        0 | 1 => Err(invalid()),
        2 => Err(stop(text!("saves.empty", name))),
        _ => Ok(about.modified()?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saves::tests::manifest;

    #[test]
    fn only_versions_as_the_engine_names_them_count() {
        assert_eq!(version("v12"), Some(12));
        for odd in [
            "v0",
            "v01",
            "v+1",
            "V1",
            "v1.new",
            "v",
            "v99999999999999999999",
            "1",
        ] {
            assert_eq!(version(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_locked_or_foreign_newest_version_is_not_passed_over() {
        let dir = crate::files::TempDir::new("slots").unwrap();
        let slot = dir.path().join("SARC0001~aa");
        let put = |version: &str, name: &str| {
            let folder = slot.join(version);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("0"), "data").unwrap();
            fs::write(folder.join("manifest"), manifest(name, &["Save Game Data"])).unwrap();
        };
        put("v1", "SARC0001");
        put("v2", "SARC0002");
        assert!(read(dir.path(), false).is_err());
        // Half a manifest is an interrupted copy.
        fs::write(slot.join("v2/manifest"), &manifest("SARC0001", &["x"])[..9]).unwrap();
        let found = read(dir.path(), false).unwrap();
        assert_eq!(found[0].recovered.as_deref(), Some("v1"));
        assert!(read(dir.path(), true).is_err());
        // No permission to read it is no reason to take the older one.
        put("v2", "SARC0001");
        let _unreadable = crate::testing::unreadable(&slot.join("v2/manifest"));
        assert!(read(dir.path(), false).is_err());
    }
}
