//! Launch-only hardware choices. A saved preference is never overwritten by detection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Legacy {
    pub display: bool,
    pub four_gb: bool,
    pub tiny: bool,
    pub dlss: bool,
    pub mode: Option<&'static str>,
}

fn off(v: &str) -> bool {
    ["off", "0", "false"]
        .iter()
        .any(|s| v.trim().eq_ignore_ascii_case(s))
}

pub(super) struct Adapter<'a> {
    pub name: &'a str,
    pub amd: bool,
    pub memory: u32,
    pub estimate: bool,
    pub old: bool,
    pub fixed_bench: bool,
    pub has_dlss: bool,
}

fn has(name: &str, series: &str, models: &[&str], suffixes: &[&str]) -> bool {
    let mut tokens = name
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .filter(|v| !v.is_empty())
        .peekable();
    while let Some(token) = tokens.next() {
        let Some(model) = token.strip_prefix(series) else {
            continue;
        };
        let model = if model.is_empty() {
            tokens.peek().copied().unwrap_or("")
        } else {
            model
        };
        if models.iter().any(|prefix| {
            model
                .strip_prefix(prefix)
                .is_some_and(|tail| suffixes.contains(&tail))
        }) {
            return true;
        }
    }
    false
}

pub(super) fn legacy<'a, 'b>(
    gpu: Adapter<'_>,
    get: impl Fn(&str) -> &'a str,
    flag: impl Fn(&str) -> Option<&'b str>,
) -> Legacy {
    if gpu.old {
        return Legacy::default();
    }
    let mode = flag("JAXE_LEGACY_GPU")
        .unwrap_or_else(|| get("LegacyGpu"))
        .trim();
    if off(mode) {
        return Legacy {
            mode: Some("off"),
            ..Default::default()
        };
    }
    let trial = mode.eq_ignore_ascii_case("experimental");
    let mut out = Legacy {
        mode: trial.then_some("experimental"),
        ..Default::default()
    };
    if get("GenericProfile").eq_ignore_ascii_case("On") || gpu.fixed_bench {
        return out;
    }
    let card = gpu.name.to_ascii_uppercase();
    let rtx = has(&card, "RTX", &["3050"], &["", "TI", "SUPER", "M"]);
    let small = rtx
        || has(
            &card,
            "GTX",
            &["1050", "1630", "1650"],
            &["", "TI", "SUPER", "M"],
        );
    out.four_gb = !gpu.amd
        && small
        && !gpu.estimate
        && gpu.memory == 4
        && !get("Console").eq_ignore_ascii_case("PS5 Pro");
    out.display = out.four_gb
        || if gpu.amd {
            has(&card, "VEGA", &["56", "64"], &[""])
        } else {
            has(
                &card,
                "GTX",
                &["1050", "1060", "1070", "1080"],
                &["", "M", "TI"],
            )
        };
    out.tiny = out.four_gb
        && trial
        && !get("Console").eq_ignore_ascii_case("Ultra PC")
        && !flag("JAXE_NVIDIA_4GB").is_some_and(off);
    out.dlss = out.tiny
        && rtx
        && gpu.has_dlss
        && get("Upscaler").eq_ignore_ascii_case("Profile")
        && get("FrameGen").eq_ignore_ascii_case("Off")
        && flag("JAXE_UPSCALER").is_none();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn choose(name: &str, gb: u32, estimate: bool, mode: &str, manual: Option<&str>) -> Legacy {
        legacy(
            Adapter {
                name,
                amd: name.starts_with("AMD"),
                memory: gb,
                estimate,
                old: false,
                fixed_bench: false,
                has_dlss: true,
            },
            |k| match k {
                "LegacyGpu" => mode,
                "FrameGen" => "Off",
                "Upscaler" => "Profile",
                _ => "Profile",
            },
            |k| if k == "JAXE_LEGACY_GPU" { manual } else { None },
        )
    }
    #[test]
    fn reported_capacity_and_opt_in_are_required() {
        assert!(choose("GeForce RTX 3050", 4, false, "Experimental", None).dlss);
        assert!(choose("NVIDIA GTX1650SUPER", 4, false, "Auto", None).four_gb);
        assert!(!choose("NVIDIA GTX1650SUPER", 4, false, "Auto", None).tiny);
        for (gb, estimate) in [(4, true), (8, false), (0, false)] {
            assert!(!choose("RTX 3050", gb, estimate, "Experimental", None).four_gb);
        }
    }
    #[test]
    fn preferences_and_manual_flags_win() {
        assert!(!choose("GTX 1060", 6, false, "Off", None).display);
        assert!(!choose("GTX 1060", 6, false, "Auto", Some("0")).display);
        assert!(choose("GTX 1060", 6, false, "Off", Some("Auto")).display);
        assert!(choose("AMD RX Vega 56", 8, false, "Auto", None).display);
        assert!(!choose("AMD RX Vega 560", 8, false, "Auto", None).display);
        assert!(!choose("GeForce RTX 4080", 16, false, "Auto", None).display);
    }
}
