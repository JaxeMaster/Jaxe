//! Hardware support trials are independent requests. Each consumer verifies
//! eligibility at initialization, never from a saved profile or a model name.

/// Check an exact feature name. No implicit all-on mode, including on upgrade.
pub fn requested(feature: &str) -> bool {
    selected(std::env::var("JAXE_SUPPORT_PACK").ok().as_deref(), feature)
}

pub fn selected(list: Option<&str>, feature: &str) -> bool {
    list.is_some_and(|s| s.split(',').any(|item| item.trim() == feature))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_explicit_support_features_are_selected() {
        for list in [None, Some(""), Some("1"), Some("all"), Some("ramdisk,apu")] {
            assert!(!super::selected(list, "ram"));
        }
        assert!(super::selected(Some("dsp, ram"), "ram"));
    }
}
