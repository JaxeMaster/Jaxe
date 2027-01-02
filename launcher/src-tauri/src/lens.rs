//! Match the one-time Classic migration of untouched glare settings.
pub(crate) fn migrate<'a>(get: impl Fn(&str) -> &'a str, stamp: Option<&str>) -> bool {
    if stamp.is_some_and(|s| !s.is_empty()) {
        return false;
    }
    let defaults = [
        ("LensEffects", "Native"),
        ("StarburstStrength", "100%"),
        ("GhostStrength", "100%"),
        ("LensBloom", "Native"),
        ("LensPrecision", "Default"),
        ("LensExposure", "Default"),
    ];
    if !defaults.iter().all(|(k, v)| get(k).eq_ignore_ascii_case(v)) {
        return false;
    }
    let overrides = [
        "FOCUSED_FLARES",
        "STARBURST",
        "LENS_GHOSTS",
        "SOFT_BLOOM",
        "MASKED_GLARE",
        "UNMASKED_GLARE",
        "GLARE_PRECISION",
        "BLOOM_PRECISION",
        "EXPOSURE_WAIT",
        "UPSCALER_AUTO_EXPOSURE",
    ];
    !get("Extra")
        .split(';')
        .filter_map(|s| s.trim_start().split_once('='))
        .any(|(name, _)| {
            name.to_ascii_uppercase()
                .strip_prefix("JAXE_")
                .is_some_and(|k| overrides.contains(&k))
        })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn check(marker: Option<&str>, extra: &str, ghost: &str) -> bool {
        migrate(
            |k| match k {
                "LensEffects" | "LensBloom" => "Native",
                "GhostStrength" => ghost,
                "StarburstStrength" => "100%",
                "Extra" => extra,
                _ => "Default",
            },
            marker,
        )
    }
    #[test]
    fn deliberate_native_and_tuned_glare_survive() {
        assert!(check(None, "", "100%"));
        assert!(check(Some(""), "JAXE_OTHER=off", "100%"));
        assert!(!check(Some("Focused"), "", "100%"));
        assert!(!check(None, "JAXE_OTHER=1; jaxe_focused_flares=0", "100%"));
        assert!(!check(None, "JAXE_BLOOM_PRECISION=1", "100%"));
        assert!(!check(None, "", "65%"));
    }
}
