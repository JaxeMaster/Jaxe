//! The Mods page: VISE, the script extender for Luau mods ([`crate::vise`]), and the mods folder.
use std::path::{Path, PathBuf};
use std::rc::Rc;

use jaxe_gui::{ModRow, Mods};
use jaxe_runtime::mods::install::{self, Installed, Previous};
use jaxe_runtime::mods::{DiscoveredMod, ModStatus, discover_packages, last_failure, save_enabled_override, switched_on};
use jaxe_gui::slint::{ComponentHandle, Model, ModelRc};

use super::view::{refill, s};
use super::{App, open, post};
use crate::kerosene::{self, Offer};
use crate::settings::Settings;
use crate::vise;

/// The mods of the folder `root`, each with its version, author and description, or why it does not load.
fn rows(root: &Path, found: &[DiscoveredMod], previous: &[Previous]) -> Vec<ModRow> {
    found.iter().map(|found| row(root, found, previous.iter().any(|old| old.id == found.id))).collect()
}

/// The mods that were removed and not put back.
fn removed(found: &[DiscoveredMod], previous: Vec<Previous>) -> Vec<ModRow> {
    previous
        .into_iter()
        .filter(|old| found.iter().all(|found| found.id != old.id))
        .map(|old| {
            let detail = if old.version.is_empty() { "Removed".to_owned() } else { format!("Removed · {}", old.version) };
            ModRow { id: s(&old.id), title: s(&old.name), detail: s(&detail), on: false, previous: true }
        })
        .collect()
}

/// What an install did, for the banner. `on`: the mod loads at the next start.
fn told(done: &Installed, on: bool) -> String {
    let Installed { name, version, replaced, kept, .. } = done;
    let what = format!("{name} {version}");
    let what = what.trim_end();
    let settings = if *kept > 0 { " Your settings were kept." } else { "" };
    let next = if on { "" } else { " Switch it on to load it." };
    match replaced {
        Some(old) if old == version => format!("{what} installed again.{settings}{next}"),
        Some(old) if !old.is_empty() => format!("{what} replaced {old}.{settings}{next}"),
        Some(_) => format!("{what} updated.{settings}{next}"),
        None => format!("{what} installed.{settings}{next}"),
    }
}

fn row(root: &Path, found: &DiscoveredMod, previous: bool) -> ModRow {
    let by = if found.author.is_empty() { String::new() } else { format!("by {}", found.author) };
    let failed = found.library.as_deref().and_then(|library| last_failure(root, library));
    let detail = match (&found.status, failed) {
        (ModStatus::Failed(why), _) => format!("Cannot load: {why}"),
        (ModStatus::Active, Some(why)) => format!("Did not load at the last start: {why}"),
        (status, _) => {
            let off = if *status == ModStatus::Disabled { "Switched off: turn it on to load it" } else { "" };
            let parts = [off, &found.version, &by, &found.description];
            parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
        }
    };
    ModRow { id: s(&found.id), title: s(found.name()), detail: s(&detail), on: found.enabled, previous }
}

impl App {
    /// The folder native mods load from (`title.mods`).
    fn mods_root(&self) -> Option<PathBuf> {
        self.mods_settings()?.title.mods.as_deref().map(Path::to_path_buf)
    }

    fn mods_settings(&self) -> Option<Settings> {
        let state = self.state.borrow();
        Some(state.snapshot.as_ref()?.loaded.as_ref().ok()?.resolved.settings.clone())
    }

    /// Whether the mods folder may change now: not while the game runs from it or another install does.
    fn mods_free(&self) -> bool {
        self.app().get_free()
    }

    /// Runs an install off the UI thread, then says what it did.
    fn install_mod(&self, doing: String, failed: String, job: impl FnOnce(&Path) -> Result<Installed, String> + Send + 'static) {
        let Some(root) = self.mods_root() else {
            return self.app().set_message(s("There is no mods folder: check title.mods in the config file."));
        };
        let mods = self.ui.global::<Mods>();
        mods.set_assets_busy(true);
        mods.set_installing(s(&doing));
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&root)))
                .unwrap_or_else(|_| Err("the launcher hit an error of its own".to_owned()));
            let on = result.as_ref().is_ok_and(|done| switched_on(&root, &done.id));
            post(move |app| {
                let mods = app.ui.global::<Mods>();
                mods.set_assets_busy(false);
                mods.set_installing(s(""));
                app.fill_mods();
                match result {
                    Ok(done) => app.success(told(&done, on)),
                    Err(why) => app.app().set_message(s(format!("{failed}: {why}."))),
                }
            });
        });
    }

    pub(super) fn install_zip(&self, zip: PathBuf) {
        let name = zip.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.install_mod(format!("Installing {name}…"), format!("{name} was not installed"), move |root| install::install_zip(root, &zip));
    }

    /// Changes the mods folder and shows it anew; `done` is what to say when it worked.
    fn change_mods(&self, change: impl FnOnce(&Path) -> Result<(), String>, done: String) {
        let Some(root) = self.mods_root().filter(|_| self.mods_free()) else { return };
        let result = change(&root);
        self.fill_mods();
        match result {
            Ok(()) => self.success(done),
            Err(why) => self.app().set_message(s(format!("That did not work: {why}."))),
        }
    }

    /// The name of a mod in the folder or a removed one, as its row shows it.
    fn mod_title(&self, id: &str) -> String {
        let mods = self.ui.global::<Mods>();
        let title = |rows: ModelRc<ModRow>| rows.iter().find(|row| row.id == id).map(|row| row.title.to_string());
        title(mods.get_found()).or_else(|| title(mods.get_removed())).unwrap_or_else(|| id.to_owned())
    }

    pub(super) fn fill_mods(&self) {
        let mods = self.ui.global::<Mods>();
        let root = self.mods_root();
        let found = root.as_deref().map(|root| discover_packages(root).all).unwrap_or_default();
        let previous = root.as_deref().map(install::previous).unwrap_or_default();
        let shown = root.as_deref().map(|root| rows(root, &found, &previous)).unwrap_or_default();
        mods.set_found(refill(mods.get_found(), shown));
        mods.set_removed(refill(mods.get_removed(), removed(&found, previous)));
        let version = kerosene::VERSION;
        let (label, detail) = match root.and_then(|_| kerosene::offer(&found)) {
            Some(Offer::Get) => ("Get", format!("A mod menu, opened with F4. Get downloads version {version} and switches it on.")),
            Some(Offer::Update(old)) if old.is_empty() => ("Update", format!("Version {version} is ready. Your settings are kept.")),
            Some(Offer::Update(old)) => ("Update", format!("Version {version} is ready, you have {old}. Your settings are kept.")),
            None => ("", String::new()),
        };
        mods.set_kerosene(s(label));
        mods.set_kerosene_detail(s(&detail));
        mods.set_vise_on(vise::enabled());
        if !mods.get_assets_busy() {
            let status = if vise::installed() {
                format!("VISE {} is installed. Mods that read keys need your user in the input group.", vise::VERSION)
            } else {
                format!("VISE {} downloads from its release when switched on.", vise::VERSION)
            };
            mods.set_vise_status(s(&status));
        }
    }

    pub(super) fn wire_mods(self: &Rc<Self>) {
        let mods = self.ui.global::<Mods>();
        let me = self.clone();
        mods.on_set_vise(move |on| {
            let mods = me.ui.global::<Mods>();
            if !on || vise::installed() {
                if let Err(error) = vise::set_enabled(on) {
                    mods.set_vise_status(s(&format!("Could not save the choice: {error}")));
                }
                me.fill_mods();
                return;
            }
            mods.set_assets_busy(true);
            mods.set_vise_status(s(&format!("Downloading VISE {}…", vise::VERSION)));
            std::thread::spawn(move || {
                let reporter = crate::run::report::Reporter::new(false);
                let result = vise::install(&reporter).and_then(|()| vise::set_enabled(true).map_err(|e| e.to_string()));
                post(move |app| {
                    let mods = app.ui.global::<Mods>();
                    mods.set_assets_busy(false);
                    app.fill_mods();
                    if let Err(error) = result {
                        mods.set_vise_status(s(&format!("VISE could not be installed: {error}")));
                    }
                });
            });
        });
        let me = self.clone();
        mods.on_set_mod(move |id, on| {
            if let Some(Err(error)) = me.mods_root().map(|root| save_enabled_override(&root, &id, on)) {
                me.app().set_message(s(&format!("Could not save the choice: {error}")));
            }
            me.fill_mods();
        });
        let me = self.clone();
        mods.on_install_zip(move || {
            if me.mods_free() && let Some(zip) = jaxe_gui::pick_zip("Install a mod") {
                me.install_zip(zip);
            }
        });
        let me = self.clone();
        mods.on_get_kerosene(move || {
            let Some(settings) = me.mods_settings().filter(|_| me.mods_free()) else { return };
            let doing = format!("Downloading {} {}…", kerosene::NAME, kerosene::VERSION);
            me.install_mod(doing, format!("{} was not installed", kerosene::NAME), move |root| {
                kerosene::install(&settings, root, &crate::run::report::Reporter::new(false))
            });
        });
        let me = self.clone();
        mods.on_remove(move |id| {
            let done = format!("{} removed. Restore below brings it back.", me.mod_title(&id));
            me.change_mods(|root| install::remove(root, &id), done);
        });
        let me = self.clone();
        mods.on_restore(move |id| {
            let old = me.mods_root().and_then(|root| install::previous(&root).into_iter().find(|old| id == old.id));
            let was_there = me.ui.global::<Mods>().get_found().iter().any(|row| row.id == id);
            let what = old.map_or_else(|| id.to_string(), |old| format!("{} {}", old.name, old.version));
            let next = if was_there { "Restore again undoes this." } else { "Switch it on to load it." };
            me.change_mods(|root| install::restore(root, &id), format!("{} is back. {next}", what.trim_end()));
        });
        let me = self.clone();
        mods.on_review_delete(move |id| {
            let mods = me.ui.global::<Mods>();
            mods.set_deleting_title(s(format!("Delete {} for good?", me.mod_title(&id))));
            mods.set_deleting_detail(s("This deletes the mod and the settings in its folder. It cannot be undone."));
            mods.set_deleting(id);
        });
        let me = self.clone();
        mods.on_confirm_delete(move || {
            let mods = me.ui.global::<Mods>();
            let id = mods.get_deleting();
            mods.set_deleting(s(""));
            let done = format!("{} deleted.", me.mod_title(&id));
            me.change_mods(|root| install::forget_previous(root, &id), done);
        });
        let me = self.clone();
        mods.on_cancel_delete(move || me.ui.global::<Mods>().set_deleting(s("")));
        let me = self.clone();
        mods.on_open_mods(move || {
            if let Some(root) = me.mods_root()
                && std::fs::create_dir_all(&root).is_ok()
            {
                open(&root.display().to_string());
            }
        });
        mods.on_open_scripts(move || {
            let scripts = vise::scripts();
            if std::fs::create_dir_all(&scripts).is_ok() {
                open(&scripts.display().to_string());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mod_put_in_the_folder_is_listed_off_and_its_switch_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().join("lights");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("liblights.so"), b"elf").unwrap();
        let about = "name = 'Lights'\nversion = '1.2'\nauthor = 'Ann'\ndescription = 'Brighter lamps.'\nlibrary = 'liblights.so'\n";
        std::fs::write(dir.join("mod.toml"), about).unwrap();
        let rows = || rows(folder.path(), &discover_packages(folder.path()).all, &[]);

        let listed = rows();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].title.as_str(), listed[0].on), ("Lights", false));
        assert_eq!(listed[0].detail, "Switched off: turn it on to load it · 1.2 · by Ann · Brighter lamps.");

        save_enabled_override(folder.path(), &listed[0].id, true).unwrap();
        assert!(rows()[0].on);
        assert_eq!(rows()[0].detail, "1.2 · by Ann · Brighter lamps.");

        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        for (start, detail) in [
            (now + 5, "Did not load at the last start: it needs lamps."),
            // The file was put there after that start.
            (now - 60, "1.2 · by Ann · Brighter lamps."),
        ] {
            let record = format!("failed\t{start}\tlights/liblights.so\tit needs lamps.\n");
            std::fs::write(folder.path().join(".last-load"), record).unwrap();
            assert_eq!(rows()[0].detail, detail);
        }

        std::fs::remove_file(dir.join("liblights.so")).unwrap();
        assert!(rows()[0].detail.starts_with("Cannot load: "), "{:?}", rows()[0].detail);
    }
}
