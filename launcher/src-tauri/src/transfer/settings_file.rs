//! The settings in a file that others may see: `Write-LauncherSettings` and `Import-LauncherSettings`. Only choices of
//! the pages go out or come in, so never the tester key, a path or an Advanced switch.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use crate::ctx::Ctx;
use crate::files;
use crate::hardware::Gen;
use crate::ini::Document;
use crate::schema::schema;
use crate::settings::Settings;
use crate::ui::Done;

/// A real export has a few kilobytes.
const LARGEST: u64 = 1 << 20;

/// Whether a setting is in exports at all: those with a list to pick from. Sending crash reports is each player's own
/// decision, so it is not one of them.
pub(super) fn is_shared(key: &str) -> bool {
    !schema().choices(key).is_empty() && key != "CrashReports"
}

/// `Write-LauncherSettings`: the settings for a file that others may see, without private keys and paths.
pub fn write(settings: &Settings, path: &Path) -> io::Result<()> {
    let text = lines(settings).join("\n");
    files::write_whole(path, &Document::parse(&text).encode())
}

/// The lines of an export.
pub(super) fn lines(settings: &Settings) -> Vec<String> {
    settings
        .iter()
        // Diagnostics for one game are over after it.
        .filter(|(key, value)| *key != "CrashData" || !same(value, "Next game"))
        // Text that an editor put under a key with choices could be anything.
        .filter(|(key, _)| is_shared(key))
        .filter_map(|(key, value)| Some(format!("{key}={}", known(key, value)?)))
        .collect()
}

/// The value as it goes into a file, if it is one of the setting's.
fn known(key: &str, value: &str) -> Option<String> {
    let is_language = || schema().languages.iter().any(|l| same(&l.name, value));
    match key {
        "Language" if is_language() => Some(value.to_owned()),
        "StreamBudget" => amount(value).or_else(|| listed(key, value)),
        _ => listed(key, value),
    }
}

fn listed(key: &str, value: &str) -> Option<String> {
    pick(schema().choices(key), value).map(|_| value.to_owned())
}

/// The choice a value stands for, whatever its case and with or without the star of the best one.
fn pick<'a>(choices: &'a [String], value: &str) -> Option<&'a String> {
    choices
        .iter()
        .find(|c| same(c, value) || same(without_star(c), without_star(value)))
}

/// `-eq` of two texts.
pub(super) fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

/// `Remove-Star`.
fn without_star(value: &str) -> &str {
    value.strip_prefix('★').map_or(value, str::trim_start)
}

/// A StreamBudget set by hand, "1650" or "1650 MB", as the row lists it.
fn amount(value: &str) -> Option<String> {
    let digits = value.strip_suffix("MB").unwrap_or(value).trim_end();
    let plain = digits.len() <= 6 && digits.bytes().all(|b| b.is_ascii_digit());
    (plain && digits.parse::<u32>().is_ok_and(|n| n > 0)).then(|| format!("{digits} MB"))
}

/// Whether this PC's quick selector offers Native Mochi.
pub(super) fn has_mochi(ctx: &Ctx) -> bool {
    let hardware = ctx.machine.get();
    hardware.is_amd && matches!(hardware.generation, Gen::Rdna3 | Gen::Rdna4)
}

/// The settings of a file that this PC has a choice for, as in `Import-LauncherSettings`: unknown keys and values are
/// passed over, and of several lines for a key the last good one counts.
pub fn read(path: &Path, now: &Settings, mochi: bool) -> Done<Vec<(&'static str, String)>> {
    let mut bytes = vec![];
    if fs::metadata(path)?.len() <= LARGEST {
        File::open(path)?.take(LARGEST).read_to_end(&mut bytes)?;
    }
    Ok(accept(&Document::decode(&bytes), now, mochi))
}

pub(super) fn accept(file: &Document, now: &Settings, mochi: bool) -> Vec<(&'static str, String)> {
    let mut accepted: Vec<(&'static str, String)> = vec![];
    for (key, value) in file.entries() {
        let Some((key, current)) = now.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)) else {
            continue;
        };
        if !is_shared(key) {
            continue;
        }
        // The player's own amount is in the list of this PC.
        let own = || amount(current).filter(|own| key == "StreamBudget" && same(own, value));
        let choice = pick(schema().choices(key), value).cloned().or_else(own);
        let is_offered =
            |c: &String| key != "AmdNrQuickNr" || c != "Native Mochi" || mochi || same(current, c);
        let Some(choice) = choice.filter(is_offered) else {
            continue;
        };
        accepted.retain(|(k, _)| *k != key);
        accepted.push((key, choice));
    }
    accepted
}

/// The settings with the accepted ones in them, tidied as `Load-Settings` does at the next start.
pub fn apply(now: &Settings, accepted: &[(&'static str, String)]) -> Settings {
    let has = |key: &str| accepted.iter().any(|(k, _)| *k == key);
    let mut file = Document::default();
    for (key, value) in now.iter() {
        file.set(key, value);
    }
    // Earlier full exports predate these selectors. Partial imports leave unrelated choices intact.
    if has("Resolution") && has("UpscaleQuality") && has("FrameRate") {
        if !has("ProfileRules") {
            file.set("ProfileRules", "Classic");
        }
        if has("Compile") && !has("ShaderOptimizer") {
            let default = schema()
                .defaults
                .iter()
                .find(|(k, _)| k == "ShaderOptimizer");
            file.set("ShaderOptimizer", default.map_or("", |(_, v)| v));
        }
    }
    for (key, value) in accepted {
        file.set(key, value);
    }
    Settings::read(&file)
}

/// Saves what is different.
pub(super) fn save(ctx: &Ctx, now: &Settings, next: &Settings) -> Done {
    let changes: Vec<_> = next.iter().filter(|(k, v)| now.get(k) != *v).collect();
    super::saved(ctx.change(&changes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(text: &str) -> Settings {
        Settings::read(&Document::parse(text))
    }

    fn import(now: &str, file: &str) -> (usize, Settings) {
        let now = settings(now);
        let accepted = accept(&Document::parse(file), &now, false);
        (accepted.len(), apply(&now, &accepted))
    }

    #[test]
    fn no_text_of_the_players_own_is_in_an_export() {
        let mut settings = settings("");
        let keys: Vec<_> = settings.iter().map(|(k, _)| k).collect();
        for key in &keys {
            settings.set(key, "synthetic-private");
        }
        assert_eq!(lines(&settings), Vec::<String>::new());
        settings.set("StreamBudget", "1650");
        settings.set("Language", "Español");
        settings.set("CrashReports", "Always");
        settings.set("Resolution", "4K");
        assert_eq!(
            lines(&settings)
                .iter()
                .map(String::as_str)
                .collect::<std::collections::BTreeSet<_>>(),
            ["Language=Español", "Resolution=4K", "StreamBudget=1650 MB"].into()
        );
    }

    #[test]
    fn an_import_takes_no_key_path_or_switch_whatever_the_file_says() {
        let file = "TesterKey=x\nGameDir=C:\\Bad\nCacheDir=C:\\Bad\nExtra=JAXE_BAD=1\nProfile=RX 6000\n\
                    CrashReports=Always\nUltrawide=3440x1440 (21:9)\nResolution=C:\\Bad\nNope=1\nTheme=Gold=\n";
        let (count, next) = import("GameDir=C:\\Games\\Title", file);
        assert_eq!(count, 0);
        assert_eq!(next, settings("GameDir=C:\\Games\\Title"));
    }

    #[test]
    fn an_older_full_export_brings_its_own_rules() {
        let old = "Resolution=4K\nUpscaleQuality=Quality\nFrameRate=60\nCompile=";
        let compile = &schema().choices("Compile")[0];
        let (_, next) = import(
            "ProfileRules=Updated\nShaderOptimizer=Original",
            &format!("{old}{compile}"),
        );
        assert_eq!(next.get("ProfileRules"), "Classic");
        assert_eq!(next.get("ShaderOptimizer"), "Auto");
        let (_, partial) = import(
            "ProfileRules=Updated\nShaderOptimizer=Original",
            "Resolution=4K\nFrameRate=60",
        );
        assert!(partial.is("ProfileRules", "Updated") && partial.is("ShaderOptimizer", "Original"));
    }

    #[test]
    fn an_ultrawide_size_goes_where_the_engine_looks_for_it() {
        let (count, next) = import("Resolution=4K", "Resolution=3440x1440 (21:9)");
        assert_eq!(count, 1);
        assert_eq!(next.get("Ultrawide"), "3440x1440 (21:9)");
        assert_eq!(next.get("Resolution"), "Profile");
    }

    #[test]
    fn native_mochi_is_only_taken_where_it_is_offered() {
        let file = Document::parse("AmdNrQuickNr=native mochi");
        let taken = |now: &str, mochi| accept(&file, &settings(now), mochi).len();
        assert_eq!(taken("", false), 0);
        assert_eq!(taken("", true), 1);
        assert_eq!(taken("AmdNrQuickNr=Native Mochi", false), 1);
    }

    #[test]
    fn a_file_that_is_too_large_has_no_settings() {
        let dir = files::TempDir::new("large-settings").unwrap();
        let path = dir.path().join("large.ini");
        let mut text = "Theme=Gold\n".to_owned();
        text.push_str(&"x".repeat(LARGEST as usize));
        fs::write(&path, text).unwrap();
        assert_eq!(read(&path, &settings(""), false).unwrap(), []);
    }
}
