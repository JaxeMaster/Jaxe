//! Match the specific plugin stack, excluding unrelated overlay reports.
fn address(line: &str, index: Option<&str>) -> Option<String> {
    if !line.starts_with(' ') {
        return None;
    }
    let (frame, location) = line
        .trim_start_matches(' ')
        .strip_prefix('#')?
        .split_once(' ')?;
    if frame.is_empty()
        || !frame.bytes().all(|c| c.is_ascii_digit())
        || index.is_some_and(|i| i != frame)
    {
        return None;
    }
    Some(location.trim_start_matches(' ').to_ascii_lowercase())
}

fn plugin(mut lines: std::str::Lines<'_>) -> bool {
    for (index, expected) in [("1", "d3d11.dll+0xea51"), ("2", "d3d11.dll+0xd899")] {
        if lines
            .next()
            .and_then(|line| address(line, Some(index)))
            .as_deref()
            != Some(expected)
        {
            return false;
        }
    }
    for _ in 0..=12 {
        let Some(location) = lines.next().and_then(|line| address(line, None)) else {
            return false;
        };
        let Some(offset) = location.strip_prefix("d3d11.dll+0x") else {
            return false;
        };
        if offset.is_empty() || !offset.bytes().all(|c| c.is_ascii_hexdigit()) {
            return false;
        }
        if offset == "819be"
            && lines
                .clone()
                .next()
                .and_then(|line| address(line, None))
                .as_deref()
                == Some("gta6-custom-radio.asi+0x10930b")
        {
            return true;
        }
    }
    false
}

pub(super) fn matches_crash(log: &str) -> bool {
    let mut lines = log.lines();
    while let Some(header) = lines.next() {
        if !header.ends_with(')')
            || !header
                .to_ascii_lowercase()
                .starts_with("jaxe: unhandled exception 0xc0000005 at d3d11.dll+0xf94b (read 0x0: ")
        {
            continue;
        }
        let mut frames = lines.clone();
        for _ in 0..=8 {
            let Some(frame) = frames.next() else {
                break;
            };
            if !frame.starts_with(' ') {
                break;
            }
            if address(frame, Some("0")).as_deref() == Some("d3d11.dll+0xf94b")
                && plugin(frames.clone())
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    const LOG: &str = "jaxe: unhandled exception 0xc0000005 at d3d11.dll+0xf94b (read 0x0: test)\r\n  #0 d3d11.dll+0xf94b\r\n  #1 d3d11.dll+0xea51\r\n  #2 d3d11.dll+0xd899\r\n  #3 d3d11.dll+0x819be\r\n  #4 gta6-custom-radio.asi+0x10930b";
    #[test]
    fn only_a_same_record_plugin_caller_counts() {
        assert!(matches_crash(LOG));
        assert!(matches_crash(&LOG.to_ascii_uppercase()));
        for (old, new) in [
            ("gta6-custom-radio.asi", "overlay.dll"),
            ("  #4", "jaxe: new exception\n  #4"),
            ("read", "write"),
            ("ea51", "ea52"),
            ("10930b", "10930c"),
            ("  #1", " #9"),
        ] {
            assert!(!matches_crash(&LOG.replace(old, new)));
        }
    }
    #[test]
    fn allow_bounded_intermediate_direct3d_frames() {
        for n in [0, 1, 12, 13] {
            let stack = LOG.replace(
                "  #3",
                &format!("{}  #3", "  #3 d3d11.dll+0x12ab\n".repeat(n)),
            );
            assert_eq!(matches_crash(&stack), n <= 12);
        }
    }
}

pub(super) fn known(name: &str) -> Option<&'static str> {
    ["Custom Radio", "mgv_voice.asi"]
        .into_iter()
        .find(|k| k.eq_ignore_ascii_case(name))
}

pub(super) fn failed_plugin(log: &str) -> Option<&'static str> {
    if matches_crash(log) {
        return Some("Custom Radio");
    }
    let mut lines = log.lines();
    while let Some(header) = lines.next() {
        if !header.ends_with(')') {
            continue;
        }
        let lower = header.to_ascii_lowercase();
        let Some(rest) = lower
            .strip_prefix("jaxe: unhandled exception 0xc0000005 at mgv_voice.asi+0x11fb (read 0x")
        else {
            continue;
        };
        let Some((hex, _)) = rest.split_once(": ") else {
            continue;
        };
        if hex.is_empty() || !hex.bytes().all(|v| v.is_ascii_hexdigit()) {
            continue;
        }
        let mut frames = lines.clone();
        for _ in 0..=8 {
            let Some(frame) = frames.next() else {
                break;
            };
            if !frame.starts_with(' ') {
                break;
            }
            if address(frame, Some("0")).as_deref() == Some("mgv_voice.asi+0x11fb")
                && frames
                    .clone()
                    .next()
                    .and_then(|row| address(row, Some("1")))
                    .as_deref()
                    == Some("mgv_voice.asi+0x1560")
            {
                return Some("mgv_voice.asi");
            }
        }
    }
    None
}

#[cfg(test)]
mod voice_tests {
    use super::*;
    const LOG: &str = "jaxe: unhandled exception 0xc0000005 at mgv_voice.asi+0x11fb (read 0x3AF: error)\r\n details\r\n  #0 MGV_VOICE.ASI+0x11fb\r\n #1 mgv_voice.asi+0x1560\r\n";
    #[test]
    fn voice_requires_both_matching_frames_and_an_exact_header() {
        assert_eq!(failed_plugin(LOG), Some("mgv_voice.asi"));
        assert_eq!(known("MGV_VOICE.ASI"), Some("mgv_voice.asi"));
        assert!(known("other").is_none());
        for (from, to) in [
            ("#1", "#2"),
            ("0x1560", "0x1122"),
            ("0x3AF", "0xZ"),
            ("read", "write"),
            (" details", "details"),
        ] {
            assert_eq!(failed_plugin(&LOG.replace(from, to)), None);
        }
        assert!(failed_plugin(&LOG.replace(" details", &" note\n".repeat(9))).is_none());
    }
    #[test]
    fn voice_recovery_needs_a_failed_first_run() {
        use super::super::gpu_retry::{ResultOfPlay::*, classify};
        assert_eq!(
            classify(LOG, Some(1), false, true, |_| 0),
            ViseCrash("mgv_voice.asi")
        );
        for (status, retried, enabled) in [(0, false, true), (1, true, true), (1, false, false)] {
            assert_eq!(
                classify(LOG, Some(status), retried, enabled, |_| 0),
                Unchanged
            );
        }
    }
}

/// A Discord overlay report shares the first three frames with a radio failure.
/// Offer the one-run driver switch only for the complete RADV chain.
pub(super) fn overlay(log: &str) -> bool {
    let mut lines = log.lines();
    while let Some(header) = lines.next() {
        if !header.ends_with(')')
            || !header
                .to_ascii_lowercase()
                .starts_with("jaxe: unhandled exception 0xc0000005 at d3d11.dll+0xf94b (read 0x0: ")
        {
            continue;
        }
        let mut frames = lines.clone();
        for _ in 0..=8 {
            let Some(frame) = frames.next() else {
                break;
            };
            if !frame.starts_with(' ') {
                break;
            }
            if address(frame, Some("0")).as_deref() != Some("d3d11.dll+0xf94b") {
                continue;
            }
            let mut next = frames.clone();
            if next.next().and_then(|l| address(l, Some("1"))).as_deref()
                != Some("d3d11.dll+0xea51")
                || next.next().and_then(|l| address(l, Some("2"))).as_deref()
                    != Some("d3d11.dll+0xd899")
            {
                continue;
            }
            for _ in 0..=12 {
                let Some(loc) = next.next().and_then(|l| address(l, None)) else {
                    break;
                };
                let Some(off) = loc.strip_prefix("d3d11.dll+0x") else {
                    break;
                };
                if off.is_empty() || !off.bytes().all(|c| c.is_ascii_hexdigit()) {
                    break;
                }
                if off == "83226" {
                    let mut tail = next.clone();
                    if [
                        "discordhook64.dll+0x13c00",
                        "discordhook64.dll+0x2064b",
                        "vulkan_radeon.dll+0x1810a4",
                    ]
                    .into_iter()
                    .all(|want| tail.next().and_then(|l| address(l, None)).as_deref() == Some(want))
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod overlay_tests {
    use super::*;
    #[test]
    fn a_complete_overlay_chain_is_distinct_from_radio() {
        let stack = "jaxe: unhandled exception 0xc0000005 at d3d11.dll+0xf94b (read 0x0: reason)\n context\n  #0 d3d11.dll+0xf94b\n  #1 d3d11.dll+0xea51\n  #2 d3d11.dll+0xd899\n  #3 d3d11.dll+0xa1\n  #4 d3d11.dll+0x83226\n  #5 DiscordHook64.dll+0x13c00\n  #6 DiscordHook64.dll+0x2064b\n  #7 vulkan_radeon.dll+0x1810a4";
        assert!(overlay(stack));
        assert!(overlay(&stack.to_uppercase().replace('\n', "\r\n")));
        assert_eq!(failed_plugin(stack), None);
        for marker in [
            "#1", "0xa1", "0x83226", "0x13c00", "0x2064b", "0x1810a4", "read 0x0",
        ] {
            assert!(!overlay(&stack.replace(marker, "unrelated")));
        }
    }
}
