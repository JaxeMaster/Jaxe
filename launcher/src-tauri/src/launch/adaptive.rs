//! Match the prior launch only when the adapter, driver and display choices still agree.
use std::{fs, io::Read, path::Path};

pub(super) fn enabled(value: Option<&str>) -> bool {
    value.is_none_or(|v| {
        ["1", "true", "on", "yes"]
            .iter()
            .any(|k| v.trim().eq_ignore_ascii_case(k))
    })
}
pub(super) fn target(cap: &str) -> Option<&str> {
    (cap.len() == 2 && cap.parse::<u8>().is_ok_and(|n| (24..60).contains(&n))).then_some(cap)
}
fn hundredths(text: &str) -> Option<u8> {
    match text.as_bytes() {
        b"1.00" => Some(100),
        [b'0', b'.', a, b] if a.is_ascii_digit() && b.is_ascii_digit() => {
            Some((a - b'0') * 10 + b - b'0')
        }
        _ => None,
    }
}
fn apply(text: &str, profile: &str, quality: &str) -> Option<String> {
    let floor = match quality.to_ascii_lowercase().as_str() {
        "ultra quality" => 72,
        "quality" => 62,
        "balanced" => 53,
        "performance" => 45,
        "ultra performance" => 33,
        _ => return None,
    };
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let line = lines.next()?.to_ascii_lowercase();
    if lines.next()? != profile || lines.next().is_some() {
        return None;
    }
    let (to, rest) = line
        .strip_prefix("recommended fsr scale ")?
        .split_once(" (current ")?;
    let (from, fps) = rest.strip_suffix(" fps)")?.split_once(", target ")?;
    if fps.is_empty() || !fps.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
        return None;
    }
    let value = hundredths(to)?;
    if value < 33 || value.abs_diff(hundredths(from)?) > 5 {
        return None;
    }
    let scale = value.max(floor);
    Some(format!("{}.{:02}", scale / 100, scale % 100))
}
pub(super) fn recommendation(root: &Path, profile: &str, quality: &str) -> Option<String> {
    if quality.eq_ignore_ascii_case("Native") {
        return None;
    }
    let path = root.join("fsr-recommendation.txt");
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(4097)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() > 4096 {
        return None;
    }
    apply(&text, profile, quality)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lower_limit_tracks_the_preset_across_repeated_suggestions() {
        let text = "Recommended FSR scale 0.33 (current 0.38, target 30 FPS)\r\nsame\r\n";
        for (quality, want) in [
            ("Ultra Quality", "0.72"),
            ("Quality", "0.62"),
            ("Balanced", "0.53"),
            ("Performance", "0.45"),
            ("Ultra Performance", "0.33"),
        ] {
            assert_eq!(apply(text, "same", quality).as_deref(), Some(want));
        }
        assert_eq!(apply(text, "same", "Native"), None);
        assert_eq!(apply(text, "changed", "Quality"), None);
    }
    #[test]
    fn ignore_malformed_oversized_steps_and_extra_lines() {
        let ok = "Recommended FSR scale 0.69 (current 0.65, target 30 FPS)\nsame";
        assert_eq!(apply(ok, "same", "Quality").as_deref(), Some("0.69"));
        for bad in [
            ok.replace("0.69", "0.71"),
            ok.replace("0.69", "0.6"),
            format!("{ok}\nx"),
            ok.replace("0.69", "1.01"),
        ] {
            assert_eq!(apply(&bad, "same", "Quality"), None);
        }
    }
    #[test]
    fn cap_and_opt_out_are_respected() {
        for value in ["24", "30", "45", "59"] {
            assert_eq!(target(value), Some(value));
        }
        for value in ["15", "23", "60", "90", "120", "Off"] {
            assert_eq!(target(value), None);
        }
        assert!(enabled(None) && enabled(Some(" YES ")));
        assert!(!enabled(Some("0")) && !enabled(Some("off")));
    }
}
