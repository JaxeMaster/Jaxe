//! Select a one-time stock renderer after a matching managed proxy failure.
//! Only reads files. The ordinary Play setup owns changes to managed files.
use std::fs;
use std::path::Path;

fn regular(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.is_file()
}

pub(super) fn stamp(
    root: &Path,
    hash: impl Fn(&Path) -> std::io::Result<String>,
) -> Option<String> {
    let bin = root.join("bin");
    let mark = bin.join("OptiScaler.jaxe");
    let settings = bin.join("OptiScaler.ini");
    let proxy = bin.join("winmm.dll");
    if !regular(&mark)
        || !regular(&settings)
        || !regular(&proxy)
        || fs::metadata(&mark).ok()?.len() > 4096
    {
        return None;
    }
    let text = fs::read_to_string(mark).ok()?;
    let first = text.trim_start_matches('\u{feff}').lines().next()?;
    let (digest, package) = match first.split_once('|') {
        None => (first, "optiscaler"),
        Some((sum, name)) if name.eq_ignore_ascii_case("winmm.dll") => (sum, "amdnr"),
        _ => return None,
    };
    if digest.len() != 64
        || !digest.bytes().all(|c| c.is_ascii_hexdigit())
        || !hash(&settings).ok()?.eq_ignore_ascii_case(digest)
    {
        return None;
    }
    let source = root.join(package).join("OptiScaler.dll");
    if !regular(&source) {
        return None;
    }
    let current = hash(&proxy).ok()?;
    if current.is_empty() || !hash(&source).ok()?.eq_ignore_ascii_case(&current) {
        return None;
    }
    Some(format!("{first}/{}", current.to_ascii_uppercase()))
}

pub(super) fn overridden(extra: &str) -> bool {
    extra.split(';').any(|entry| {
        let name = entry.trim_start().to_ascii_uppercase();
        [
            "JAXE_UPSCALER",
            "JAXE_FG_MODULE",
            "JAXE_FSR_PATH",
            "JAXE_NATIVE_NR",
            "JAXE_ANR",
        ]
        .iter()
        .any(|key| name.starts_with(key))
    })
}

pub(super) fn matches_crash(log: &str) -> bool {
    let mut left = 0u8;
    for line in log.lines() {
        if left > 0 && line.starts_with(' ') {
            let frame = line.trim_start_matches(' ');
            if let Some(after) = frame.strip_prefix("#2 ") {
                if after
                    .trim_start_matches(' ')
                    .eq_ignore_ascii_case("winmm.dll+0x4e21e")
                {
                    return true;
                }
            }
            left -= 1;
            continue;
        }
        left = 0;
        if !line
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("jaxe:"))
        {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        let Some(rest) =
            lower.strip_prefix("jaxe: unhandled exception 0xe06d7363 at kernelbase.dll+0x")
        else {
            continue;
        };
        let Some((offset, message)) = rest.split_once(' ') else {
            continue;
        };
        if !offset.is_empty()
            && offset.bytes().all(|b| b.is_ascii_hexdigit())
            && message.contains("bad_optional_access")
        {
            left = 13;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_matching_frame_in_the_same_report_counts() {
        let header = "jaxe: unhandled exception 0xe06d7363 at KERNELBASE.dll+0x11 (C++ bad_optional_access thrown)";
        let frame = "  #2  winmm.dll+0x4e21e";
        let log =
            format!("{header}\r\n  #0  KERNELBASE.dll+0x11\r\n  #1  other.dll+0x22\r\n{frame}\r\n");
        assert!(matches_crash(&log));
        assert!(!matches_crash(&log.replace("#2", "#3")));
        assert!(!matches_crash(&log.replace("4e21e", "4e21f")));
        assert!(!matches_crash(&log.replace("bad_optional_access", "other")));
        assert!(!matches_crash(&format!("{header}\nnew record\n{frame}")));
        assert!(matches_crash(&format!(
            "{header}\n{}{frame}",
            "  more\n".repeat(12)
        )));
        assert!(!matches_crash(&format!(
            "{header}\n{}{frame}",
            "  more\n".repeat(13)
        )));
    }
    #[test]
    fn respect_manual_renderer_flags() {
        assert!(!overridden("JAXE_LOG=info;JAXE_OTHER=off"));
        for key in [
            "upscaler_mode",
            "fg_module",
            "FSR_PATH",
            "native_nr",
            "ANR_setting",
        ] {
            assert!(overridden(&format!("JAXE_LOG=1; jaxe_{key}=value")));
        }
    }
    #[test]
    fn changed_installation_or_configuration_cancels_the_offer() {
        let root = std::env::temp_dir().join(format!("recovery-proxy-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for dir in ["bin", "optiscaler", "amdnr"] {
            fs::create_dir(root.join(dir)).unwrap();
        }
        let mark = root.join("bin/OptiScaler.jaxe");
        let ini = root.join("bin/OptiScaler.ini");
        let proxy = root.join("bin/winmm.dll");
        let hash = |path: &Path| fs::read_to_string(path);
        assert!(stamp(&root, hash).is_none());
        let digest = "A".repeat(64);
        fs::write(&ini, &digest).unwrap();
        fs::write(&mark, &digest).unwrap();
        fs::write(&proxy, "B".repeat(64)).unwrap();
        fs::write(root.join("optiscaler/OptiScaler.dll"), "B".repeat(64)).unwrap();
        assert_eq!(
            stamp(&root, hash),
            Some(format!("{digest}/{}", "B".repeat(64)))
        );
        fs::write(&proxy, "different user file").unwrap();
        assert!(stamp(&root, hash).is_none());
        fs::write(&mark, format!("{digest}|winmm.dll\r\nsecond line")).unwrap();
        fs::write(root.join("amdnr/OptiScaler.dll"), "C".repeat(64)).unwrap();
        fs::write(&proxy, "C".repeat(64)).unwrap();
        assert!(stamp(&root, hash).is_some());
        fs::write(&ini, "edited").unwrap();
        assert!(stamp(&root, hash).is_none());
    }
}
