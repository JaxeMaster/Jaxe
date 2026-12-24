//! The Mods page: VISE, the script extender for Luau mods ([`crate::vise`]), and the mods folder.
use std::path::{Path, PathBuf};
use std::rc::Rc;

use jaxe_gui::{ModRow, Mods};
use jaxe_runtime::mods::{DiscoveredMod, ModStatus, discover_packages, last_failure, save_enabled_override};
use jaxe_gui::slint::ComponentHandle;

use super::view::{refill, s};
use super::{App, open, post};
use crate::vise;

/// The mods of the folder `root`, each with its version, author and description, or why it does not load.
fn rows(root: &Path) -> Vec<ModRow> {
    discover_packages(root).all.iter().map(|found| row(root, found)).collect()
}

fn row(root: &Path, found: &DiscoveredMod) -> ModRow {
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
    ModRow { id: s(&found.id), title: s(found.name()), detail: s(&detail), on: found.enabled }
}

impl App {
    /// The folder native mods load from (`title.mods`).
    fn mods_root(&self) -> Option<PathBuf> {
        let state = self.state.borrow();
        let loaded = state.snapshot.as_ref()?.loaded.as_ref().ok()?;
        loaded.resolved.settings.title.mods.as_deref().map(Path::to_path_buf)
    }

    pub(super) fn fill_mods(&self) {
        let mods = self.ui.global::<Mods>();
        let found = self.mods_root().map(|root| rows(&root)).unwrap_or_default();
        mods.set_found(refill(mods.get_found(), found));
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
        let rows = || rows(folder.path());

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
