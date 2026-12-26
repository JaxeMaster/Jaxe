//! The quick neural setup: one renderer and one preset instead of thirty settings.

use crate::settings::Settings;

/// A choice of the PowerShell launcher that this one does not have: GitHub blocks its download since 2026-12-22 (HTTP
/// 451). Saved, it counts as Off and stays in the file, where that launcher finds it.
pub const GONE: &str = "Native Mochi";

/// `GONE` if that is the value. Setups and exported files keep it as well: the AMD-NR settings beside it did nothing
/// with it, and would come on without it.
pub fn gone(key: &str, value: &str) -> Option<&'static str> {
    (key == "AmdNrQuickNr" && value.eq_ignore_ascii_case(GONE)).then_some(GONE)
}

/// What the AMD-NR preset sets, whatever is saved: `Resolve-AmdNrQuick -OverridesOnly`.
pub fn overrides(settings: &Settings) -> Vec<(&'static str, &'static str)> {
    if !settings.on("AmdNrQuickNr") {
        return vec![];
    }
    let mut set = vec![("AmdNrEnabled", "On")];
    if settings.is("AmdNrRuntime", "Off") {
        set.push(("AmdNrRuntime", "Auto"));
    }
    let preset = |name| settings.is("AmdNrQuickPreset", name);
    if preset("Custom") {
        return set;
    }
    let pick = |quality, low_latency, other| match () {
        () if preset("Quality") => quality,
        () if preset("Low latency") => low_latency,
        () => other,
    };
    set.extend([
        (
            "AmdNrFgPacing",
            pick("Smooth (Extra pacing)", "Low latency", "Auto"),
        ),
        ("AmdNrPasses", pick("3", "1", "2")),
        (
            "AmdNrPlacement",
            pick(
                "After upscaling (Sharper)",
                "Before upscaling (Faster)",
                "Before upscaling (Faster)",
            ),
        ),
        ("AmdNrWorkingScale", pick("100%", "67%", "85%")),
        ("AmdNrFastMode", pick("Auto", "On", "Auto")),
        ("AmdNrInterleave", pick("Off", "On (Faster)", "Off")),
    ]);
    set
}

/// `Resolve-AmdNrQuick`: a copy, so that switching back finds the player's own AMD-NR settings again.
///
/// Ray reconstruction is not offered: AMD-NR's only replaces a game's call of DLSS Ray Reconstruction, and this title
/// makes none.
pub fn resolve(settings: &Settings) -> Settings {
    let mut resolved = settings.clone();
    if settings.is("AmdNrQuickNr", GONE) {
        // A separate 5x or 6x request may still need the suite, for frame generation only.
        for key in [
            "AmdNrEnabled",
            "AmdNrRuntime",
            "AmdNrRtgi",
            "AmdNrGi",
            "AmdNrLook",
            "AmdNrNeuralLight",
            "AmdNrRayRegen",
            "AmdNrOtterRR",
        ] {
            resolved.set(key, "Off");
        }
        resolved.set("AmdNrFsr4Fast", "Off (Stock)");
    }
    for (key, value) in overrides(settings) {
        resolved.set(key, value);
    }
    resolved
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{Value, json};

    use super::*;
    use crate::files::TempDir;
    use crate::ini::Document;
    use crate::schema::schema;
    use crate::testing;

    /// All choices of the quick setup, with the other settings at their defaults and at their last choices.
    fn picks() -> Vec<Settings> {
        let schema = schema();
        let presets = schema.choices("AmdNrQuickPreset").iter();
        let presets: Vec<_> = presets.map(String::as_str).chain(["QUALITY", ""]).collect();
        let defaults = Settings::read(&Document::parse(""));
        let mut changed = defaults.clone();
        for (key, _) in defaults.iter().filter(|(k, _)| k.starts_with("AmdNr")) {
            changed.set(key, schema.choices(key).last().map_or("other", |c| c));
        }
        let mut all = vec![];
        for quick in ["Off", "On", "Native Mochi", "on", "NATIVE MOCHI", ""] {
            for preset in &presets {
                for runtime in schema.choices("AmdNrRuntime") {
                    for mut settings in [defaults.clone(), changed.clone()] {
                        settings.set("AmdNrQuickNr", quick);
                        settings.set("AmdNrQuickPreset", preset);
                        settings.set("AmdNrRuntime", runtime);
                        all.push(settings);
                    }
                }
            }
        }
        all
    }

    #[test]
    fn the_quick_setup_resolves_as_in_the_powershell_launcher() {
        let all = picks();
        let pairs = |s: &Settings| -> Value {
            let own = s.iter().filter(|(key, _)| key.starts_with("AmdNr"));
            own.map(|(key, value)| (key.to_owned(), json!(value)))
                .collect::<serde_json::Map<_, _>>()
                .into()
        };
        let given: Vec<_> = all
            .iter()
            .map(|s| json!({ "settings": pairs(s) }))
            .collect();
        let dir = TempDir::new("quick").unwrap();
        let file = dir.path().join("picks.json");
        fs::write(&file, json!({ "rows": [], "picks": given }).to_string()).unwrap();
        let out = testing::script("neural.ps1", &["-Picks", file.to_str().unwrap()]);
        let theirs: Vec<Value> = serde_json::from_str(&out).unwrap();
        assert_eq!(theirs.len(), all.len());
        for (settings, theirs) in all.iter().zip(&theirs) {
            let mut theirs = theirs["resolved"].clone();
            let theirs = theirs.as_object_mut().unwrap();
            theirs.retain(|key, _| key.starts_with("AmdNr"));
            let ours = pairs(&resolve(settings));
            assert_eq!(&ours, &json!(theirs), "{}", pairs(settings));
        }
    }
}
