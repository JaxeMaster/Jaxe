//! `addons\added-mods.json`: which files came with a mod that the player added from a file, so that Delete Mod takes
//! them away together. The PowerShell launcher neither writes nor reads it: for it they are ordinary files in `mods`.
//! Anyone can change the file, so nothing in it is trusted: `delete.rs` looks at every path again.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::base::Base;
use crate::files::entry_path;

const FILE: &str = "added-mods.json";

/// What one add put into `mods`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Package {
    /// The `.dll` and `.asi` files right in `mods`, which the engine loads.
    pub mods: Vec<String>,
    /// What came with them, from `mods` on and with `/`: a file, or with a `/` at its end a folder that the add made.
    #[serde(default)]
    pub with: Vec<String>,
    /// The name of the file that was picked, its SHA-256 and when: for the player who reads this file.
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub at: String,
}

#[derive(Default, Deserialize, Serialize)]
struct Record {
    added: Vec<Package>,
}

pub fn path(base: &Base) -> PathBuf {
    base.root.join("addons").join(FILE)
}

/// Whether the engine loads a file with this name from `mods`.
pub fn is_mod_name(name: &str) -> bool {
    let name = name.to_lowercase();
    name.ends_with(".dll") || name.ends_with(".asi")
}

/// A path of the record with `/`, in lower case: Windows takes `Foo.ini` and `foo.INI` for one file.
pub fn key(path: &str) -> String {
    path.replace('\\', "/").to_lowercase()
}

/// The path of an entry from `mods` on, and whether it is a whole folder. `None` for one that would leave `mods`.
pub fn entry(with: &str) -> Option<(PathBuf, bool)> {
    let folder = with.ends_with('/');
    // No short name of Windows, `KEROSE~1`, which would be another file's second name. No add records one.
    let named = with.trim_end_matches('/');
    let path = entry_path(named).filter(|p| !p.as_os_str().is_empty() && !named.contains('~'))?;
    Some((path, folder))
}

impl Package {
    /// Only what can be a mod and a path below `mods`. `None` when no mod is left.
    fn checked(mut self) -> Option<Self> {
        let plain = |name: &String| {
            is_mod_name(name) && entry_path(name).is_some_and(|p| p.components().count() == 1)
        };
        self.mods.retain(plain);
        self.with.retain(|with| entry(with).is_some());
        (!self.mods.is_empty()).then_some(self)
    }

    pub fn has_mod(&self, name: &str) -> bool {
        self.mods.iter().any(|own| key(own) == key(name))
    }

    /// Whether a file, named from `mods` on with `/`, came with this package.
    pub fn claims(&self, file: &str) -> bool {
        let file = key(file);
        let within = |with: &String| {
            let with = key(with);
            with == file || with.ends_with('/') && file.starts_with(&with)
        };
        self.has_mod(&file) || self.with.iter().any(within)
    }
}

/// The packages of the record, none when there is no record or it cannot be read.
pub fn read(base: &Base) -> Vec<Package> {
    let text = fs::read(path(base)).unwrap_or_default();
    let record: Record = serde_json::from_slice(&text).unwrap_or_default();
    let packages = record.added.into_iter();
    packages.filter_map(Package::checked).collect()
}

/// The record as it is written.
pub fn bytes(packages: Vec<Package>) -> Vec<u8> {
    let record = Record { added: packages };
    serde_json::to_vec_pretty(&record).expect("a record is plain data")
}

/// The package a file came with, when it is one of its mods in `<install>\mods`.
pub fn of(base: &Base, file: &Path) -> Option<Package> {
    let name = file.file_name()?.to_str()?;
    if file.parent() != Some(&base.mods()) {
        return None;
    }
    read(base).into_iter().find(|p| p.has_mod(name))
}

/// Without the packages that have none of their mods left, as after a Delete Mod of the PowerShell launcher.
pub fn present(base: &Base, packages: Vec<Package>) -> Vec<Package> {
    let mods = base.mods();
    let left = |p: &Package| p.mods.iter().any(|name| mods.join(name).is_file());
    packages.into_iter().filter(left).collect()
}
