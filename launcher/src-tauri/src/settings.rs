//! The settings in `jaxe.ini`, read as `Load-Settings` in `release/jaxe.ps1` reads them. tests/parity.rs runs the real
//! function on the same files and compares.

use crate::ini::Document;
use crate::schema::{schema, user_switches};

/// A value for every key of the schema, in the order of `$Defaults`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings(Vec<(&'static str, String)>);

/// Machine-specific choices stay here when saving a setup or sharing settings.
pub(crate) fn machine_local(key: &str) -> bool {
    matches!(
        key,
        "LegacyGpu"
            | "GenericProfile"
            | "SupportPack"
            | "PackStorage"
            | "PackTextures"
            | "PackRam"
            | "PackApu"
            | "PackDsp"
    )
}

impl Settings {
    /// What the file means: defaults for missing keys, and the values older versions wrote brought up to date.
    /// (Left out: an empty `GameDir`, for which the PowerShell launcher looks beside the install. It comes with
    /// the Play page; until then nothing here reads it.)
    pub fn read(doc: &Document) -> Self {
        let mut s = Self(
            schema()
                .defaults
                .iter()
                .map(|(key, value)| (key.as_str(), doc.get(key).unwrap_or(value).to_owned()))
                .collect(),
        );

        if crate::lens::migrate(|key| s.get(key), doc.get("LensDefaults")) {
            s.set("LensEffects", "Focused");
        }
        s.set("LensDefaults", "Focused");
        if !["Quality", "Balanced", "Performance"]
            .iter()
            .any(|v| s.is("NoExcuseMode", v))
        {
            s.set("NoExcuseMode", "Quality");
        }
        if !s.is("KeroseneChannel", "Latest upstream") {
            s.set("KeroseneChannel", "Jaxe managed");
        }
        // Profile and Monitor picks from before the rules changed keep their meaning.
        if !s.is("ProfileRules", "Updated") {
            s.set("ProfileRules", "Classic");
        }
        if s.is("SupportPack", "On") {
            s.set("SupportPack", "Custom");
        } else if !["Auto", "Custom", "Off"]
            .iter()
            .any(|v| s.is("SupportPack", v))
        {
            s.set("SupportPack", "Off");
        }
        if !["Work batches", "Background updates", "Combined"]
            .iter()
            .any(|v| s.is("FastSimulation", v))
        {
            s.set("FastSimulation", "Off");
        }
        // Older versions saved the picker's label: "Español (Spanish)".
        let language = plain_language(s.get("Language")).to_owned();
        s.set("Language", &language);
        if !["Auto", "Off", "Aggressive"]
            .iter()
            .any(|v| s.is("FlickerProtection", v))
        {
            s.set("FlickerProtection", "Auto");
        }
        // A preview version saved ultrawide sizes under Resolution.
        let resolution = s.get("Resolution").to_owned();
        if !resolution.eq_ignore_ascii_case("Off")
            && schema()
                .ultrawide
                .iter()
                .any(|w| w.eq_ignore_ascii_case(&resolution))
        {
            s.set("Ultrawide", &resolution);
            s.set("Resolution", "Profile");
        }
        let switches = user_switches(s.get("Extra"));
        s.set("Extra", &switches);
        // Ultra is only offered for reflections now.
        for (key, value) in &mut s.0 {
            if key.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("D_")) && is_ultra(value) {
                *value = if *key == "D_reflection_quality" {
                    "ultra"
                } else {
                    "high"
                }
                .to_owned();
            }
        }
        if s.get("Console").to_ascii_lowercase().contains("ultra") {
            s.set("Console", "Profile");
        }
        if s.is("Profile", "Ultra") {
            s.set("Profile", "Auto");
        }
        s.set("ShowUltraPill", "Off");
        let step = s.get("SmoothOnce");
        if !step.bytes().all(|b| b.is_ascii_digit()) || !step.parse::<u32>().is_ok_and(|n| n >= 6) {
            s.set("SmoothOnce", "6");
        }
        s
    }

    pub fn get(&self, key: &str) -> &str {
        self.0
            .iter()
            .find(|(k, _)| *k == key)
            .map_or("", |(_, v)| v)
    }

    /// Whether a setting that is On or Off is on, whatever its case, as PowerShell compares.
    pub fn on(&self, key: &str) -> bool {
        self.is(key, "On")
    }

    /// `$s.Key -eq 'value'`: without regard to case.
    pub fn is(&self, key: &str, value: &str) -> bool {
        self.get(key).eq_ignore_ascii_case(value)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.0.iter().map(|(k, v)| (*k, v.as_str()))
    }

    /// Changes this copy only; `Ctx::change` saves.
    pub fn set(&mut self, key: &str, value: &str) {
        if let Some((_, slot)) = self.0.iter_mut().find(|(k, _)| *k == key) {
            value.clone_into(slot);
        }
    }
}

/// `\s*\([^)]+\)$` taken off.
fn plain_language(value: &str) -> &str {
    let Some(inner) = value.strip_suffix(')') else {
        return value;
    };
    let from = inner.rfind(')').map_or(0, |at| at + 1);
    match inner[from..].find('(') {
        Some(at) if from + at + 1 < inner.len() => inner[..from + at].trim_end(),
        _ => value,
    }
}

/// `^\W*ultra$`: the word alone, or behind the star that marks the best choice.
fn is_ultra(value: &str) -> bool {
    value
        .trim_start_matches(|c: char| !c.is_alphanumeric() && c != '_')
        .eq_ignore_ascii_case("ultra")
}

/// Puts changes into the document so that both launchers then read the old settings with exactly these changes.
/// Only changed keys are written; all other lines stay as they are.
pub fn apply(doc: &mut Document, changes: &[(String, String)]) {
    let mut want = Settings::read(doc);
    for (key, value) in changes {
        want.set(key, value);
        doc.set(key, value);
    }
    if changes
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case("LensEffects"))
    {
        doc.set("LensDefaults", "Focused");
    }
    if Settings::read(doc) == want {
        return;
    }
    // A value from an older version still overrides a change (an ultrawide size under Resolution hides a new
    // Ultrawide): write the up-to-date values of what the file has.
    for (key, value) in want.iter() {
        if doc.get(key).is_some_and(|raw| raw != value) {
            doc.set(key, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(text: &str, changes: &[(&str, &str)]) -> Document {
        let mut doc = Document::parse(text);
        let changes: Vec<_> = changes
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect();
        apply(&mut doc, &changes);
        doc
    }

    #[test]
    fn native_selected_after_the_migration_survives_a_restart() {
        let old = "LensEffects=Native\n";
        assert!(Settings::read(&Document::parse(old)).is("LensEffects", "Focused"));
        let saved = change(old, &[("LensEffects", "Native")]);
        assert_eq!(saved.get("LensDefaults"), Some("Focused"));
        assert!(Settings::read(&saved).is("LensEffects", "Native"));
        let tuned = Document::parse("LensEffects=Native\nGhostStrength=55%\n");
        assert!(Settings::read(&tuned).is("LensEffects", "Native"));
    }

    #[test]
    fn a_missing_key_has_its_default() {
        let s = Settings::read(&Document::parse("Theme=Gold\n"));
        assert_eq!(
            (s.get("Theme"), s.get("UiScale"), s.get("SmoothOnce")),
            ("Gold", "Auto", "6")
        );
    }

    #[test]
    fn a_change_leaves_every_other_line_alone() {
        let old = "Console=Ultra\nNewer=1\nTesterKey=jxt_secret\nVSync=Off\n";
        assert_eq!(
            change(old, &[("VSync", "On")]),
            Document::parse("Console=Ultra\nNewer=1\nTesterKey=jxt_secret\nVSync=On\n")
        );
    }

    #[test]
    fn a_missing_key_is_added_only_when_it_changes() {
        assert_eq!(
            change("Theme=Red\n", &[("VSync", "On")]),
            Document::parse("Theme=Red\nVSync=On\n")
        );
    }

    #[test]
    fn an_old_value_does_not_hide_a_new_pick() {
        let doc = change(
            "Resolution=3440x1440 (21:9)\nUltrawide=Off\nNewer=1\n",
            &[("Ultrawide", "2560x1080 (21:9)")],
        );
        let s = Settings::read(&doc);
        assert_eq!(
            (s.get("Resolution"), s.get("Ultrawide")),
            ("Profile", "2560x1080 (21:9)")
        );
        assert_eq!(doc.get("Newer"), Some("1"));
    }

    #[test]
    fn only_a_trailing_note_in_brackets_is_taken_off_a_language() {
        assert_eq!(plain_language("Español (Spanish)"), "Español");
        assert_eq!(plain_language("Español"), "Español");
        assert_eq!(plain_language("a (b (c)"), "a");
        for odd in ["Español ()", "Español (a) b", "a)"] {
            assert_eq!(plain_language(odd), odd);
        }
    }
}
