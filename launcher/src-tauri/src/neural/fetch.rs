//! Getting packages: at once when the player asks for one, and quietly in the background for the next start.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::files::{self, TempDir};
use crate::net;
use crate::pairs::Pairs;
use crate::process;
use crate::ui::{Done, Ui};

use super::packages::{Id, Package};
use super::runtime::tolerate;
use super::{Kit, install};

/// How long a transfer that failed is left alone.
const PAUSE: Duration = Duration::from_secs(12 * 60 * 60);

/// Background transfers of Windows (BITS): they are slow on purpose, go on while no launcher runs, and both launchers
/// see each other's by their name.
pub trait Transfers {
    /// The transfer of this package into this file.
    fn find(&self, id: Id, file: &Path) -> Option<Transfer>;
    /// Starts one. It does not wait for the network.
    fn start(&self, package: &Package, file: &Path) -> Result<(), String>;
    /// The file appears in its place.
    fn complete(&self, id: Id, file: &Path) -> Result<(), String>;
    fn cancel(&self, id: Id, file: &Path) -> Result<(), String>;
}

pub struct Transfer {
    pub url: String,
    /// The SHA-256 the file should have.
    pub sha: String,
    pub state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum State {
    Running,
    Failed,
    Done,
}

/// `$Root\.jaxe-packages`, with `<id>.pkg`, and `<id>.attempt` for when it was last asked for.
struct Pending {
    dir: PathBuf,
    file: PathBuf,
    attempt: PathBuf,
}

impl Kit {
    fn pending(&self, id: Id) -> Pending {
        let dir = self.root.join(".jaxe-packages");
        Pending {
            file: dir.join(format!("{}.pkg", id.name())),
            attempt: dir.join(format!("{}.attempt", id.name())),
            dir,
        }
    }

    /// `Request-NeuralPackage`: downloads and installs the package now, also over one that is there.
    pub fn request(&self, ui: &dyn Ui, transfers: &dyn Transfers, id: Id) -> Done<bool> {
        let package = self.package(id);
        let pending = self.pending(id);
        if pending.attempt.is_file() {
            // This takes the place of what was to come in the background.
            if transfers.find(id, &pending.file).is_some() {
                let _ = transfers.cancel(id, &pending.file);
            }
            let _ = fs::remove_file(&pending.file);
        }
        let work = || -> Done<bool> {
            let dir = TempDir::new(id.name())?;
            let file = dir.path().join("package.pkg");
            let pin = &package.file;
            net::download_checked(ui, id.title(), &[pin.url], pin.sha, &file, 1100)?;
            install::install(self, ui, &package, &file)?;
            Ok(true)
        };
        tolerate(work())
    }

    /// `Update-NeuralPackage`: moves an installed package on to the pin. A start never waits for the network here: it
    /// installs what has arrived, or asks Windows to fetch it for a later one. What goes wrong keeps the old package.
    pub fn update(&self, ui: &dyn Ui, transfers: &dyn Transfers, id: Id) -> Done {
        let package = self.package(id);
        if !package.is_newer() {
            return Ok(());
        }
        ui.check()?;
        let _ = self.advance(ui, transfers, &package);
        ui.check()
    }

    fn advance(
        &self,
        ui: &dyn Ui,
        transfers: &dyn Transfers,
        package: &Package,
    ) -> Result<(), String> {
        let pending = self.pending(package.id);
        let text = |e: std::io::Error| e.to_string();
        fs::create_dir_all(&pending.dir).map_err(text)?;
        let (id, file) = (package.id, pending.file.as_path());
        if let Some(transfer) = transfers.find(id, file) {
            let is_ours = transfer.url == package.file.url
                && transfer.sha.eq_ignore_ascii_case(package.file.sha);
            match transfer.state {
                State::Running if is_ours => return Ok(()),
                State::Done if is_ours => transfers.complete(id, file)?,
                _ => return transfers.cancel(id, file),
            }
        }
        if pending.file.is_file() {
            if (self.is_running)(&process::ALL_ENGINES) {
                return Ok(());
            }
            let installed = install::install(self, ui, package, &pending.file).is_ok();
            // A locked file of the install is tried again at the next start. A wrong download is fetched again.
            let is_wrong = || {
                files::sha256(&pending.file)
                    .is_ok_and(|sha| !sha.eq_ignore_ascii_case(package.file.sha))
            };
            if installed || is_wrong() {
                fs::remove_file(&pending.file).map_err(text)?;
            }
            return Ok(());
        }
        if was_tried(&pending.attempt, package.file.sha) {
            return Ok(());
        }
        fs::write(&pending.attempt, package.file.sha).map_err(text)?;
        transfers.start(package, &pending.file)
    }

    /// `Update-PlayPackages`: of the packages this start uses.
    pub fn update_for_play(
        &self,
        ui: &dyn Ui,
        transfers: &dyn Transfers,
        needs_xess: bool,
        needs_anr: bool,
        amdnr: Option<&Pairs>,
    ) -> Done {
        if needs_xess && self.has_xess() {
            self.update(ui, transfers, Id::Xess)?;
        }
        if self.has_own_opti() {
            return Ok(());
        }
        if needs_anr && self.has_anr() {
            self.update(ui, transfers, Id::Anr)?;
        }
        let Some(amdnr) = amdnr.filter(|_| self.has_suite()) else {
            return Ok(());
        };
        self.update(ui, transfers, Id::Suite)?;
        let runtime = amdnr.text("Runtime");
        if is_mochi(runtime) && self.has_mochi() && !self.has_alternative(runtime) {
            self.update(ui, transfers, Id::Mochi)?;
        }
        if self.has_launcher() {
            self.update(ui, transfers, Id::Launcher)?;
        }
        Ok(())
    }
}

/// Whether this runtime needs the Mochi package: Auto takes it when there is no other.
pub fn is_mochi(runtime: &str) -> bool {
    let start = runtime.get(..5).unwrap_or("");
    runtime.eq_ignore_ascii_case("Auto") || start.eq_ignore_ascii_case("Mochi")
}

/// Whether this very file was asked for in the last twelve hours.
fn was_tried(attempt: &Path, sha: &str) -> bool {
    let time = fs::metadata(attempt).and_then(|m| m.modified());
    let recent =
        time.is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or_default() < PAUSE);
    recent && fs::read_to_string(attempt).is_ok_and(|text| text.eq_ignore_ascii_case(sha))
}
