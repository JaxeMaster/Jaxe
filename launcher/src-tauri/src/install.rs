//! The install this launcher belongs to, and where jaxe keeps things on this PC.

use std::fs;
use std::path::{Path, PathBuf};

use crate::settings::Settings;

/// Points a launcher outside an install at one, for development.
pub const ROOT_VARIABLE: &str = "JAXE_LAUNCHER_ROOT";
/// The version of a folder without `version.txt`, as in `jaxe.ps1`.
const UNKNOWN_VERSION: &str = "2026.12.09.2";

pub struct Install {
    /// The folder with `jaxe.ps1`, `jaxe.ini` and `bin`: `$Root`.
    pub root: PathBuf,
    /// `%LOCALAPPDATA%`.
    local: PathBuf,
}

impl Install {
    pub fn new(root: PathBuf, local: PathBuf) -> Self {
        Self { root, local }
    }

    /// `JAXE_LAUNCHER_ROOT` when it is set (and then nothing else), or the nearest folder above the program that is
    /// an install or the engine's repository.
    pub fn find() -> Option<Self> {
        if let Some(root) = std::env::var_os(ROOT_VARIABLE) {
            return Self::at(Path::new(&root));
        }
        let program = std::env::current_exe().ok()?;
        program
            .ancestors()
            .skip(1)
            .find_map(|dir| Self::at(dir).or_else(|| Self::at(&dir.join("release"))))
    }

    fn at(dir: &Path) -> Option<Self> {
        if !dir.join("jaxe.ps1").is_file() {
            return None;
        }
        // Outside Windows, where only development happens, the player's folders are kept inside the sample install.
        let local = std::env::var_os("LOCALAPPDATA").filter(|_| cfg!(windows));
        let local = local.map_or_else(|| dir.join("LocalAppData"), PathBuf::from);
        Some(Self::new(dir.to_owned(), local))
    }

    pub fn ini(&self) -> PathBuf {
        self.root.join("jaxe.ini")
    }

    /// `$Bin`.
    pub fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }

    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn bindings(&self) -> PathBuf {
        self.bin().join("bindings.ini")
    }

    /// `$ExeMain`.
    pub fn engine(&self) -> PathBuf {
        self.bin().join("jaxe.exe")
    }

    /// `$ExeRx6000`: the older engine for RX 6000 cards.
    pub fn rx6000_engine(&self) -> PathBuf {
        self.bin().join("jaxe-rx6000.exe")
    }

    pub fn has_rx6000_engine(&self) -> bool {
        self.rx6000_engine().is_file()
    }

    /// `%LOCALAPPDATA%\jaxe`, shared by every install: `cache`, `data`, `backups`, `save-identities`.
    pub fn shared(&self) -> PathBuf {
        self.local.join("jaxe")
    }

    /// `%LOCALAPPDATA%`, for the folders of other programs.
    pub fn local(&self) -> &Path {
        &self.local
    }

    /// `$Cache`: the shared shader and pipeline cache, or the folder the player keeps it in.
    pub fn cache(&self, settings: &Settings) -> PathBuf {
        match settings.get("CacheDir") {
            "" => self.shared().join("cache"),
            own => PathBuf::from(own),
        }
    }

    pub fn version(&self) -> String {
        match fs::read_to_string(self.root.join("version.txt")) {
            Ok(text) => match text.trim_start_matches('\u{feff}').trim() {
                "2026.12.09.1" => UNKNOWN_VERSION.to_owned(),
                version => version.to_owned(),
            },
            Err(_) => UNKNOWN_VERSION.to_owned(),
        }
    }
}
