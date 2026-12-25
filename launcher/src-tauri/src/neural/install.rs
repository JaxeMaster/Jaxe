//! `Install-NeuralPackage`: a downloaded package into its folder, all of it or nothing.

use std::cmp::Reverse;
use std::fs::{self, File, FileTimes};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::SystemTime;

use crate::files;
use crate::process;
use crate::text;
use crate::ui::{Done, Stop, Ui};
use crate::updates::swap::Lock;

use super::models::is_file;
use super::opti;
use super::packages::{Id, Package, relative};
use super::place;
use super::runtime::LARGEST;
use super::{Kit, under};

/// Where a package is made ready, on the install's drive. It stays when a file of the player's could not be put back.
struct Stage {
    dir: PathBuf,
    keep: bool,
}

impl Stage {
    fn new(root: &Path) -> io::Result<Self> {
        Self::sweep(root);
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let time = SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default();
        let name = format!(
            ".nr-{:x}-{:x}-{}",
            time.as_nanos(),
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = root.join(name);
        fs::create_dir(&dir)?;
        Ok(Self { dir, keep: false })
    }

    /// Removes what launchers that were killed left. A folder that was kept has no package in it.
    fn sweep(root: &Path) {
        let Ok(entries) = fs::read_dir(root) else {
            return;
        };
        for entry in entries.flatten() {
            let (name, dir) = (entry.file_name(), entry.path());
            let is_ours = name.to_str().and_then(|n| n.strip_prefix(".nr-"));
            let is_ours = is_ours.is_some_and(|n| n.split('-').count() == 3);
            if is_ours && !files::is_link(&dir) && dir.join("new").is_dir() {
                let _ = fs::remove_dir_all(dir);
            }
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let done = match self.keep {
            true => self.dir.join("new"),
            false => self.dir.clone(),
        };
        let _ = fs::remove_dir_all(done);
    }
}

/// Moves a file over another in one step, also to another drive: `amdnr` may be a junction to one.
fn shift(from: &Path, to: &Path) -> io::Result<()> {
    match place::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            place::copy(from, to)?;
            // It goes with its folder at the latest.
            let _ = place::remove(from);
            Ok(())
        }
        result => result,
    }
}

/// A file of the package takes its place in one step, so that there is always a whole one. `backup` gets a copy of the
/// old one before that.
fn swap(new: &Path, target: &Path, backup: &Path) -> io::Result<()> {
    fs::create_dir_all(target.parent().unwrap_or(target))?;
    if !target.exists() {
        return shift(new, target);
    }
    if target.is_dir() {
        return Err(invalid("a folder is in the way"));
    }
    fs::create_dir_all(backup.parent().unwrap_or(backup))?;
    let rights = fs::metadata(target)?.permissions();
    let work = || {
        place::copy(target, backup)?;
        fs::set_permissions(backup, rights.clone())?;
        place::unlock(target)?;
        shift(new, target)
    };
    work().inspect_err(|_| {
        // Nothing has changed. A backup would say otherwise.
        let _ = fs::set_permissions(target, rights.clone());
        let _ = place::remove(backup);
    })
}

/// What the player has made or changed is kept: settings, models, and the shaders of a Mochi that is installed. (Both
/// archives have shaders. The usual order is the suite and then Mochi, and the larger suite may arrive last. Only
/// `runtime\` is the suite's alone.)
fn is_kept(package: &Package, name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if name == r"dlssg\nr_fg.ini" {
        return true;
    }
    let Some(rest) = name.strip_prefix(r"dlssnr-amd\") else {
        return false;
    };
    if let Some(shader) = rest.strip_prefix(r"shaders\") {
        let has_mochi = package.dir.join("MochizukiNrRuntime.dll").is_file();
        if package.id == Id::Suite && has_mochi && !shader.starts_with(r"runtime\") {
            return true;
        }
    }
    let (folder, file) = match rest.rsplit_once('\\') {
        Some((folder, file)) => (Some(folder), file),
        None => (None, rest),
    };
    let is_cc = |name: &str| {
        name.strip_prefix("cc_")
            .is_some_and(|rest| !rest.is_empty())
    };
    let stem = file.strip_suffix(".bin").unwrap_or("");
    folder.is_none_or(|f| is_cc(f) && !f.contains('\\'))
        && (is_cc(stem) || stem == "dlssnr" || stem == "dlssnr-small")
}

fn all_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = vec![];
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            match entry.file_type()?.is_dir() {
                true => folders.push(entry.path()),
                false => found.push(entry.path()),
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Puts `archive` in place of what is installed. The archive is checked again right before it is unpacked: it may have
/// waited on the drive. The receipt comes after what was there before. Any error leaves the install as it was.
pub fn install(kit: &Kit, ui: &dyn Ui, package: &Package, archive: &Path) -> Done {
    let _lock = Lock::take(&kit.root).map_err(|_| text!("updates.locked"))?;
    let mut stage = Stage::new(&kit.root)?;
    if !files::sha256(archive)?.eq_ignore_ascii_case(package.file.sha) {
        return Err(invalid("not the expected file").into());
    }
    let from = unpack(package, archive, &stage.dir)?;
    if !package
        .required
        .iter()
        .all(|name| is_file(&under(&from, name)))
    {
        return Err(invalid("the package is not complete").into());
    }
    // An install that ends half way must be missing something, or it would pass for a whole one without a receipt, which
    // is never updated. So what it needs and does not have yet comes after the receipt.
    let rank = |name: &String| {
        let mut required = package.required.iter();
        required.position(|r| r.eq_ignore_ascii_case(name))
    };
    let is_awaited = |name: &String| rank(name).is_some() && !under(&package.dir, name).exists();
    let (mut awaited, mut names): (Vec<_>, Vec<_>) = all_files(&from)?
        .iter()
        .map(|path| relative(&from, path))
        .filter(|name| !name.eq_ignore_ascii_case(&package.stamp))
        .filter(|name| !(under(&package.dir, name).is_file() && is_kept(package, name)))
        .partition(is_awaited);
    let receipt = format!("{}\r\n{}\r\n", package.file.version, package.file.sha);
    fs::write(from.join(&package.stamp), receipt)?;
    names.push(package.stamp.clone());
    if (kit.is_running)(&process::ALL_ENGINES) {
        return Err(invalid("the game is running").into());
    }
    opti::complete_mark(kit, ui)?;

    // The first one is what `Kit::has` goes by.
    awaited.sort_by_key(|name| Reverse(rank(name)));
    names.extend(awaited);
    let old = stage.dir.join("old");
    let mut placed = vec![];
    let mut place = || -> Done {
        for name in &names {
            ui.check()?;
            let new = under(&from, name);
            if name.to_ascii_lowercase().ends_with(".dll") {
                // The next launch compares sizes and times. A new DLL of the same size must not pass for the old one.
                let now = FileTimes::new().set_modified(SystemTime::now());
                File::options().write(true).open(&new)?.set_times(now)?;
            }
            swap(&new, &under(&package.dir, name), &under(&old, name))?;
            placed.push(name);
        }
        Ok(())
    };
    if let Err(stop) = place() {
        for name in placed.iter().rev() {
            let (target, backup) = (under(&package.dir, name), under(&old, name));
            let _ = match backup.exists() {
                true => shift(&backup, &target),
                false => fs::remove_file(&target),
            };
        }
        // What could not be put back is still here.
        stage.keep = all_files(&old).is_ok_and(|left| !left.is_empty());
        return Err(stop);
    }
    if matches!(package.id, Id::Suite | Id::Mochi) {
        // An archive packed again can keep the sizes and times that sync.rs goes by.
        let _ = fs::remove_file(package.dir.join(super::sync::CACHE));
    }
    Ok(())
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

/// The folder with the files of the package as they go into its own.
fn unpack(package: &Package, archive: &Path, stage: &Path) -> Result<PathBuf, Stop> {
    let new = stage.join("new");
    match package.id {
        Id::Launcher => {
            fs::create_dir(&new)?;
            fs::copy(archive, new.join("AMDNR-Launcher.exe"))?;
            files::unblock(&new);
            Ok(new)
        }
        Id::Suite | Id::Mochi => {
            files::unzip(archive, &new, LARGEST)?;
            Ok(new)
        }
        Id::Anr => {
            files::unzip(archive, &new, LARGEST)?;
            Ok(new.join("Apex Neural Rendering FG"))
        }
        Id::Xess => {
            // Only the three runtimes and Intel's licence, not the rest of the SDK.
            files::unzip(archive, &new, LARGEST)?;
            let sdk = stage.join("sdk");
            fs::create_dir(&sdk)?;
            for name in package.required {
                fs::rename(new.join("bin").join(name), sdk.join(name))?;
            }
            fs::rename(new.join("LICENSE.txt"), sdk.join("LICENSE-XeSS.txt"))?;
            Ok(sdk)
        }
    }
}
