//! Kerosene (MIT, github.com/ACDevkit/Kerosene): the mod menu whose Linux port is in `mods/kerosene`.
//!
//! The Mods page fetches its ready-built zip (pinned, hash-checked), as it does VISE's, and installs it as any mod's.
use std::path::Path;

use jaxe_runtime::mods::DiscoveredMod;
use jaxe_runtime::mods::install::{Installed, install_zip};
use jaxe_runtime::mods::save_enabled_override;

use crate::run::report::Reporter;
use crate::settings::Settings;

pub const NAME: &str = "Kerosene";
const ID: &str = "kerosene";
pub const VERSION: &str = "0.15.0-alpha";
const URL: &str = "https://github.com/Nahkaisukki/Jaxe/releases/download/kerosene-linux-0.15.0-alpha/Kerosene-0.15.0-alpha-jaxe-linux-12.zip";
const SHA256: &str = "e48e7e4d9cd151d9f86d95e4d993c6be7ca10e90185a22b1b21f519bf943df35";

/// What the Mods page offers beside the mods folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    Get,
    /// The version there now.
    Update(String),
}

/// The numbers of a version: "0.15.0-alpha" is 0, 15, 0.
fn numbers(version: &str) -> Vec<u64> {
    version.split(|c: char| !c.is_ascii_digit()).filter(|part| !part.is_empty()).map(|part| part.parse().unwrap_or(u64::MAX)).collect()
}

/// `None` with this version or a newer one in the mods folder. A folder with only the Windows build has no library.
pub fn offer(found: &[DiscoveredMod]) -> Option<Offer> {
    let there = found.iter().find(|found| found.library.is_some() && (found.id == ID || found.name() == NAME));
    match there {
        None => Some(Offer::Get),
        Some(there) if numbers(&there.version) < numbers(VERSION) => Some(Offer::Update(there.version.clone())),
        Some(_) => None,
    }
}

/// Downloads and installs it. One that was not there starts switched on: getting it was the choice to use it.
pub fn install(settings: &Settings, root: &Path, reporter: &Reporter) -> Result<Installed, String> {
    let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
    let zip = folder.path().join("kerosene.zip");
    crate::setup::sdk::look_in(settings);
    crate::setup::sdk::fetch(URL, SHA256, &zip, reporter).map_err(|failure| failure.to_string())?;
    if !crate::setup::sdk::verified(&zip, SHA256) {
        return Err("The downloaded Kerosene archive failed verification".into());
    }
    let done = install_zip(root, &zip)?;
    if done.replaced.is_none() {
        save_enabled_override(root, &done.id, true).map_err(|error| format!("{error:#}"))?;
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_offered_until_this_version_or_a_newer_one_is_there() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let offered = || offer(&jaxe_runtime::mods::discover_packages(root).all);
        assert_eq!(offered(), Some(Offer::Get));
        let dir = root.join("kerosene");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("Kerosene.asi"), "MZ").unwrap();
        assert_eq!(offered(), Some(Offer::Get), "the Windows build does not load");
        std::fs::write(dir.join("libkerosene.so"), "elf").unwrap();
        for (version, want) in [
            ("0.14.5-alpha", Some(Offer::Update("0.14.5-alpha".into()))),
            ("0.9", Some(Offer::Update("0.9".into()))),
            (VERSION, None),
            ("0.15.1-alpha", None),
            ("1.0", None),
        ] {
            let about = format!("name = 'Kerosene'\nversion = '{version}'\nlibrary = 'libkerosene.so'\n");
            std::fs::write(dir.join("mod.toml"), about).unwrap();
            assert_eq!(offered(), want, "{version}");
        }
    }
}
