//! A profile's settings as a file of its own, to keep or to give to someone else. What belongs to one computer
//! (folders, the card, the monitor) is in no such file, and reading one leaves it alone.

use std::path::Path;

use jaxe_core::config::{Entry, Origins, Section, Shape, Source};
use jaxe_game::graphics_settings::{Graphics, Preset};
use toml::Value;

use super::retired::{self, Part};
use super::{Resolved, Settings, console_preset, layout, parsed};

/// The key that marks a file as an export: every other key it holds is a setting.
const MARK: &str = "settings";
const KEY_BINDS: &str = "input.key_binds";
const PRESET: &str = "graphics.preset";
const CONSOLE: &str = "title.console";
const LARGEST: u64 = 1_048_576;

/// A setting a file can carry: one the Settings page lists, that is not of this computer.
fn movable(entry: &Entry) -> bool {
    let own = entry.shape == Shape::Path || entry.key == "display.monitor" || entry.key.starts_with("driver.");
    layout::find(&entry.key).is_some() && !entry.diagnostic && !own
}

/// Key bindings kept in a file of their own: a folder of this computer, like every other path.
fn binds_file(entry: &Entry) -> bool {
    entry.key == KEY_BINDS && entry.value.as_ref().and_then(Value::as_str).is_some_and(|text| text != "built-in")
}

/// The settings the open profile changes, its own and the ones it inherits. The graphics preset and the key bindings
/// are offered even at their defaults: the first depends on the console, and a file without the second leaves the
/// reader's own.
pub fn exported(resolved: &Resolved) -> Vec<(String, Value)> {
    resolved
        .entries()
        .into_iter()
        .filter(|entry| movable(entry) && !binds_file(entry))
        .filter(|entry| entry.source != Source::Default || matches!(entry.key.as_str(), PRESET | KEY_BINDS))
        .filter_map(|entry| Some((entry.key, entry.value?)))
        .collect()
}

/// A file holding `values`, some or all of [`exported`].
pub fn export(values: &[(String, Value)]) -> Result<String, String> {
    let mut table = toml::Table::new();
    for (key, value) in values {
        Part::set(&mut table, key, value.clone());
    }
    let body = toml::to_string(&table).map_err(|error| error.to_string())?;
    Ok(format!("{MARK} = \"jaxe\"\n\n{body}"))
}

#[derive(Debug, PartialEq)]
pub struct Change {
    pub key: String,
    /// None removes the key: the setting goes back to its default.
    pub value: Option<Value>,
    /// The file sets it; otherwise it is a setting the file leaves at its default.
    pub given: bool,
}

#[derive(Debug, PartialEq)]
pub struct Import {
    /// Every setting a file can carry, as the file has it.
    pub changes: Vec<Change>,
    /// How many settings of the file this build does not have.
    pub unknown: usize,
    /// The settings whose value in the file this build refuses.
    pub refused: Vec<String>,
}

pub fn read(file: &Path) -> Result<String, String> {
    let meta = file.metadata().map_err(|error| format!("Couldn’t open the file: {error}"))?;
    if !meta.is_file() || meta.len() > LARGEST {
        return Err("Choose a settings file up to 1 MB.".to_owned());
    }
    std::fs::read_to_string(file).map_err(|error| format!("Couldn’t read the file: {error}"))
}

fn leaves(table: &toml::Table) -> usize {
    table.values().map(|value| value.as_table().map_or(1, leaves)).sum()
}

/// What `text` changes in the open profile of `resolved`. A whole config.toml reads too, by its top part.
pub fn import(text: &str, resolved: &Resolved) -> Result<Import, String> {
    let mut table: toml::Table = text.parse().map_err(|error: toml::de::Error| format!("This isn’t a settings file: {}", error.message()))?;
    let mark = table.remove(MARK);
    table.remove("profile");
    retired::fold_config(&mut table);

    let mut defaults = Settings::default();
    defaults.apply_gpu_defaults(&Origins::default(), resolved.settings.driver.gpu);
    let preset = Part::get(&table, PRESET).and_then(|value| value.try_into::<Preset>().ok()).unwrap_or_else(|| {
        let console = Part::get(&table, CONSOLE).and_then(|value| value.try_into().ok());
        console_preset(console.unwrap_or(resolved.settings.title.console))
    });
    defaults.graphics = Graphics { preset, ..Graphics::preset_values(preset) };
    let mut entries = Vec::new();
    defaults.entries("", &Origins::default(), &mut entries);

    let (_, inherited) = resolved.inherited();
    let (mut changes, mut refused, mut found) = (Vec::new(), Vec::new(), false);
    for entry in &entries {
        let given = Part::get(&table, &entry.key);
        Part::remove(&mut table, &entry.key);
        if !movable(entry) {
            continue;
        }
        let (value, given) = match given {
            Some(value) => {
                found = true;
                let Ok(value) = parsed(&entry.key, &value.to_string()) else {
                    refused.push(entry.title.clone());
                    continue;
                };
                if binds_file(&Entry { value: Some(value.clone()), ..entry.clone() }) {
                    continue;
                }
                (Some(value), true)
            }
            None if entry.key == KEY_BINDS => continue,
            // A profile that only drops the key would take the base file's value instead of the default.
            None if *inherited.of(&entry.key) != Source::Default => (entry.value.clone(), false),
            None => (None, false),
        };
        changes.push(Change { key: entry.key.clone(), value, given });
    }
    if mark.is_none() && !found {
        return Err("This file has no settings to import.".to_owned());
    }
    Ok(Import { changes, unknown: if mark.is_some() { leaves(&table) } else { 0 }, refused })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{resolve, write_all};

    fn open(text: &str, profile: Option<&str>) -> (tempfile::TempDir, Resolved) {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config.toml");
        std::fs::write(&file, text).unwrap();
        let resolved = resolve(Some(&file), profile, &[]).unwrap();
        (folder, resolved)
    }

    /// Every change of the import written, the ones the file leaves at default too.
    fn apply(text: &str, onto: &Resolved) -> Resolved {
        let import = import(text, onto).unwrap();
        let changes: Vec<_> = import.changes.iter().map(|change| (change.key.as_str(), change.value.as_ref())).collect();
        write_all(&onto.file, onto.profile.as_deref(), &changes).unwrap();
        resolve(Some(&onto.file), onto.profile.as_deref(), &[]).unwrap()
    }

    fn values(resolved: &Resolved) -> Vec<(String, Option<Value>)> {
        resolved.entries().into_iter().filter(movable).map(|entry| (entry.key, entry.value)).collect()
    }

    const SOURCE: &str = "game = '/mine'\n[paths]\nsaves = '/mine/saves'\n\
        [display]\nupscaler = 'fsr4'\nframe_interval = 16.667\nmonitor = 'DP-1'\nperf_hud = 'full'\nhud_config = '/mine/hud'\n\
        [graphics]\npreset = 'ps5_pro'\nlod_scale = 1.35\n[driver]\nvulkan = 'radv'\n\
        [input]\nmouse_sensitivity = 1.5\nkey_binds = { keys = 'Space=INPUT_JUMP' }\n[audio]\nmute = true\n";

    #[test]
    fn a_whole_import_copies_the_settings_and_nothing_of_the_computer() {
        const OTHER: &str = "game = '/theirs'\n[paths]\nsaves = '/theirs/saves'\n\
            [display]\nvsync = true\nmonitor = 'HDMI-A-1'\nperf_hud = 'mini'\n[graphics]\ngrass_lod = 0.5\n\
            [title]\nsplash = false\n[profile.deck.display]\nhdr = true\n";
        for profile in [None, Some("deck")] {
            let (_source, source) = open(SOURCE, None);
            let text = export(&exported(&source)).unwrap();
            assert!(!text.contains("/mine") && !text.contains("DP-1") && !text.contains("radv"), "{text}");
            let (_folder, before) = open(OTHER, profile);

            let after = apply(&text, &before);

            assert_eq!(after.settings.paths, before.settings.paths);
            assert_eq!(after.settings.game, before.settings.game);
            assert_eq!(after.settings.display.monitor, before.settings.display.monitor);
            assert_eq!(after.settings.driver, before.settings.driver);
            // An unset graphics value and its preset's own value run the same.
            let preset = Graphics::preset_values(source.settings.graphics.preset);
            let (mut differ, mut presets) = (Vec::new(), Vec::new());
            Settings { graphics: preset, ..Settings::default() }.entries("", &Origins::default(), &mut presets);
            for ((key, want), (_, got)) in values(&source).into_iter().zip(values(&after)) {
                let unset = presets.iter().find(|entry| entry.key == key).and_then(|entry| entry.value.clone());
                if got.clone().or(unset.clone()) != want.clone().or(unset) {
                    differ.push((key, want, got));
                }
            }
            assert!(differ.is_empty(), "into {profile:?}: {differ:?}");
        }
    }

    #[test]
    fn the_settings_a_file_sets_are_told_from_the_ones_it_leaves_at_default() {
        let (_folder, resolved) = open("[audio]\nmute = true\n", None);

        let import = import("settings = 'jaxe'\n[display]\nvsync = true\n", &resolved).unwrap();

        let change = |key: &str| import.changes.iter().find(|change| change.key == key).unwrap();
        assert_eq!(change("display.vsync"), &Change { key: "display.vsync".into(), value: Some(true.into()), given: true });
        assert_eq!(change("audio.mute"), &Change { key: "audio.mute".into(), value: None, given: false });
    }

    #[test]
    fn a_file_without_a_preset_takes_the_one_of_its_own_console() {
        // The base file's preset makes the profile's reset write the file's preset out.
        let (_folder, before) = open("[graphics]\npreset = 'ps5_pro'\n[profile.deck]\n", Some("deck"));

        let after = apply("[title]\nconsole = 'series-s'\n", &before);

        assert_eq!(after.settings.graphics.preset, Preset::SeriesS);
    }

    #[test]
    fn a_key_bindings_file_stays_on_its_computer_and_a_reader_keeps_its_own() {
        let (_mine, mine) = open("[input]\nkey_binds = '/mine/keys.txt'\n", None);
        let text = export(&exported(&mine)).unwrap();
        assert!(!text.contains("key_binds"), "{text}");
        let (_theirs, theirs) = open("[input]\nkey_binds = '/theirs/keys.txt'\n", None);
        assert_eq!(apply(&text, &theirs).settings.input, theirs.settings.input);
    }

    #[test]
    fn a_file_is_refused_unless_it_holds_settings_and_a_bad_value_is_left_out() {
        let (_folder, resolved) = open("", None);
        let cases = [
            ("only this computer's", "game = '/g'\n[paths]\nsaves = '/s'\n", Err(())),
            ("not TOML", "upscaler: fsr4", Err(())),
            ("a bad value", "settings = 'jaxe'\n[display]\nupscaler = 'magic'\nvsync = true\n", Ok(1)),
            ("a value out of range", "settings = 'jaxe'\n[graphics]\nlod_scale = nan\n", Ok(1)),
            ("all defaults", "settings = 'jaxe'\n", Ok(0)),
            ("a config.toml", "game = '/g'\n[display]\nvsync = true\n", Ok(0)),
        ];
        for (name, text, expected) in cases {
            let got = import(text, &resolved).map(|import| import.refused.len()).map_err(|_| ());
            assert_eq!(got, expected, "{name}");
        }
    }

    #[test]
    fn a_setting_this_build_does_not_have_is_counted_and_the_rest_is_read() {
        let (_folder, resolved) = open("", None);
        let import = import("settings = 'jaxe'\n[display]\nvsync = true\nholograms = true\n", &resolved).unwrap();
        assert_eq!(import.unknown, 1);
        assert!(import.changes.contains(&Change { key: "display.vsync".into(), value: Some(Value::Boolean(true)), given: true }));
    }
}
