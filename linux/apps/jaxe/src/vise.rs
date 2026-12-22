//! VISE (MIT, github.com/letilav0/VISE): a script extender for Luau mods. Its mod menu exists for Windows only.
//!
//! Fetched from VISE's own release (pinned, hash-checked) into `<data>/vise/current`, not shipped. Its Linux runtime is
//! an `LD_PRELOAD` library: while the Mods page has it on, the title starts with `libvise_core.so` preloaded and
//! `VISE_LINUX_TARGET_COMM` naming this program, so the other processes the launcher starts leave it dormant.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::run::report::Reporter;

pub const VERSION: &str = "0.9.5";
const URL: &str = "https://github.com/letilav0/VISE/releases/download/v0.9.5/VISE-Linux-Runner-Bundle-0.9.5-linux-x64.tar.gz";
const SHA256: &str = "cbc4e35d3e1a0ef0bbec79e933693c4f16a5827b9ac321a179e5186eac62bb8d";
/// The files a copy of VISE needs to be one: its runtime and its Luau plugin.
const NEED: [&str; 2] = ["libvise_core.so", "plugins/libvise-luau.so"];

fn root() -> PathBuf {
    jaxe_core::paths::data_home().join("vise")
}

/// The installed copy, once whole.
pub fn current() -> PathBuf {
    root().join("current")
}

/// Where Luau mods go.
pub fn scripts() -> PathBuf {
    current().join("scripts")
}

pub fn enabled() -> bool {
    root().join("enabled").is_file()
}

pub fn set_enabled(on: bool) -> std::io::Result<()> {
    let flag = root().join("enabled");
    if on {
        fs::create_dir_all(root())?;
        fs::write(flag, VERSION)
    } else {
        match fs::remove_file(flag) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

fn whole(dir: &Path) -> bool {
    NEED.iter().all(|file| dir.join(file).is_file()) && fs::read_to_string(dir.join(".version")).is_ok_and(|v| v == VERSION)
}

pub fn installed() -> bool {
    whole(&current())
}

/// Downloads and unpacks the pinned release into `current`, replacing an older copy only once the new one is whole.
/// The scripts folder of an older copy is carried over.
pub fn install(reporter: &Reporter) -> Result<(), String> {
    if installed() {
        return Ok(());
    }
    let root = root();
    let staging = root.join("new");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let archive = root.join("vise.tar.gz");
    crate::setup::sdk::fetch(URL, SHA256, &archive, reporter).map_err(|failure| failure.to_string())?;
    let unpacked = Command::new("tar")
        .args(["-xzf"])
        .arg(&archive)
        .args(["--strip-components=1", "--no-same-owner", "-C"])
        .arg(&staging)
        .status()
        .map_err(|e| format!("tar: {e}"))?;
    let _ = fs::remove_file(&archive);
    if !unpacked.success() {
        return Err(format!("tar could not unpack VISE {VERSION}"));
    }
    fs::write(staging.join(".version"), VERSION).map_err(|e| e.to_string())?;
    if !whole(&staging) {
        return Err(format!("VISE {VERSION} is missing {}", NEED.join(" or ")));
    }
    let current = current();
    let old_scripts = current.join("scripts");
    if old_scripts.is_dir() {
        for entry in fs::read_dir(&old_scripts).map_err(|e| e.to_string())?.flatten() {
            let to = staging.join("scripts").join(entry.file_name());
            if !to.exists() {
                let _ = fs::rename(entry.path(), to);
            }
        }
    }
    let _ = fs::remove_dir_all(&current);
    fs::rename(&staging, &current).map_err(|e| format!("{}: {e}", current.display()))
}

/// The title's environment additions while VISE is on and installed.
pub fn env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let dir = current();
    if enabled() && whole(&dir) {
        env.insert("LD_PRELOAD".to_owned(), dir.join("libvise_core.so").display().to_string());
        env.insert("VISE_ROOT_DIR".to_owned(), dir.display().to_string());
        env.insert("VISE_LINUX_TARGET_COMM".to_owned(), "jaxe".to_owned());
    }
    env
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_copy_without_its_runtime_is_not_whole() {
        let dir = std::env::temp_dir().join(format!("jaxe-vise-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugins")).unwrap();
        std::fs::write(dir.join("plugins/libvise-luau.so"), b"elf").unwrap();
        std::fs::write(dir.join(".version"), super::VERSION).unwrap();
        assert!(!super::whole(&dir));
        std::fs::write(dir.join("libvise_core.so"), b"elf").unwrap();
        assert!(super::whole(&dir));
        std::fs::write(dir.join(".version"), "0.0.1").unwrap();
        assert!(!super::whole(&dir), "an older copy is replaced");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
