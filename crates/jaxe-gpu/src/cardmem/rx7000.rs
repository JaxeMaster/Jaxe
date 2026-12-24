//! Validate the launcher's RX 7000 defaults against the selected DXGI device.
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Options {
    pub(crate) packed_positions: bool,
    pub(crate) packed_reuse: bool,
    pub(crate) staged_batch: bool,
}

static OPTIONS: OnceLock<Options> = OnceLock::new();

fn supported(vendor: u32, device: u32, discrete: bool, name: &str) -> bool {
    if vendor != 0x1002
        || !discrete
        || crate::rt::navi2x(vendor, device)
        || matches!(device, 0x7550 | 0x7590)
    {
        return false;
    }
    // Navi 33 mobile includes 73f0. Require an RX model as well so
    // workstation cards and integrated Radeon 7xxM parts stay separate.
    let name = name.trim_end_matches('\0').to_ascii_uppercase();
    let Some((prefix, model)) = name.split_once("RX") else {
        return false;
    };
    if prefix.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    let model = model.trim_start();
    let Some(digits) = model.get(..4) else {
        return false;
    };
    let suffix = model[4..]
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next();
    digits.starts_with('7')
        && digits.bytes().all(|c| c.is_ascii_digit())
        && matches!(suffix, Some("" | "M" | "S" | "XT" | "XTX" | "MXT" | "GRE"))
}

fn resolve(eligible: bool, automatic: bool, bench: bool, read: impl Fn(&str) -> bool) -> Options {
    // A profile may have been constructed for a different GPU. Explicit
    // standalone experiments retain their existing opt-in behavior.
    if automatic && !eligible {
        return Options::default();
    }
    Options {
        packed_positions: read("JAXE_RT_PACKED_INDICES"),
        packed_reuse: read("JAXE_RT_EXACT_PACKED_REUSE"),
        staged_batch: (bench || eligible) && read("JAXE_STAGED_UPLOAD_BATCH"),
    }
}

pub(crate) fn init(vendor: u32, device: u32, discrete: bool, name: &str) {
    OPTIONS.get_or_init(|| {
        let read = |key: &str| std::env::var(key).as_deref() == Ok("1");
        let automatic = read("JAXE_RX7000_AUTO");
        let eligible = supported(vendor, device, discrete, name);
        let options = resolve(eligible, automatic, cfg!(feature = "bench"), read);
        if automatic || eligible {
            tracing::info!(eligible, automatic, ?options, "RX 7000 rendering options");
        }
        options
    });
}

pub(crate) fn options() -> Options {
    OPTIONS.get().copied().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_discrete_rx7000_accepts_desktop_and_mobile_models() {
        for (device, name) in [
            (0x7480, "AMD Radeon RX 7600\0\0"),
            (0x73f0, "Radeon RX7600M XT"),
            (0x7480, "RX 7700S"),
            (0x747e, "radeon rx 7800 xt"),
            (0x744c, "AMD Radeon RX 7900XTX"),
        ] {
            assert!(supported(0x1002, device, true, name), "{name}");
            assert!(!supported(0x1002, device, false, name));
            assert!(!supported(0x10de, device, true, name));
        }
        for name in [
            "RX 79000",
            "RX 780M",
            "RX 9070 XT",
            "RX 6700 XT",
            "Radeon PRO W7900",
            "Radeon 890M",
            "TRX 7900",
        ] {
            assert!(!supported(0x1002, 0x744c, true, name), "{name}");
        }
        for device in [0x73df, 0x7550] {
            assert!(!supported(0x1002, device, true, "RX 7900 XT"));
        }
    }

    #[test]
    fn auto_checks_selected_adapter_and_preserves_each_override() {
        let all = Options {
            packed_positions: true,
            packed_reuse: true,
            staged_batch: true,
        };
        assert_eq!(resolve(true, true, false, |_| true), all);
        assert_eq!(resolve(false, true, true, |_| true), Options::default());
        assert_eq!(resolve(true, false, false, |_| false), Options::default());
        assert_eq!(resolve(false, false, true, |_| true), all);
        for (key, expected) in [
            (
                "JAXE_RT_PACKED_INDICES",
                Options {
                    packed_positions: false,
                    ..all
                },
            ),
            (
                "JAXE_RT_EXACT_PACKED_REUSE",
                Options {
                    packed_reuse: false,
                    ..all
                },
            ),
            (
                "JAXE_STAGED_UPLOAD_BATCH",
                Options {
                    staged_batch: false,
                    ..all
                },
            ),
        ] {
            assert_eq!(resolve(true, true, false, |k| k != key), expected);
        }
    }
}
