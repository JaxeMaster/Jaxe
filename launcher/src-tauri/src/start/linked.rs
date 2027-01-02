//! The settings the launcher shares with the game's own F10 menu, and how both write them.

use crate::pairs::Pairs;

pub use crate::launch::links::{
    ANTI_LAG, DISPLAY, FOV, FRAME_GEN, FSR, Links as Map, QUALITY, RATE, RESOLUTION, ULTRAWIDE,
};

pub const LAYER: Map = &[("Profile", "default"), ("off", "off"), ("on", "on")];
pub const SCREEN_LIGHTING: Map = &[
    ("Profile", "default"),
    ("off", "off"),
    ("low", "low"),
    ("medium", "medium"),
    ("high", "high"),
];
pub const SHADOW: Map = &[
    ("Profile", "default"),
    ("low", "low"),
    ("medium", "medium"),
    ("high", "high"),
];
pub const REFLECTION: Map = &[
    ("Profile", "default"),
    ("low", "low"),
    ("medium", "medium"),
    ("high", "high"),
    ("ultra", "ultra"),
];

/// `$LinkedSharpening`.
pub const SHARPENING: [&str; 11] = [
    "off", "0.1", "0.2", "0.3", "0.4", "0.5", "0.6", "0.7", "0.8", "0.9", "1.0",
];
/// `$FlareChoices`, without `Profile`.
pub const FLARE: [&str; 21] = [
    "0.0", "0.05", "0.1", "0.15", "0.2", "0.25", "0.3", "0.35", "0.4", "0.45", "0.5", "0.55",
    "0.6", "0.65", "0.7", "0.75", "0.8", "0.85", "0.9", "0.95", "1.0",
];

/// `$LinkedSharpAliases`: F10 writes the most as 1. Its default is off, unlike the launcher's profile.
pub fn sharpening(value: &str) -> &str {
    match value.to_ascii_lowercase().as_str() {
        "1" => "1.0",
        "0" | "0.0" | "default" => "off",
        _ => value,
    }
}

/// `Remove-Star`: the star in front of the best choice.
pub fn plain(value: &str) -> &str {
    value.strip_prefix('★').map_or(value, str::trim_start)
}

/// As PowerShell's `-eq`, which has no regard for case; a missing value only equals a missing one.
pub fn same(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
        (None, None) => true,
        _ => false,
    }
}

/// `-in`.
pub fn one_of(value: &str, list: &[&str]) -> bool {
    list.iter().any(|v| same(Some(v), Some(value)))
}

/// What the launcher wrote last time, `launcher-wrote.ini`: lines that match `^(\w+)=(.*)$`.
pub fn read_wrote(text: &str) -> Pairs {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    lines(text)
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| !key.is_empty() && key.chars().all(word))
        .collect()
}

/// The lines with something in them, whatever ends them.
pub fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\r', '\n']).filter(|line| !line.is_empty())
}
