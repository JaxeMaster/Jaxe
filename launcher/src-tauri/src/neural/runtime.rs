//! What is installed of the neural runtimes, native Mochi and OtterRR.

use std::io;
use std::path::{Path, PathBuf};

use crate::files::{self, TempDir};
use crate::net;
use crate::ui::{Done, Stop, Ui};

use super::models::{has_sha, is_file, walk};
use super::packages::Id;
use super::pins::File;
use super::place;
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

    /// The native runtime's folder, apart from AMD-NR's files.
    pub fn native(&self) -> PathBuf {
        self.bin.join("nr")
    }

    /// `Test-NativeRuntime`: complete, and the two programs are the pinned ones.
    pub fn is_native_runtime(&self, dir: &Path) -> bool {
        [
            r"dlssnr-amd\aco\rdna3\d3d12_outer.nra",
            r"dlssnr-amd\aco\rdna4\d3d12_outer.nra",
        ]
        .iter()
        .all(|name| is_file(&under(dir, name)))
            && has_sha(&dir.join("vodka_nr.dll"), self.pins.native_dll)
            && has_sha(
                &dir.join("dlssnr_extract_model.exe"),
                self.pins.native_extractor,
            )
    }

    /// `Get-NativeRuntime`: the runtime's own files into `bin\nr`. Models that are there stay.
    pub fn get_native(&self, ui: &dyn Ui) -> Done<bool> {
        self.fetch(ui, "Native Mochi", &self.pins.native, 540, |unpacked| {
            self.put_native(&unpacked.join("nr"))
        })
    }

    pub fn put_native(&self, from: &Path) -> io::Result<bool> {
        if !self.is_native_runtime(from) {
            return Ok(false);
        }
        let to = self.native();
        // It is not complete without the DLL, so half a copy does not pass for a whole one.
        place::remove(&to.join("vodka_nr.dll"))?;
        for name in ["dlssnr-amd", "licenses"] {
            place::copy_tree(&from.join(name), &to.join(name))?;
        }
        for name in ["dlssnr_extract_model.exe", "vodka_nr.dll"] {
            place::copy(&from.join(name), &to.join(name))?;
        }
        Ok(self.is_native_runtime(&to))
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

    /// `$LargeZipFetch`: a pinned zip, unpacked where `take` can copy from. What goes wrong is a false; only the player
    /// giving up ends the work.
    fn fetch(
        &self,
        ui: &dyn Ui,
        name: &str,
        file: &File,
        seconds: u64,
        take: impl FnOnce(&Path) -> io::Result<bool>,
    ) -> Done<bool> {
        let work = || -> Done<bool> {
            let dir = TempDir::new("package")?;
            let zip = dir.path().join("pkg.zip");
            net::download_checked(ui, name, &[file.url], file.sha, &zip, seconds)?;
            let unpacked = dir.path().join("x");
            files::unzip(&zip, &unpacked, LARGEST)?;
            ui.check()?;
            Ok(take(&unpacked)?)
        };
        tolerate(work())
    }
}

/// A failure as a false. `Err` only when the player gave up.
pub fn tolerate(result: Done<bool>) -> Done<bool> {
    match result {
        Err(Stop::Failed(_)) => Ok(false),
        result => result,
    }
}
