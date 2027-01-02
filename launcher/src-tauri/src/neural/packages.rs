//! The five packages that are kept up to date, and what is known of the installed ones.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::models::has_sha;
use super::pins::File;
use super::{Kit, under};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Id {
    Suite,
    Mochi,
    Launcher,
    Xess,
    Anr,
}

impl Id {
    pub const ALL: [Self; 5] = [
        Self::Suite,
        Self::Mochi,
        Self::Launcher,
        Self::Xess,
        Self::Anr,
    ];

    /// As in the names of files and transfers, which both launchers share.
    pub fn name(self) -> &'static str {
        match self {
            Self::Suite => "suite",
            Self::Mochi => "mochi",
            Self::Launcher => "launcher",
            Self::Xess => "xess",
            Self::Anr => "anr",
        }
    }

    /// For the progress of a download.
    pub fn title(self) -> &'static str {
        match self {
            Self::Suite => "AMD-NR Suite",
            Self::Mochi => "Mochi",
            Self::Launcher => "AMD-NR Launcher",
            Self::Xess => "Intel XeSS SDK",
            Self::Anr => "Apex ANR FG",
        }
    }
}

/// `Get-NeuralPackage`.
#[derive(Clone, Debug)]
pub struct Package {
    pub id: Id,
    pub file: File,
    pub dir: PathBuf,
    /// The receipt: a file with the version and the SHA-256 of the archive.
    pub stamp: String,
    /// Without these it is not installed, below `dir`. The first one is what tells whether it is.
    pub required: &'static [&'static str],
}

/// The receipt of an installed package. Older launchers wrote no SHA-256.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub version: String,
    pub sha: String,
}

impl Kit {
    pub fn package(&self, id: Id) -> Package {
        let pins = &self.pins;
        let (file, dir, required): (_, _, &[&str]) = match id {
            Id::Suite => (
                pins.suite,
                self.amdnr.clone(),
                &["OptiScaler.dll", "OptiScaler.ini"],
            ),
            Id::Mochi => (
                pins.mochi,
                self.amdnr.clone(),
                &[
                    "MochizukiNrRuntime.dll",
                    r"model-tools\dlssnr_extract_model.exe",
                ],
            ),
            Id::Launcher => (pins.launcher, self.amdnr.clone(), &["AMDNR-Launcher.exe"]),
            Id::Xess => (
                pins.xess,
                self.bin.join("xess"),
                &["libxess.dll", "libxess_fg.dll", "libxell.dll"],
            ),
            Id::Anr => (pins.anr, self.anr(), &[r"dlssg\nvngx_dlssg.dll"]),
        };
        let stamp = match id {
            Id::Suite => "amdnr-version.txt".to_owned(),
            _ => format!("{}-version.txt", id.name()),
        };
        Package {
            id,
            file,
            dir,
            stamp,
            required,
        }
    }
}

/// The numbers of a version such as `0.3.5.8.32` or `V.B20`.
fn numbers(version: &str) -> Option<Vec<u32>> {
    let plain = version
        .get(..3)
        .filter(|start| start.eq_ignore_ascii_case("V.B"))
        .map_or(version, |_| &version[3..]);
    let part = |p: &str| {
        let digits = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| p.parse().ok()).flatten()
    };
    plain.split('.').map(part).collect()
}

impl Package {
    /// `Read-NeuralStamp`.
    pub fn read_stamp(&self) -> Option<Stamp> {
        let text = fs::read(self.dir.join(&self.stamp)).ok()?;
        let text = String::from_utf8_lossy(&text);
        let mut lines = text.trim_start_matches('\u{feff}').lines();
        let version = lines.next()?.to_owned();
        numbers(&version)?;
        let sha = lines.next().unwrap_or("").to_owned();
        Some(Stamp { version, sha })
    }

    /// `Test-NeuralUpgrade`: whether the pin is newer than what is installed, or the same version packed again. Never a
    /// step back, for a player who goes back to an older jaxe.
    pub fn is_newer(&self) -> bool {
        let Some(have) = self.read_stamp().or_else(|| self.unmarked()) else {
            return false;
        };
        let (Some(mut old), Some(mut new)) = (numbers(&have.version), numbers(self.file.version))
        else {
            return false;
        };
        let length = old.len().max(new.len());
        old.resize(length, 0);
        new.resize(length, 0);
        if new != old {
            return new > old;
        }
        let sha = match (self.id, have.version.as_str()) {
            _ if !have.sha.is_empty() => have.sha,
            // Older launchers wrote down only the version. These two were packed again under the same one.
            (Id::Mochi, "0.1.1") => {
                "37DD178DC55ECC496F602E01475B3FDFB64900129094879C0DFE20FD18683E3A".to_owned()
            }
            (Id::Suite, "0.3.5.8.31") => {
                "7B3DA3E67D8CDE8FAC58BDEF887BF034420879FEEE4B2DF3BA71BAE4F1E52535".to_owned()
            }
            _ => return false,
        };
        !sha.eq_ignore_ascii_case(self.file.sha)
    }

    /// An install from before there were receipts. Only the exact files of that time count, and they are only read once
    /// there is something newer: what somebody else put there stays.
    fn unmarked(&self) -> Option<Stamp> {
        let is_pin = |version, sha: &str| {
            self.file.version == version && self.file.sha.eq_ignore_ascii_case(sha)
        };
        let (version, sha, files): (_, _, &[(&str, &str)]) = match self.id {
            Id::Xess => {
                if is_pin(
                    "3.0.2",
                    "88B8A373F30E33F3558A77A93E634F11B8132FC3047EA1A8EDEEAD32B8471990",
                ) {
                    return None;
                }
                (
                    "3.0.2",
                    "legacy",
                    &[
                        (
                            "libxess.dll",
                            "251659DD84A3E84DE67C886A4186E01F3ECA49B00641906FE38BB6B807E5D5B7",
                        ),
                        (
                            "libxess_fg.dll",
                            "EC5E0C65E075570C6EDE72618BB666D0BE0C2E10B2EA9762C0FE8CB8E375AB27",
                        ),
                        (
                            "libxell.dll",
                            "D2030DCD694FDA8F2EC7E044B13E6DB8F0B56D4BA9113A5EFAD334E3F3DED8C7",
                        ),
                    ],
                )
            }
            Id::Anr => {
                if is_pin(
                    "V.B20",
                    "750885D982B0E58E815004DA698999F3B85F20C84A28C33CC15AE54E555F70AE",
                ) {
                    return None;
                }
                (
                    "V.B20",
                    "legacy",
                    &[(
                        r"dlssg\nvngx_dlssg.dll",
                        "138ABE36A55003847DCF2B18C5E208138FB8E542B263CFEEB36613F362CEE6F6",
                    )],
                )
            }
            Id::Launcher => {
                const SHA: &str =
                    "97831422D2AD41EFAB5C5A1E608F92FB0E0D808821AE067FD172CEFFD897D207";
                if self.file.sha.eq_ignore_ascii_case(SHA) {
                    return None;
                }
                ("0.3.5.143", SHA, &[("AMDNR-Launcher.exe", SHA)])
            }
            Id::Suite | Id::Mochi => return None,
        };
        let known = |(name, sha): &(&str, &str)| has_sha(&under(&self.dir, name), sha);
        files.iter().all(known).then(|| Stamp {
            version: version.to_owned(),
            sha: sha.to_owned(),
        })
    }
}

/// `dir` and a path below it as Windows writes it.
pub fn relative(root: &Path, path: &Path) -> String {
    let below = path.strip_prefix(root).unwrap_or(path);
    let parts: Vec<_> = below
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    parts.join("\\")
}
