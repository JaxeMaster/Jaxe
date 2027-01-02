//! What suits a PC: the profile, the size and the frame rate for the choice *Profile*.

use std::sync::OnceLock;

use regex::Regex;

use crate::hardware::{Gen, Hardware, Screen};
use crate::settings::Settings;

/// `$SeriesProfiles`.
const SERIES: [&str; 4] = ["RX 9000", "RX 7000", "RX 6000", "Other"];

/// `$hw.Gen` as `jaxe.ps1` has it.
pub fn generation(gen_: Gen) -> &'static str {
    match gen_ {
        Gen::Rdna4 => "RDNA4",
        Gen::Rdna35 => "RDNA3.5",
        Gen::Rdna3 => "RDNA3",
        Gen::Rdna2 => "RDNA2",
        Gen::Polaris => "Polaris",
        Gen::Other => "Other",
    }
}

/// `Get-Series`.
pub fn series(hw: &Hardware) -> &'static str {
    match hw.generation {
        Gen::Rdna4 => "RX 9000",
        Gen::Rdna3 | Gen::Rdna35 => "RX 7000",
        Gen::Rdna2 => "RX 6000",
        Gen::Polaris => "RX 400/500",
        Gen::Other => "Other",
    }
}

/// `Get-SeriesProfile`: the series picked, or the card's.
pub fn series_profile<'a>(hw: &Hardware, s: &'a Settings) -> &'a str {
    if s.on("GenericProfile") {
        return "Other";
    }
    let picked = s.get("Profile");
    if SERIES.iter().any(|own| own.eq_ignore_ascii_case(picked)) {
        picked
    } else {
        series(hw)
    }
}

/// `Get-Profile -eq 'Low end'`. Video memory decides; RAM only below 16 GB (a 16 GB PC reports about 15.9).
pub fn is_low_end(hw: &Hardware, s: &Settings) -> bool {
    static LAPTOPS: OnceLock<[Regex; 2]> = OnceLock::new();
    let [always, updated] = LAPTOPS.get_or_init(|| {
        [
            r"(?i)RX\s*\d{4}\s*M\b|Radeon\s*\d{3}M|8\d0M",
            r"(?i)RX\s*\d{4}\s*S\b|\bLaptop GPU\b",
        ]
        .map(|pattern| Regex::new(pattern).expect("a valid pattern"))
    });
    let laptop =
        always.is_match(&hw.gpu) || (!s.is("ProfileRules", "Classic") && updated.is_match(&hw.gpu));
    hw.vram_gb < 10 || hw.ram_gb < 15 || laptop
}

/// `Get-Profile`.
pub fn profile(hw: &Hardware, s: &Settings) -> &'static str {
    if is_low_end(hw, s) {
        "Low end"
    } else {
        "High end"
    }
}

/// `Get-ProfileDisplay`: what *Profile* and *Monitor* stand for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Display {
    pub resolution: &'static str,
    pub monitor: &'static str,
    pub quality: &'static str,
    pub cap: &'static str,
    pub monitor_above_quality: bool,
}

/// `polaris_auto`: an RX 400 or 500 on its own profile gets 1080p at most and the *Performance* scale.
pub fn display(hw: &Hardware, s: &Settings, screen: Screen, polaris_auto: bool) -> Display {
    let Screen { width, height } = screen;
    let monitor_above_quality = (1920..2880).contains(&width);
    let rdna2 = hw.generation == Gen::Rdna2;
    // One output limit within the supported sizes, also on smaller and wider displays.
    let fitting = height.min((u64::from(width) * 9 / 16) as u32);
    let limit = match fitting {
        1080.. => "1080p",
        936.. => "936p",
        _ => "720p",
    };
    if s.is("ProfileRules", "Classic") {
        // Older setups used the desktop height for both Profile and Monitor.
        let monitor = match height {
            2160.. if hw.vram_gb >= 10 => "Game",
            1440.. => "1440p",
            _ => "1080p",
        };
        return Display {
            resolution: if polaris_auto { limit } else { monitor },
            monitor,
            quality: match (polaris_auto, rdna2) {
                (true, _) => "Performance",
                (_, true) => "Quality",
                _ => "Monitor",
            },
            cap: "60",
            monitor_above_quality,
        };
    }
    let monitor = match fitting {
        2160.. if hw.vram_gb >= 10 => "Game",
        1440.. => "1440p",
        _ => limit,
    };
    let low = is_low_end(hw, s);
    let resolution = if !polaris_auto && !low && hw.vram_gb >= 16 && fitting >= 1440 {
        "1440p"
    } else {
        limit
    };
    // The lighter tier must not request more pixels than the 10-15 GB Quality path. Keep the engine's lower scale
    // made from the monitor on wide screens (1920 / desktop width, or 0.5 outside its supported range).
    let quality = if polaris_auto {
        "Performance"
    } else if rdna2 || resolution == "720p" || (!low && hw.vram_gb < 16) {
        "Quality"
    } else if low {
        match width {
            3840.. | ..1920 => "Performance",
            1920..=2880 => "Quality",
            _ => "Monitor",
        }
    } else {
        "Monitor"
    };
    Display {
        resolution,
        monitor,
        quality,
        cap: if (1..12).contains(&hw.threads) {
            "40"
        } else {
            "60"
        },
        monitor_above_quality,
    }
}

/// `Get-ThemeHex`: accent and background of a theme for the game's own F1 and F10 overlays.
pub fn theme_colors(theme: &str) -> (&'static str, &'static str) {
    let colors = [
        ("Purple", "#FFA846", "#3A1A5C"),
        ("Midnight", "#38BDF8", "#131A24"),
        ("Santos", "#34D399", "#161B19"),
        ("Gold", "#EAB308", "#121216"),
        ("Synth", "#EC4899", "#180E26"),
        ("Slate", "#CBD5E1", "#1C1D21"),
    ];
    let hit = colors
        .iter()
        .find(|(name, ..)| name.eq_ignore_ascii_case(theme));
    hit.map_or(("#ED1C24", "#161619"), |(_, accent, back)| (accent, back))
}
