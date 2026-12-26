//! `Get-LaunchDiagnosis`: what the end of a run's log says about why it failed. Only fixed messages and numbers from the
//! log are shown, never a line of it.

use std::sync::LazyLock;

use regex::Regex;

use super::logs::without_colours;
use super::pattern;
use crate::text;
use crate::text::Text;

pub fn diagnosis(tail: &str, commit: &str) -> Vec<Text> {
    static UNSUPPORTED: LazyLock<Regex> = pattern!(concat!(
        r"(?im)no table of the pieces' functions for this build \(pieces\): streamed buffers cannot be bound",
        r"(?: \(build ([a-f0-9]{16})\))?",
    ));
    static BARRIERS: LazyLock<Regex> =
        pattern!(r"(?im)^Error: Jaxe requires D3D12 enhanced barriers \(0x887A0004\)\.\s*$");
    static SOFTWARE: LazyLock<Regex> =
        pattern!("(?i)no compatible hardware adapter selected; D3D12 returned a software adapter");
    static SHADERS: LazyLock<Regex> = pattern!(
        r"(?im)^Error: (?:no replacement shaders:|the replacement shaders' folder [^\r\n]* cannot be read:)"
    );
    // The next two are from pull request #628 of the PowerShell launcher.
    static NOT_PE64: LazyLock<Regex> =
        pattern!(r"(?im)^Error: unsupported image: expected PE32\+, found ");
    // The cause is on a line of its own, in the language of Windows.
    static DISK_FULL: LazyLock<Regex> = pattern!(r"(?ims)^Error: .*\(os error 112\)");
    static STALLED: LazyLock<Regex> =
        pattern!(r"(?im)^Error: precompile stalled during [^\r\n]* after 60s without progress\b");
    static RUNTIME: LazyLock<Regex> =
        pattern!(r"(?im)^Error: Jaxe could not initialize Direct3D 12 \(0x887E0003\)\.\s*$");
    static MISMATCH: LazyLock<Regex> = pattern!(r"(?i)\b0x887E0003\b");
    static NO_DEVICE: LazyLock<Regex> = pattern!(r"(?im)^Error: no D3D12 device\s*$");
    static MEMORY: LazyLock<Regex> = pattern!("(?i)memory allocation of ");

    if let Some(found) = UNSUPPORTED.captures(tail) {
        return vec![match found.get(1) {
            Some(build) => text!(
                "reports.unsupportedBuild",
                text!("msg.unsupportedBuild"),
                build.as_str()
            ),
            None => text!("msg.unsupportedBuild"),
        }];
    }
    let simple = if BARRIERS.is_match(tail) {
        text!("msg.enhancedBarriers")
    } else if SOFTWARE.is_match(tail) {
        text!("msg.softwareAdapter")
    } else if SHADERS.is_match(tail) {
        text!("msg.shaderFolder")
    } else if NOT_PE64.is_match(tail) {
        text!("reports.notPe64")
    } else if DISK_FULL.is_match(tail) {
        text!("reports.diskFull")
    } else if STALLED.is_match(tail) {
        text!(
            "msg.shaderStall",
            text!("tool.Compile Shaders"),
            text!("tool.Save Logs")
        )
    } else if RUNTIME.is_match(tail) || (MISMATCH.is_match(tail) && NO_DEVICE.is_match(tail)) {
        text!("msg.d3dRuntime")
    } else if MEMORY.is_match(tail) {
        return commit_limit(tail, commit).unwrap_or_default();
    } else {
        return vec![];
    };
    vec![simple]
}

/// Memory that Windows did not give: only when the same run was refused memory for streamed data before.
fn commit_limit(tail: &str, commit: &str) -> Option<Vec<Text>> {
    static FAILED: LazyLock<Regex> =
        pattern!(r"(?im)^[ \t]*memory allocation of ([0-9]{1,20}) bytes failed[ \t]*\r?$");
    static REFUSED: LazyLock<Regex> = pattern!("(?i)the host refused to commit pages of the arena");
    static LIMIT: LazyLock<Regex> = pattern!(r"(?i)\b(?:os error |win32_error=)1455\b");
    static LENGTH: LazyLock<Regex> = pattern!(r"(?i)\blen=0x([a-f0-9]{1,15})\b");
    static USED: LazyLock<Regex> = pattern!(r"(?i)\bsystem_committed_bytes=([0-9]{1,18})\b");
    static MOST: LazyLock<Regex> = pattern!(r"(?i)\bsystem_commit_limit_bytes=([0-9]{1,18})\b");
    let failed = FAILED.captures(tail)?;
    let before = commit.to_owned() + &tail[..failed.get(0)?.start()];
    // The error and the sizes must be on the line of the refusal itself.
    let refusal = REFUSED.find_iter(&before).find_map(|found| {
        let breaks = ['\r', '\n'];
        let start = before[..found.start()].rfind(breaks).map_or(0, |at| at + 1);
        let end = before[found.start()..]
            .find(breaks)
            .map_or(before.len(), |at| found.start() + at);
        let line = without_colours(&before[start..end]);
        LIMIT.is_match(&line).then_some(line)
    })?;
    let mut lines = vec![text!("msg.commitLimit")];
    if let Some(length) = LENGTH.captures(&refusal) {
        let size = i64::from_str_radix(&length[1], 16).ok()?;
        lines.push(text!("msg.commitRequest", &size, &failed[1]));
    }
    let bytes = |pattern: &Regex| pattern.captures(&refusal)?[1].parse::<u64>().ok();
    if let (Some(used), Some(most)) = (bytes(&USED).filter(|used| *used > 0), bytes(&MOST)) {
        // `{0:F1}` rounds a half up.
        let megabytes = |bytes: u64| {
            let tenths = (bytes * 10 + (1 << 19)) >> 20;
            format!("{}.{}", tenths / 10, tenths % 10)
        };
        lines.push(text!(
            "msg.commitSample",
            &megabytes(used),
            &megabytes(most)
        ));
    }
    Some(lines)
}
