//! Which engine runs: the newest, or the older one kept for RX 6000 cards. That one is not shipped but downloaded.

use std::path::{Path, PathBuf};
use std::{fs, io};

use crate::ctx::Ctx;
use crate::files::{self, TempDir};
use crate::hardware::{Gen, Hardware};
use crate::ini;
use crate::install::Install;
use crate::launch::Run;
use crate::net;
use crate::settings::Settings;
use crate::text;
use crate::ui::{Done, Kind, Stop, Ui};

/// `$Rx6000Ver`.
const VERSION: &str = "3";
/// `$Rx6000Urls`.
const URLS: [&str; 2] = [
    "https://github.com/JaxeMaster/Jaxe/releases/download/rx6000-engine-3/jaxe-rx6000-engine-3.zip",
    "https://git.gtahub.st/MrEikka/jaxe/releases/download/rx6000-engine-3/jaxe-rx6000-engine.zip",
];
/// `$Rx6000Sha`.
const SHA256: &str = "2C0AABCA62C44169E2B4016985F795810D4C69D9E993C1D6DCDE1AE9C1F79C8A";
/// The package's zip is checked, so this only stops one that unpacks without end.
const LARGEST: u64 = 2 << 30;
const SHADERS: &str = "shader-replace-rx6000";

/// `$Rx6000Stamp`.
fn stamp(install: &Install) -> PathBuf {
    install.bin().join("jaxe-rx6000.ver")
}

/// The version of the package in `bin`, empty without one.
pub fn package_version(install: &Install) -> String {
    let bytes = fs::read(stamp(install)).unwrap_or_default();
    ini::decode_text(&bytes).trim().to_owned()
}

fn is_current(install: &Install) -> bool {
    package_version(install) == VERSION
}

/// `Test-WantOldEngine`: these settings need the RX 6000 package. The benchmark always runs the newest engine, because
/// the older one predates its route script.
pub fn wants_package(hardware: &Hardware, settings: &Settings, run: Run) -> bool {
    !super::driver::enabled(settings)
        && !run.is_bench()
        && (settings.is("Engine", "RX 6000 build")
            || (!settings.is("Engine", "Newest") && hardware.generation == Gen::Rdna2))
}

/// `Test-OldEngine`: the older program runs only when picked, or on RX 6000 cards with Auto while the package's current
/// shaders, which work with the newest program, are missing.
pub fn runs_old_engine(
    install: &Install,
    hardware: &Hardware,
    settings: &Settings,
    run: Run,
) -> bool {
    let shaders_do =
        hardware.generation == Gen::Rdna2 && settings.is("Engine", "Auto") && is_current(install);
    wants_package(hardware, settings, run) && install.has_rx6000_engine() && !shaders_do
}

/// `Select-PlayEngine`. `run`: a benchmark always takes the newest.
pub fn select_engine(
    install: &Install,
    hardware: &Hardware,
    settings: &Settings,
    run: Run,
) -> PathBuf {
    match runs_old_engine(install, hardware, settings, run) {
        true => install.rx6000_engine(),
        false => install.engine(),
    }
}

/// `Use-Engine`: downloads the RX 6000 engine when these settings need it, and says which one to run.
pub fn use_engine(
    ctx: &Ctx,
    ui: &dyn Ui,
    hardware: &Hardware,
    settings: &Settings,
    run: Run,
) -> Done<PathBuf> {
    let install = &ctx.install;
    let there = install.has_rx6000_engine() && is_current(install);
    if wants_package(hardware, settings, run) && !there {
        match fetch(install, ui, &URLS, SHA256) {
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            Err(_) if !install.has_rx6000_engine() => {
                ui.say(Kind::Warning, vec![text!("start.noOldEngine")])
            }
            // An older package still works. The next Play tries again.
            Ok(()) | Err(_) => {}
        }
    }
    Ok(select_engine(install, hardware, settings, run))
}

pub(super) fn fetch(install: &Install, ui: &dyn Ui, urls: &[&str], sha: &str) -> Done {
    // On the install's drive, so that the files only have to be moved into place.
    let dir = TempDir::inside(&install.root, "rx6000")?;
    let (zip, new) = (dir.path().join("pkg.zip"), dir.path().join("new"));
    net::download_checked(ui, "RX 6000 engine", urls, sha, &zip, 240)?;
    files::unzip(&zip, &new, LARGEST)?;
    if !new.join("jaxe-rx6000.exe").is_file() {
        return Err(text!("app.wrongFile", "RX 6000 engine").into());
    }
    Ok(place(install, &new, &dir.path().join("old"))?)
}

/// Puts a complete package into `bin`. Without its version file a half replaced one counts as missing.
fn place(install: &Install, new: &Path, old: &Path) -> io::Result<()> {
    let bin = install.bin();
    let shaders = bin.join(SHADERS);
    match fs::remove_file(stamp(install)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    // The older package's shaders must not mix with the new ones. They come back when the rest fails.
    let had = shaders.exists();
    if had {
        files::patiently(|| fs::rename(&shaders, old))?;
    }
    if let Err(error) = move_tree(new, &bin) {
        if had {
            let _ = fs::remove_dir_all(&shaders);
            let _ = fs::rename(old, &shaders);
        }
        return Err(error);
    }
    files::write_whole(&stamp(install), VERSION.as_bytes())
}

/// Moves every file of `from` to its place under `to`, over one that is there. Each is replaced at once, so an engine
/// that cannot be replaced stays whole.
fn move_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            move_tree(&entry.path(), &target)?;
        } else {
            files::patiently(|| fs::rename(entry.path(), &target))?;
        }
    }
    Ok(())
}
