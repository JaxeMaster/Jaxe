//! What is installed of the neural runtimes and OtterRR.

use std::path::{Path, PathBuf};

use crate::ui::{Done, Stop};

use super::models::{is_file, walk};
use super::packages::Id;
use super::{Kit, under};

/// The most an archive may unpack to. All of them are pinned, so this only guards the drive.
pub const LARGEST: u64 = 8 << 30;

impl Kit {
    /// `Test-Xess`.
    pub fn has_xess(&self) -> bool {
        ["libxess.dll", "libxess_fg.dll", "libxell.dll"]
            .iter()
            .all(|name| self.bin.join("xess").join(name).exists())
    }

    /// `Test-AmdNr`.
    pub fn has_suite(&self) -> bool {
        ["OptiScaler.dll", "OptiScaler.ini"]
            .iter()
            .all(|name| self.amdnr.join(name).exists())
    }

    /// `Test-AmdNrMochi`.
    pub fn has_mochi(&self) -> bool {
        is_file(&self.amdnr.join("MochizukiNrRuntime.dll"))
    }

    /// `Test-AmdNrLauncher`.
    pub fn has_launcher(&self) -> bool {
        is_file(&self.amdnr.join("AMDNR-Launcher.exe"))
    }

    pub fn has(&self, id: Id) -> bool {
        match id {
            Id::Suite => self.has_suite(),
            Id::Mochi => self.has_mochi(),
            Id::Launcher => self.has_launcher(),
            Id::Xess => self.has_xess(),
            Id::Anr => self.has_anr(),
        }
    }

    pub fn has_anr(&self) -> bool {
        under(&self.anr(), r"dlssg\nvngx_dlssg.dll").is_file()
    }

    pub fn anr(&self) -> PathBuf {
        under(&self.bin, r"OptiScaler\custom\Apex Neural Rendering FG")
    }

    /// `Test-AmdNrAlternative`: the other runtimes, which AMD-NR Launcher installs beside the game. Their files are of
    /// no use to Mochi.
    pub fn has_alternative(&self, runtime: &str) -> bool {
        let is = |name: &str| runtime.eq_ignore_ascii_case(name);
        let has = |dir: &Path, name| is_file(&under(dir, name));
        if (is("Auto") || is("lmxxf"))
            && has(&self.bin, "LmxxfNrRuntime.dll")
            && has(&self.bin, "LmxxfNrRuntime.pak")
        {
            return true;
        }
        (is("Auto") || is("Daniel NeuralHub"))
            && walk(&self.bin, 2).iter().any(|file| {
                let name = file.file_name().unwrap_or_default();
                let dir = file.parent().unwrap_or(&self.bin);
                name.eq_ignore_ascii_case("neuralhub_host.dll")
                    && is_file(file)
                    && (has(dir, r"data\nvngx_dlssnr.dll")
                        || has(dir, "dlssnr_on_amd_weights.bin")
                        || has(&self.bin, "dlssnr_on_amd_weights.bin"))
            })
    }

    pub fn otter(&self) -> PathBuf {
        self.amdnr.join("otterrr")
    }

    pub fn otter_plugin(&self) -> PathBuf {
        under(&self.otter(), r"OptiScaler\plugins\OtterRR.asi")
    }

    /// `Test-OtterRR`.
    pub fn has_otter(&self) -> bool {
        self.otter_plugin().exists()
    }
}

/// A failure as a false. `Err` only when the player gave up.
pub fn tolerate(result: Done<bool>) -> Done<bool> {
    match result {
        Err(Stop::Failed(_)) => Ok(false),
        result => result,
    }
}
