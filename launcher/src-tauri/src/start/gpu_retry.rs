//! GPU recovery applies to one launch. Neither the file's normal picks nor
//! the user's Advanced switches are edited when a retry is accepted.

fn split(entry: &str) -> Option<(&str, &str)> {
    let (key, value) = entry.split_once('=')?;
    Some((key.trim_start(), value.trim()))
}

pub(super) fn enabled(extra: &str) -> bool {
    let mut enabled = true;
    for (key, value) in extra.split(';').filter_map(split) {
        match key.to_ascii_uppercase().as_str() {
            "JAXE_FRAME_RATE"
            | "JAXE_FRAME_GENERATION"
            | "JAXE_FRAME_GENERATOR"
            | "JAXE_XESS_FG" => return false,
            "JAXE_GPU_RECOVERY" => {
                enabled = matches!(
                    value.to_ascii_lowercase().as_str(),
                    "1" | "true" | "on" | "auto"
                );
            }
            _ => {}
        }
    }
    enabled
}

pub(super) fn fresh(now: u64, when: u64) -> bool {
    now.checked_sub(when).is_some_and(|age| age <= 86_400)
}

pub(super) fn retry_extra(extra: &str, rate: &str, generator: &str, suite: &str) -> Option<String> {
    let mut keep = Vec::new();
    let mut trials = None;
    for entry in extra.split(';').filter(|e| !e.trim().is_empty()) {
        if let Some((key, value)) = split(entry)
            && key.eq_ignore_ascii_case("JAXE_DRIVING_TRIALS")
        {
            trials = Some(value);
            continue;
        }
        keep.push(entry);
    }
    if rate == "30"
        && generator.eq_ignore_ascii_case("Off")
        && (suite.is_empty() || suite.eq_ignore_ascii_case("Off"))
        && trials == Some("0")
    {
        return None;
    }
    keep.push("JAXE_DRIVING_TRIALS=0");
    Some(keep.join(";"))
}

fn stamped(line: &str) -> Option<&str> {
    let (time, msg) = line.split_once(' ')?;
    let stamp = time.strip_suffix('Z')?;
    if stamp.is_empty()
        || !stamp
            .bytes()
            .all(|c| c.is_ascii_digit() || b"T:.-".contains(&c))
    {
        return None;
    }
    Some(msg.trim_start_matches(' '))
}

pub(super) fn world(log: &str) -> bool {
    log.lines()
        .any(|line| stamped(line) == Some("INFO jaxe_hle::benchfly: play world confirmed"))
}

fn reason(text: &str) -> bool {
    const CODE: &str = "0x887a0006";
    let segment = text.split([';', '\r']).next().unwrap_or_default();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    segment.match_indices(CODE).any(|(i, _)| {
        segment[..i].chars().take(513).count() <= 512
            && !segment[..i].ends_with(word)
            && !segment[i + CODE.len()..].starts_with(word)
    })
}

fn numeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

fn removal_signal(log: &str) -> bool {
    const SIGNAL: &str = "uint64_max (removal signal)";
    log.lines().any(|line| {
        if !line
            .as_bytes()
            .windows(3)
            .any(|s| s.eq_ignore_ascii_case(b"max"))
        {
            return false;
        }
        let Some(msg) = stamped(line) else {
            return false;
        };
        let lower = msg.to_ascii_lowercase();
        let Some(rest) = lower.strip_prefix("warn jaxe_gpu::stall: ") else {
            return false;
        };
        let Some(details) = rest.trim_start_matches(' ').strip_prefix("stall: relay: ") else {
            return false;
        };
        details
            .split("completed before landing graphics ")
            .skip(1)
            .any(|part| {
                part.starts_with(SIGNAL)
                    || part
                        .split_once(", compute ")
                        .is_some_and(|(n, v)| numeric(n) && v.starts_with(SIGNAL))
            })
    })
}

pub(super) fn hung(log: &str, code: i32) -> bool {
    code != 0
        && log.lines().any(|line| {
            if !line.contains("887") {
                return false;
            }
            // Diagnostic notes can be much longer than the removal reason.
            // Match a reason on this host error only, never an unrelated note.
            let lower = line.to_ascii_lowercase();
            if let Some(failure) = lower.strip_prefix("jaxe: host gpu failure:") {
                return reason(failure) || failure.split("; device removed:").skip(1).any(reason);
            }
            let Some(msg) = stamped(line) else {
                return false;
            };
            let normalized=msg.to_ascii_lowercase();
            if normalized.strip_prefix("error jaxe_gpu::host: relay: getdeviceremovedreason returned 0x887a0006 at submission ").is_some_and(numeric){return true;}
            normalized.strip_prefix("error jaxe_gpu::host:")
                .is_some_and(|rest| rest.split("device removed:").skip(1).any(reason))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_terminal_host_hang_counts() {
        let detail = "; queued work".repeat(220);
        for prefix in [
            "2026-12-19T15:00:10.000Z ERROR jaxe_gpu::host: ",
            "jaxe: host GPU failure: ",
        ] {
            let line = format!(
                "{prefix}device was removed{detail}; device removed: GPU hung (0x887A0006)\r\n"
            );
            assert!(hung(&line, 1));
            assert!(!hung(&line, 0));
            assert!(!hung(&line.replace("device removed:", "note:"), 1));
            assert!(!hung(&line.replace("0006", "0005"), 1));
            assert!(!hung(&line.replace("0006", "00060"), 1));
            assert!(!hung(&line.replace("GPU hung", "\nGPU hung"), 1));
        }
        assert!(hung("jaxe: host GPU failure: error (0x887a0006)", -1));
        assert!(!hung("unrelated line: GPU hung (0x887A0006)", 1));
    }

    #[test]
    fn require_the_world_marker() {
        let marker = "2026-12-19T15:00:10Z  INFO jaxe_hle::benchfly: play world confirmed";
        assert!(world(&format!("{marker}\r\n")));
        assert!(!world(&format!("note {marker}")));
        assert!(!world(&format!("{marker} later")));
    }

    #[test]
    fn respect_age_and_manual_switches() {
        assert!(fresh(86_401, 1));
        assert!(!fresh(86_402, 1));
        assert!(!fresh(1, 2));
        assert!(enabled(""));
        assert!(enabled("JAXE_FRAME_RATE =45"));
        assert!(enabled("JAXE_GPU_RECOVERY=off;jaxe_gpu_recovery=auto"));
        assert!(!enabled("JAXE_GPU_RECOVERY=0"));
        for switch in [
            "FRAME_RATE",
            "FRAME_GENERATION",
            "FRAME_GENERATOR",
            "XESS_FG",
        ] {
            assert!(!enabled(&format!("JAXE_{switch}=off;JAXE_GPU_RECOVERY=1")));
        }
        let keep = "JAXE_LOG=info;JAXE_DRIVING_TRIALS=all;jaxe_driving_trials=on";
        assert_eq!(
            retry_extra(keep, "60", "On", "Off").as_deref(),
            Some("JAXE_LOG=info;JAXE_DRIVING_TRIALS=0")
        );
        assert_eq!(
            retry_extra("JAXE_DRIVING_TRIALS=0", "30", "Off", "Off"),
            None
        );
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ResultOfPlay {
    Unchanged,
    GpuHang,
    ProxyCrash,
    CleanPlay,
    ViseCrash(&'static str),
    Working,
    PreviousProfile,
}

/// Decide which snapshot to keep. Never learn from a one-off recovery launch.
pub(super) fn classify(
    log: &str,
    code: Option<i32>,
    retrying: bool,
    gpu_recovery: bool,
    count_frames: impl FnOnce(&str) -> usize,
) -> ResultOfPlay {
    use ResultOfPlay::*;
    let Some(status) = code.filter(|_| !retrying) else {
        return Unchanged;
    };
    if hung(log, status) {
        return if gpu_recovery { GpuHang } else { Unchanged };
    }
    if status != 0 && removal_signal(log) {
        return if gpu_recovery {
            PreviousProfile
        } else {
            Unchanged
        };
    }
    if status != 0
        && let Some(plugin) = super::radio_retry::failed_plugin(log)
    {
        return if gpu_recovery {
            ViseCrash(plugin)
        } else {
            Unchanged
        };
    }
    if status != 0 && super::clean_retry::matches_crash(log) {
        return if gpu_recovery { CleanPlay } else { Unchanged };
    }
    if status != 0 && super::proxy_retry::matches_crash(log) {
        return if gpu_recovery { ProxyCrash } else { Unchanged };
    }
    match count_frames(log) {
        3.. if world(log) => Working,
        0 if status != 0 && log.contains("jaxe_gpu::session: boot stage=") => PreviousProfile,
        _ => Unchanged,
    }
}

#[cfg(test)]
mod outcomes {
    use super::{ResultOfPlay::*, classify};

    #[test]
    fn a_late_hang_wins_over_rendered_frames_but_retries_are_ignored() {
        let log = "2026-12-19T15:00:10Z INFO jaxe_hle::benchfly: play world confirmed\njaxe: host GPU failure: device removed: GPU hung (0x887A0006)";
        assert_eq!(classify(log, Some(1), false, true, |_| 3), GpuHang);
        assert_eq!(classify(log, Some(1), true, true, |_| 3), Unchanged);
        assert_eq!(classify(log, None, false, true, |_| 3), Unchanged);
        assert_eq!(classify(log, Some(0), false, true, |_| 3), Working);
        assert_eq!(classify(log, Some(1), false, false, |_| 3), Unchanged);
    }

    #[test]
    fn loading_never_counts_as_a_working_session() {
        let boot = "jaxe_gpu::session: boot stage=device";
        assert_eq!(classify(boot, Some(1), false, true, |_| 3), Unchanged);
        assert_eq!(classify(boot, Some(1), false, true, |_| 0), PreviousProfile);
        assert_eq!(classify(boot, Some(0), false, true, |_| 0), Unchanged);
        let marker = "2026-12-19T15:00:10Z INFO jaxe_hle::benchfly: play world confirmed";
        assert_eq!(classify(marker, Some(1), false, true, |_| 2), Unchanged);
        assert_eq!(classify(marker, Some(1), false, true, |_| 3), Working);
    }
    #[test]
    fn early_hang_requires_an_exact_submission_record() {
        let msg = "2026-12-19T15:00:10Z ERROR jaxe_gpu::host: relay: GetDeviceRemovedReason returned 0x887A0006 at submission 84";
        assert_eq!(classify(msg, Some(1), false, true, |_| 0), GpuHang);
        for bad in [
            format!("note: {msg}"),
            msg.replace("84", ""),
            msg.replace("0006", "0005"),
            format!("{msg} instead"),
        ] {
            assert_eq!(classify(&bad, Some(1), false, true, |_| 0), Unchanged);
        }
        assert_eq!(classify(msg, Some(0), false, true, |_| 0), Unchanged);
    }

    #[test]
    fn a_removal_fence_only_allows_the_previous_working_profile() {
        let world = "2026-12-19T15:00:10Z INFO jaxe_hle::benchfly: play world confirmed";
        for pair in [
            "UINT64_MAX (removal signal), compute 11",
            "10, compute UINT64_MAX (removal signal)",
        ] {
            let log = format!(
                "{world}\n2026-12-19T15:00:10.000Z WARN jaxe_gpu::stall:   stall: relay: 258 lists, completed before landing graphics {pair}"
            );
            assert_eq!(classify(&log, Some(1), false, true, |_| 3), PreviousProfile);
            assert_eq!(classify(&log, Some(1), false, false, |_| 3), Unchanged);
            assert_eq!(classify(&log, Some(0), false, true, |_| 3), Working);
            assert_eq!(
                classify(
                    &log.replace("UINT64_MAX", "11"),
                    Some(1),
                    false,
                    true,
                    |_| 3
                ),
                Working
            );
            assert_eq!(classify(&log, Some(1), true, true, |_| 3), Unchanged);
        }
    }
}
