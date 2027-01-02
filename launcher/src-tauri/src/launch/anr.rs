//! Native ANR runs offline on the current engine. OptiScaler has its own path.
use std::path::Path;
pub(crate) fn mode(up: &str) -> Option<&'static str> {
    if up.eq_ignore_ascii_case("ANR SR (Experimental)") {
        Some("sr")
    } else if up.eq_ignore_ascii_case("ANR RR (Experimental)") {
        Some("rr")
    } else {
        None
    }
}

pub(crate) fn count(pick: &str) -> Option<u32> {
    (2..=6).find(|n| pick.eq_ignore_ascii_case(&format!("ANR {n}x (Native)")))
}

pub(crate) fn offline<'a>(
    old: bool,
    online: bool,
    bench: bool,
    extra: impl Fn(&str) -> Option<&'a str>,
) -> bool {
    !old && !online
        && !bench
        && extra("JAXE_DRIVE_BENCH") != Some("1")
        && extra("JAXE_FSR_PATH").unwrap_or_default().is_empty()
        && extra("JAXE_UPSCALER").is_none()
}
pub(crate) fn use_generator(offline: bool, contains: impl Fn(&str) -> bool) -> bool {
    offline
        && ![
            "JAXE_FRAME_GENERATION",
            "JAXE_FRAME_GENERATOR",
            "JAXE_XESS_FG",
            "JAXE_FSR_FG_SWAPCHAIN",
        ]
        .into_iter()
        .any(contains)
}

const SDK_SHA256: &str = "0e0ced1f3478ab19bc9285a57acace6ef1be29283011ecec486aac61e0a1b6f8";
pub(crate) fn ready(
    bin: &Path,
    blocked: bool,
    linked: impl Fn(&Path) -> bool,
    hash: impl Fn(&Path) -> std::io::Result<String>,
) -> bool {
    if blocked || bin.join("OptiScaler.ini").try_exists().unwrap_or(true) {
        return false;
    }
    let sdk = bin.join("anr");
    let programs = sdk.join("programs");
    let table = sdk.join("path_table.json");
    let dll = sdk.join("anr.dll");
    [&sdk, &programs, &table, &dll].iter().all(|p| !linked(p))
        && programs.is_dir()
        && table.is_file()
        && dll.is_file()
        && hash(&dll).is_ok_and(|s| s.eq_ignore_ascii_case(SDK_SHA256))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_is_distinct_from_optiscaler() {
        assert_eq!(mode("ANR SR (Experimental)"), Some("sr"));
        assert_eq!(mode("anr rr (experimental)"), Some("rr"));
        assert_eq!(mode("FSR"), None);
        for n in 2..=6 {
            assert_eq!(count(&format!("ANR {n}x (Native)")), Some(n));
        }
        for fg in [
            "ANR 2x (OptiScaler)",
            "ANR 1x (Native)",
            "ANR 7x (Native)",
            "XeSS 2x",
        ] {
            assert_eq!(count(fg), None);
        }
    }
    #[test]
    fn multiplayer_bench_legacy_and_backend_override_disable_native() {
        for bits in 0..64 {
            assert_eq!(
                offline(bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, |k| match k {
                    "JAXE_DRIVE_BENCH" if bits & 8 != 0 => Some("1"),
                    "JAXE_FSR_PATH" if bits & 16 != 0 => Some("other"),
                    "JAXE_UPSCALER" if bits & 32 != 0 => Some("fsr"),
                    _ => None,
                }),
                bits == 0
            );
        }
        assert!(offline(false, false, false, |_| None));
    }
    #[test]
    fn generation_overrides_do_not_enable_native() {
        assert!(!use_generator(false, |_| false));
        for name in [
            "JAXE_FRAME_GENERATION",
            "JAXE_FRAME_GENERATOR",
            "JAXE_XESS_FG",
            "JAXE_FSR_FG_SWAPCHAIN",
        ] {
            assert!(!use_generator(true, |k| k == name));
        }
        assert!(use_generator(true, |k| k == "OTHER"));
    }
}
