//! RX 6000 shading opt-in. Memory management is independent.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static ENABLED: AtomicBool = AtomicBool::new(false);
fn matches_card(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name.split_once("RX").is_some_and(|(_, model)| {
        let digits = model
            .trim_start()
            .bytes()
            .take_while(u8::is_ascii_digit)
            .collect::<Vec<_>>();
        digits.len() == 4 && digits[0] == b'6'
    })
}

pub(crate) fn init(name: &str, amd: bool) -> bool {
    // Profile-only smoke test. Never spoof device feature queries or driver
    // workarounds. The launcher also selects the 12 GB streaming policy.
    let forced = amd && std::env::var("JAXE_TEST_RX6700XT").is_ok_and(|v| v.trim() == "1");
    if forced {
        tracing::info!(
            actual = %name.trim_end_matches(char::from(0)),
            "SMOKE ONLY: RX 6700 XT adaptive profile forced on real AMD adapter"
        );
    }
    let supported = amd && (matches_card(name) || forced);
    let enabled = supported
        && !std::env::var("JAXE_RX6000_AUTO")
            .is_ok_and(|s| s.trim() == "0" || s.trim().eq_ignore_ascii_case("off"));
    ENABLED.store(enabled, Relaxed);
    if supported {
        tracing::info!(enabled, "RX 6000 adaptive shading");
    }
    supported
}

pub(crate) fn enabled() -> bool {
    ENABLED.load(Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generation_is_specific() {
        for name in ["AMD Radeon RX 6700 XT", "RX6600M", "RX 6950 XT"] {
            assert!(matches_card(name));
        }
        for name in [
            "RX 660",
            "RX 7600M XT",
            "RX 9070 XT",
            "Radeon 680M",
            "RX 60000",
        ] {
            assert!(!matches_card(name));
        }
    }
}
