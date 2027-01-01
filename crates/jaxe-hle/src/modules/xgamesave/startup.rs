//! "Startup screens: Skip" can use the two non-story containers already in
//! the release. Like larp-more-better's profile import, local settings win.
//! Keep the fallback read-only so a later Play can start without it.

use super::{Version, container_dir, load_version};
use std::path::Path;
use std::sync::{Arc, Mutex};

const NAMES: [&str; 2] = ["Player", "SettingsProfileSettings"];

#[derive(Clone, Default)]
pub(super) struct StartupProfile(Option<Arc<Mutex<Vec<Version>>>>);

/// Never call current() on the package: recovery can prune older versions.
/// Only accept the latest complete manifest with both expected blobs.
fn bundled(source: &Path, name: &str) -> Option<Version> {
    let dir = container_dir(source, name);
    let mut highest = 0;
    for entry in std::fs::read_dir(&dir).ok()? {
        let file = entry.ok()?.file_name();
        if let Some(number) = file
            .to_str()?
            .strip_prefix('v')
            .and_then(|n| n.parse::<u64>().ok())
        {
            highest = highest.max(number);
        }
    }
    if highest == 0 {
        return None;
    }
    // The bundled profile is shared read-only data, never a local save.
    let v = load_version(dir.join(format!("v{highest}")), highest, true).ok()??;
    (v.name == name
        && v.blobs.len() == 2
        && v.blobs.iter().any(|b| b == "Save Game Data")
        && v.blobs.iter().any(|b| b == "Save Game Header")
        && !v.lengths.contains(&0))
    .then_some(v)
}

impl StartupProfile {
    pub(super) fn load(root: &Path, source: &Path) -> Self {
        let mut defaults = Vec::new();
        for name in NAMES {
            let local = container_dir(root, name);
            if local.try_exists().unwrap_or(true) || root.join(name).try_exists().unwrap_or(true) {
                continue;
            }
            let Some(v) = bundled(source, name) else {
                tracing::warn!(
                    name,
                    "startup screens: incomplete profile, using normal setup"
                );
                return Self::default();
            };
            defaults.push(v);
        }
        if defaults.is_empty() {
            return Self::default();
        }
        tracing::info!(
            count = defaults.len(),
            "startup screens: using read-only profile defaults"
        );
        Self(Some(Arc::new(Mutex::new(defaults))))
    }

    pub(super) fn get(&self, dir: &Path, name: &str) -> Option<Version> {
        let defaults = self.0.as_ref()?;
        if !NAMES.contains(&name) || dir.try_exists().unwrap_or(true) {
            return None;
        }
        defaults
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|v| v.name == name)
            .cloned()
    }

    pub(super) fn visible<'a>(&'a self, root: &'a Path) -> impl Iterator<Item = Version> + 'a {
        self.0
            .iter()
            .flat_map(|_| NAMES)
            .filter_map(|name| self.get(&container_dir(root, name), name))
    }

    pub(super) fn forget(&self, name: &str) {
        if !NAMES.contains(&name) {
            return;
        }
        if let Some(defaults) = &self.0 {
            defaults
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|v| v.name != name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{recovery_tests::with_slot, *};
    use std::fs;

    fn fixture(slot: &Container) -> (PathBuf, PathBuf) {
        let package = slot.dir.parent().unwrap().to_owned();
        let local = package.join("local");
        fs::create_dir(&local).unwrap();
        for name in ["Player", "SettingsProfileSettings", "SARC0015"] {
            commit(
                &container_dir(&package, name),
                2,
                name,
                name,
                &[
                    ("Save Game Data", Source::Data(b"defaults")),
                    ("Save Game Header", Source::Data(b"header")),
                ],
            )
            .unwrap();
        }
        (local, package)
    }

    #[test]
    fn skip_exposes_only_setup_without_installing_a_save_and_play_sees_nothing() {
        with_slot(|slot| {
            let (root, package) = fixture(slot);
            let staged = container_dir(&package, "Player").join("v3.new");
            fs::create_dir(&staged).unwrap();
            let p = Provider {
                startup: StartupProfile::load(&root, &package),
                root,
            };
            let names: Vec<_> = p.startup.visible(&p.root).map(|v| v.name).collect();
            assert_eq!(names, ["Player", "SettingsProfileSettings"]);
            for name in names {
                assert_eq!(read(&p.container(&name), None).unwrap().len(), 2);
            }
            assert_eq!(read(&p.container("SARC0015"), None), Err(BLOB_NOT_FOUND));
            assert_eq!(read(&p.container(&slot.name), None), Err(BLOB_NOT_FOUND));
            assert_eq!(fs::read_dir(&p.root).unwrap().count(), 0);
            assert!(staged.exists());
            let play = Provider {
                root: p.root,
                startup: StartupProfile::default(),
            };
            assert_eq!(read(&play.container("Player"), None), Err(BLOB_NOT_FOUND));
        });
    }

    #[test]
    fn first_write_keeps_the_header_locally_and_never_changes_the_package() {
        with_slot(|slot| {
            let (root, package) = fixture(slot);
            let p = Provider {
                startup: StartupProfile::load(&root, &package),
                root,
            };
            let player = p.container("Player");
            let update = Update {
                generation: 0,
                name: player.name.clone(),
                dir: player.dir.clone(),
                startup: player.startup.clone(),
                display: None,
                changes: vec![("Save Game Data".into(), Some(b"mine".to_vec()))],
            };
            assert_eq!(update.submit(), S_OK);
            let v = current(&player.dir).unwrap().unwrap();
            assert_eq!(v.display, "Player");
            assert_eq!(fs::read(v.blob(1)).unwrap(), b"header");
            fs::write(v.blob(1), b"local").unwrap();
            let reopened = Provider {
                startup: StartupProfile::load(&p.root, &package),
                root: p.root.clone(),
            };
            assert_eq!(reopened.startup.visible(&p.root).count(), 1);
            assert_eq!(
                read(&reopened.container("Player"), None).unwrap(),
                [
                    ("Save Game Data".into(), b"mine".to_vec()),
                    ("Save Game Header".into(), b"local".to_vec())
                ]
            );
            let settings = p.container("SettingsProfileSettings");
            assert_eq!(delete(&p, &settings.name), S_OK);
            assert_eq!(read(&settings, None), Err(BLOB_NOT_FOUND));
            assert_eq!(delete(&p, "Player"), S_OK);
            assert_eq!(read(&player, None), Err(BLOB_NOT_FOUND));
            for name in ["Player", "SettingsProfileSettings"] {
                let source = container_dir(&package, name).join("v2");
                assert_eq!(fs::read(source.join("0")).unwrap(), b"defaults");
                assert_eq!(fs::read(source.join("1")).unwrap(), b"header");
            }
        });
    }

    #[test]
    fn incomplete_bundle_falls_back_to_normal_setup_and_leaves_existing_files_alone() {
        with_slot(|slot| {
            let (root, package) = fixture(slot);
            let settings = container_dir(&package, "SettingsProfileSettings");
            fs::create_dir(settings.join("v3")).unwrap();
            assert_eq!(
                StartupProfile::load(&root, &package).visible(&root).count(),
                0
            );
            assert!(settings.join("v2/0").exists());
            fs::remove_dir(settings.join("v3")).unwrap();
            fs::remove_file(settings.join("v2/1")).unwrap();
            assert_eq!(
                StartupProfile::load(&root, &package).visible(&root).count(),
                0
            );
            fs::create_dir(root.join("SettingsProfileSettings")).unwrap();
            fs::create_dir(container_dir(&root, "Player")).unwrap();
            assert_eq!(
                StartupProfile::load(&root, &package).visible(&root).count(),
                0
            );
        });
    }
}
