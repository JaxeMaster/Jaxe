//! The install this launcher belongs to: the folder with `jaxe.ps1`, `jaxe.ini` and `bin`.

use std::fs;
use std::path::{Path, PathBuf};

/// Points a launcher outside an install at one, for development.
pub const ROOT_VARIABLE: &str = "JAXE_LAUNCHER_ROOT";
/// The version of a folder without `version.txt`, as in `jaxe.ps1`.
const UNKNOWN_VERSION: &str = "2026.12.09.2";

pub struct Install {
    pub root: PathBuf,
}

impl Install {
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
        dir.join("jaxe.ps1").is_file().then(|| Self {
            root: dir.to_owned(),
        })
    }

    pub fn ini(&self) -> PathBuf {
        self.root.join("jaxe.ini")
    }

    pub fn bindings(&self) -> PathBuf {
        self.root.join("bin").join("bindings.ini")
    }

    pub fn has_rx6000_engine(&self) -> bool {
        self.root.join("bin").join("jaxe-rx6000.exe").is_file()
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
