//! Each mod's settings as it registered them the last time the title started with it, for the
//! launcher's Mods page. The title writes the record; the launcher reads it, and writes the values
//! the title then starts with.
//!
//! `<folder>/.jaxe/settings/<mod-id>.toml` holds one `[[setting]]` per setting but the buttons,
//! in the order the mod registered them:
//!
//! ```toml
//! [[setting]]
//! key = "scale"
//! label = "Scale"
//! description = "How large the badge is."
//! kind = "float"
//! default = 1.0
//! min = 0.5
//! max = 2.0
//! step = 0.05
//! ```
//!
//! `kind` is `bool`, `int`, `float` or `choice`; a choice has `options` instead of the range. The
//! values are in `.jaxe/config/<mod-id>.toml`, as the title keeps them: a setting never changed
//! is not there, and one the file has wrong is at its default, or inside its range.
//!
//! A setting whose key is `<switch>.<name>` belongs to the bool setting `<switch>` of the same
//! mod, and is switched off with it, or with a switch that one belongs to in turn: the page shows
//! it greyed out.
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use super::{ConfigKind, ModConfigRow};
use super::packages::{is_valid_mod_id, write_file_atomic};

/// One setting of a mod, at the value the title will start with.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedSetting {
    pub key: String,
    pub label: String,
    pub description: String,
    pub kind: ConfigKind,
    /// The switch it belongs to is off.
    pub switched_off: bool,
}

/// The keys of the switches a setting belongs to, from its own: the one right above it first.
fn switches_of(key: &str) -> impl Iterator<Item = &str> {
    key.rmatch_indices('.').map(|(at, _)| &key[..at])
}

/// A value for [`save_setting`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SavedValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Choice(u32),
}

fn record_path(folder: &Path, mod_id: &str) -> PathBuf {
    folder
        .join(".jaxe")
        .join("settings")
        .join(format!("{mod_id}.toml"))
}

fn values_path(folder: &Path, mod_id: &str) -> PathBuf {
    folder
        .join(".jaxe")
        .join("config")
        .join(format!("{mod_id}.toml"))
}

fn record(items: &[ModConfigRow]) -> toml::Table {
    let settings = items
        .iter()
        .filter_map(|item| {
            let mut setting = toml::Table::new();
            let mut put = |name: &str, value: toml::Value| setting.insert(name.to_owned(), value);
            put("key", item.key.clone().into());
            put("label", item.label.clone().into());
            put("description", item.description.clone().into());
            match &item.kind {
                ConfigKind::Bool { default, .. } => {
                    put("kind", "bool".into());
                    put("default", (*default).into());
                }
                ConfigKind::Int {
                    default,
                    min,
                    max,
                    step,
                    ..
                } => {
                    put("kind", "int".into());
                    put("default", (*default).into());
                    put("min", (*min).into());
                    put("max", (*max).into());
                    put("step", (*step).into());
                }
                ConfigKind::Float {
                    default,
                    min,
                    max,
                    step,
                    ..
                } => {
                    put("kind", "float".into());
                    put("default", (*default).into());
                    put("min", (*min).into());
                    put("max", (*max).into());
                    put("step", (*step).into());
                }
                ConfigKind::Choice {
                    default, options, ..
                } => {
                    put("kind", "choice".into());
                    put("default", i64::from(*default).into());
                    put("options", options.clone().into());
                }
                // A button acts in the running title only.
                ConfigKind::Button => return None,
            }
            Some(toml::Value::Table(setting))
        })
        .collect::<Vec<_>>();
    let mut table = toml::Table::new();
    table.insert("setting".to_owned(), toml::Value::Array(settings));
    table
}

/// Records the settings `mod_id` registered at this start, or forgets the ones of an earlier
/// start when it registered none.
pub(super) fn write(folder: &Path, mod_id: &str, items: &[ModConfigRow]) {
    // The name becomes a file's: one that is no mod's could point out of the folder.
    if !is_valid_mod_id(mod_id) {
        return;
    }
    let path = record_path(folder, mod_id);
    let record = record(items);
    if record["setting"].as_array().is_none_or(Vec::is_empty) {
        if let Err(why) = fs::remove_file(&path)
            && why.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %path.display(), mod_id, %why, "mods: could not remove the settings record");
        }
        return;
    }
    let written = toml::to_string_pretty(&record)
        .context("serializing")
        .and_then(|text| write_file_atomic(&path, text.as_bytes()));
    if let Err(why) = written {
        tracing::warn!(path = %path.display(), mod_id, %why, "mods: could not write the settings record");
    }
}

fn setting(recorded: &toml::Table, values: &toml::Table) -> Option<SavedSetting> {
    let text = |name: &str| recorded.get(name)?.as_str().map(str::to_owned);
    let int = |name: &str| recorded.get(name)?.as_integer();
    let float = |name: &str| recorded.get(name)?.as_float().filter(|v| v.is_finite());
    let key = text("key")?;
    let saved = values.get(&key);
    let kind = match recorded.get("kind")?.as_str()? {
        "bool" => {
            let default = recorded.get("default")?.as_bool()?;
            let value = saved.and_then(toml::Value::as_bool).unwrap_or(default);
            ConfigKind::Bool { value, default }
        }
        "int" => {
            let (default, min, max, step) = (int("default")?, int("min")?, int("max")?, int("step")?);
            if min > max {
                return None;
            }
            let value = saved.and_then(toml::Value::as_integer).unwrap_or(default);
            ConfigKind::Int {
                value: value.clamp(min, max),
                default,
                min,
                max,
                step,
            }
        }
        "float" => {
            let (default, min, max, step) =
                (float("default")?, float("min")?, float("max")?, float("step")?);
            if min > max {
                return None;
            }
            // A whole number typed into the file is a value too, as the title reads it.
            let value = saved
                .and_then(|saved| saved.as_float().or_else(|| saved.as_integer().map(|v| v as f64)))
                .filter(|v| v.is_finite())
                .unwrap_or(default);
            ConfigKind::Float {
                value: value.clamp(min, max),
                default,
                min,
                max,
                step,
            }
        }
        "choice" => {
            let options = recorded
                .get("options")?
                .as_array()?
                .iter()
                .map(|option| option.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()?;
            let index = |value: i64| u32::try_from(value).ok().filter(|&i| (i as usize) < options.len());
            let default = index(int("default")?)?;
            let value = saved
                .and_then(toml::Value::as_integer)
                .and_then(index)
                .unwrap_or(default);
            ConfigKind::Choice {
                value,
                default,
                options,
            }
        }
        _ => return None,
    };
    Some(SavedSetting {
        key,
        label: text("label")?,
        description: text("description")?,
        kind,
        switched_off: false,
    })
}

fn table(path: &Path) -> toml::Table {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

/// The settings `mod_id` registered the last time the title started with it, at the values the
/// title will start with. Empty for a mod the title has not started with, or one without settings.
pub fn saved_settings(folder: &Path, mod_id: &str) -> Vec<SavedSetting> {
    if !is_valid_mod_id(mod_id) {
        return Vec::new();
    }
    let recorded = table(&record_path(folder, mod_id));
    let values = table(&values_path(folder, mod_id));
    let mut settings: Vec<SavedSetting> = recorded
        .get("setting")
        .and_then(toml::Value::as_array)
        .map(|settings| {
            settings
                .iter()
                .filter_map(|recorded| setting(recorded.as_table()?, &values))
                .collect()
        })
        .unwrap_or_default();
    let off: Vec<String> = settings
        .iter()
        .filter(|setting| matches!(setting.kind, ConfigKind::Bool { value: false, .. }))
        .map(|setting| setting.key.clone())
        .collect();
    for setting in &mut settings {
        setting.switched_off =
            switches_of(&setting.key).any(|switch| off.iter().any(|key| key == switch));
    }
    settings
}

/// Keeps `value` for the setting `key` of `mod_id`, inside its range, for the title's next start.
/// Refuses a setting the mod did not register and a value of another kind.
pub fn save_setting(folder: &Path, mod_id: &str, key: &str, value: SavedValue) -> Result<()> {
    ensure!(is_valid_mod_id(mod_id), "not a mod's name: {mod_id}");
    let settings = saved_settings(folder, mod_id);
    let Some(setting) = settings.iter().find(|setting| setting.key == key) else {
        bail!("{mod_id} has no setting {key}");
    };
    ensure!(!setting.switched_off, "{} is disabled", setting.label);
    let kept = match (&setting.kind, value) {
        (ConfigKind::Bool { .. }, SavedValue::Bool(on)) => toml::Value::Boolean(on),
        (ConfigKind::Int { min, max, .. }, SavedValue::Int(number)) => {
            toml::Value::Integer(number.clamp(*min, *max))
        }
        (ConfigKind::Float { min, max, .. }, SavedValue::Float(number)) if number.is_finite() => {
            toml::Value::Float(number.clamp(*min, *max))
        }
        (ConfigKind::Choice { options, .. }, SavedValue::Choice(index))
            if (index as usize) < options.len() =>
        {
            toml::Value::Integer(i64::from(index))
        }
        _ => bail!("{value:?} is not a value of {mod_id}'s {key}"),
    };
    let path = values_path(folder, mod_id);
    let mut values = match fs::read_to_string(&path) {
        Ok(contents) => toml::from_str::<toml::Table>(&contents).with_context(|| format!("invalid settings in {}", path.display()))?,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(why) => return Err(why.into()),
    };
    values.insert(key.to_owned(), kept);
    let text = toml::to_string_pretty(&values).context("serializing")?;
    write_file_atomic(&path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::super::config::ConfigRegistry;
    use super::*;

    /// A registry over `folder` in which the mod `demo` registered one setting of each kind.
    fn registered(folder: &Path) -> ConfigRegistry {
        let registry = ConfigRegistry::new(folder);
        assert_ne!(registry.register_bool("demo", "on", "On", "Shows it.", true, None, 0), 0);
        assert_ne!(registry.register_int("demo", "count", "Count", "", 3, 1, 9, 1, None, 0), 0);
        assert_ne!(
            registry.register_float("demo", "scale", "Scale", "How large.", 1.0, 0.5, 2.0, 0.05, None, 0),
            0
        );
        let options = vec!["Left".to_owned(), "Right".to_owned()];
        assert_ne!(registry.register_choice("demo", "side", "Side", "", options, 1, None, 0), 0);
        assert_ne!(registry.register_button("demo", "reset", "Reset", "", None, 0), 0);
        registry
    }

    fn value(settings: &[SavedSetting], key: &str) -> ConfigKind {
        settings
            .iter()
            .find(|setting| setting.key == key)
            .unwrap_or_else(|| panic!("no setting {key}"))
            .kind
            .clone()
    }

    #[test]
    fn the_record_holds_each_setting_but_the_buttons_in_order_at_its_default() {
        let folder = tempfile::tempdir().unwrap();
        registered(folder.path()).save_records(folder.path(), ["demo"]);

        let settings = saved_settings(folder.path(), "demo");

        let keys: Vec<_> = settings.iter().map(|setting| setting.key.as_str()).collect();
        assert_eq!(keys, ["on", "count", "scale", "side"]);
        assert_eq!(settings[2].label, "Scale");
        assert_eq!(settings[2].description, "How large.");
        assert_eq!(
            settings[2].kind,
            ConfigKind::Float { value: 1.0, default: 1.0, min: 0.5, max: 2.0, step: 0.05 }
        );
        assert_eq!(
            settings[3].kind,
            ConfigKind::Choice { value: 1, default: 1, options: vec!["Left".to_owned(), "Right".to_owned()] }
        );
    }

    #[test]
    fn a_saved_value_is_the_one_the_title_starts_with() {
        let folder = tempfile::tempdir().unwrap();
        registered(folder.path()).save_records(folder.path(), ["demo"]);

        save_setting(folder.path(), "demo", "on", SavedValue::Bool(false)).unwrap();
        save_setting(folder.path(), "demo", "count", SavedValue::Int(40)).unwrap();
        save_setting(folder.path(), "demo", "scale", SavedValue::Float(0.75)).unwrap();
        save_setting(folder.path(), "demo", "side", SavedValue::Choice(0)).unwrap();

        // The launcher shows them, and the title's next start reads the same.
        let settings = saved_settings(folder.path(), "demo");
        assert_eq!(value(&settings, "on"), ConfigKind::Bool { value: false, default: true });
        assert!(matches!(value(&settings, "count"), ConfigKind::Int { value: 9, .. }), "inside its range");
        assert!(matches!(value(&settings, "scale"), ConfigKind::Float { value, .. } if value == 0.75));
        assert!(matches!(value(&settings, "side"), ConfigKind::Choice { value: 0, .. }));
        let next = registered(folder.path());
        let read = |key: &str| {
            let items = next.rows().remove("demo").unwrap_or_default();
            items.into_iter().find(|item| item.key == key).unwrap().kind
        };
        assert_eq!(read("on"), ConfigKind::Bool { value: false, default: true });
        assert!(matches!(read("count"), ConfigKind::Int { value: 9, .. }));
        assert!(matches!(read("scale"), ConfigKind::Float { value, .. } if value == 0.75));
        assert!(matches!(read("side"), ConfigKind::Choice { value: 0, .. }));
    }

    #[test]
    fn a_value_of_another_kind_an_unknown_setting_and_a_button_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        registered(folder.path()).save_records(folder.path(), ["demo"]);
        let cases = [
            ("scale", SavedValue::Bool(true)),
            ("scale", SavedValue::Float(f64::NAN)),
            ("side", SavedValue::Choice(2)),
            ("missing", SavedValue::Bool(true)),
            ("reset", SavedValue::Bool(true)),
        ];
        for (key, value) in cases {
            assert!(save_setting(folder.path(), "demo", key, value).is_err(), "{key} {value:?}");
        }
        assert!(save_setting(folder.path(), "../demo", "on", SavedValue::Bool(false)).is_err());
        assert!(!values_path(folder.path(), "demo").exists(), "nothing was kept");
    }

    #[test]
    fn a_setting_is_switched_off_with_the_switch_its_key_names() {
        let folder = tempfile::tempdir().unwrap();
        let registry = ConfigRegistry::new(folder.path());
        assert_ne!(registry.register_bool("demo", "glow", "Glow", "", false, None, 0), 0);
        assert_ne!(registry.register_bool("demo", "glow.pulse", "Pulse", "", true, None, 0), 0);
        for key in ["glow.size", "glow.pulse.rate", "size", "halo.size"] {
            assert_ne!(registry.register_float("demo", key, key, "", 1.0, 0.0, 2.0, 0.1, None, 0), 0);
        }
        registry.save_records(folder.path(), ["demo"]);
        let off = |key: &str| {
            let settings = saved_settings(folder.path(), "demo");
            settings.iter().find(|setting| setting.key == key).unwrap().switched_off
        };

        // Only the ones under the switch, and no switch is named `halo`.
        assert_eq!([off("glow"), off("glow.size"), off("size"), off("halo.size")], [false, true, false, false]);
        // A switch under it is off with it, and so is what that one holds, though it is on itself.
        assert_eq!([off("glow.pulse"), off("glow.pulse.rate")], [true, true]);
        save_setting(folder.path(), "demo", "glow", SavedValue::Bool(true)).unwrap();
        assert_eq!([off("glow.size"), off("glow.pulse"), off("glow.pulse.rate")], [false, false, false]);
        save_setting(folder.path(), "demo", "glow.pulse", SavedValue::Bool(false)).unwrap();
        assert_eq!([off("glow.size"), off("glow.pulse.rate")], [false, true]);
    }

    #[test]
    fn a_whole_number_typed_for_a_float_reads_as_the_title_reads_it() {
        let folder = tempfile::tempdir().unwrap();
        registered(folder.path()).save_records(folder.path(), ["demo"]);
        let path = values_path(folder.path(), "demo");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // `scale` goes from 0.5 to 2.
        for (typed, want) in [("2", 2.0), ("9", 2.0), ("0", 0.5)] {
            fs::write(&path, format!("scale = {typed}\n")).unwrap();

            let shown = value(&saved_settings(folder.path(), "demo"), "scale");

            assert!(matches!(shown, ConfigKind::Float { value, .. } if value == want), "{typed}");
            let title = registered(folder.path()).rows().remove("demo").unwrap_or_default();
            let read = title.into_iter().find(|item| item.key == "scale").unwrap().kind;
            assert_eq!(shown, read, "{typed}");
        }
    }

    #[test]
    fn a_name_that_is_no_mods_gets_no_record() {
        let folder = tempfile::tempdir().unwrap();
        let items = registered(folder.path()).rows().remove("demo").unwrap_or_default();

        // It would land beside the records' folder, not in it.
        write(folder.path(), "../demo", &items);

        assert!(!folder.path().join(".jaxe").join("demo.toml").exists());
        write(folder.path(), "demo", &items);
        assert!(record_path(folder.path(), "demo").exists());
    }

    #[test]
    fn a_mod_that_registers_nothing_any_more_loses_its_record() {
        let folder = tempfile::tempdir().unwrap();
        registered(folder.path()).save_records(folder.path(), ["demo"]);
        assert!(!saved_settings(folder.path(), "demo").is_empty());

        // The next start loads it, and it registers no setting.
        ConfigRegistry::new(folder.path()).save_records(folder.path(), ["demo"]);

        assert!(saved_settings(folder.path(), "demo").is_empty());
        assert!(!record_path(folder.path(), "demo").exists());
    }
}
