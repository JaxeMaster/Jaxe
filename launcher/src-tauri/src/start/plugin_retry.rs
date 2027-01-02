//! Retry only the failed plugin's loaders, leaving the saved configuration alone.
pub(super) const VOICE: &str = "mgv_voice.asi";
pub(super) fn record(name: &str, vise: bool) -> bool {
    vise || name == VOICE
}
pub(super) fn disable(
    name: &str,
    vise: bool,
    mods_off: bool,
    extra: &str,
) -> Option<&'static [&'static str]> {
    if name == VOICE {
        let manual = extra.split(';').any(|entry| {
            entry
                .split_once('=')
                .is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case("JAXE_NO_MODS"))
        });
        if manual || (!vise && mods_off) {
            return None;
        }
        Some(&["Mods", "ModMenu", "Kerosene"])
    } else if vise && name == "Custom Radio" {
        Some(&["ModMenu"])
    } else {
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn voice_can_be_loaded_without_a_menu() {
        for vise in [false, true] {
            assert!(record(VOICE, vise));
            assert_eq!(
                disable(VOICE, vise, false, "JAXE_OTHER=1"),
                Some(["Mods", "ModMenu", "Kerosene"].as_slice())
            );
            assert_eq!(disable(VOICE, vise, true, "").is_some(), vise);
        }
    }
    #[test]
    fn manual_mod_switch_wins_even_with_a_menu() {
        for s in [" JAXE_NO_MODS = 0", "x=y; jaxe_no_mods=1", "JAXE_NO_MODS="] {
            assert!(disable(VOICE, true, false, s).is_none());
        }
        assert!(disable(VOICE, false, false, "MY_JAXE_NO_MODS=1").is_some());
    }
    #[test]
    fn radio_only_disables_the_menu() {
        assert!(!record("Custom Radio", false));
        assert!(record("Custom Radio", true));
        assert_eq!(
            disable("Custom Radio", true, false, ""),
            Some(["ModMenu"].as_slice())
        );
        assert_eq!(disable("Custom Radio", false, false, ""), None);
        assert_eq!(disable("unknown", true, false, ""), None);
    }
}
