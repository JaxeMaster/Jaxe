//! Validate the launcher's RX 6000 and RX 7000 defaults against the selected DXGI device.
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Options {
    pub(crate) packed_positions: bool,
    pub(crate) packed_reuse: bool,
    pub(crate) staged_batch: bool,
    pub(crate) gather_opt: bool,
}

static OPTIONS: OnceLock<Options> = OnceLock::new();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Series {
    Rx6000,
    Rx7000,
}

fn selected(vendor: u32, device: u32, discrete: bool, name: &str) -> Option<Series> {
    if vendor != 0x1002 || !discrete || matches!(device, 0x7550 | 0x7590) {
        return None;
    }
    // Navi 33 mobile includes 73f0. Require an RX model as well so
    // workstation cards and integrated Radeon 7xxM parts stay separate.
    let name = name.trim_end_matches('\0').to_ascii_uppercase();
    let (prefix, model) = name.split_once("RX")?;
    if prefix.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let model = model.trim_start();
    let digits = model.get(..4)?;
    if !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let suffix = model[4..]
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .next();
    if !matches!(suffix, Some("" | "M" | "S" | "XT" | "XTX" | "MXT" | "GRE")) {
        return None;
    }
    match (digits.as_bytes()[0], crate::rt::navi2x(vendor, device)) {
        (b'6', true) => Some(Series::Rx6000),
        (b'7', false) => Some(Series::Rx7000),
        _ => None,
    }
}

fn resolve(selected: Option<Series>, bench: bool, read: impl Fn(&str) -> bool) -> Options {
    // A profile may have been constructed for a different GPU. Reject
    // mismatched or conflicting markers even across two supported cards.
    if (read("JAXE_RX6000_RENDER_AUTO") && selected != Some(Series::Rx6000))
        || (read("JAXE_RX7000_AUTO") && selected != Some(Series::Rx7000))
    {
        return Options::default();
    }
    Options {
        gather_opt: selected == Some(Series::Rx6000) && read("JAXE_RX6000_GATHER_OPT"),
        packed_positions: read("JAXE_RT_PACKED_INDICES"),
        packed_reuse: read("JAXE_RT_EXACT_PACKED_REUSE"),
        staged_batch: (bench || selected.is_some()) && read("JAXE_STAGED_UPLOAD_BATCH"),
    }
}

pub(crate) fn init(vendor: u32, device: u32, discrete: bool, name: &str) {
    OPTIONS.get_or_init(|| {
        let read = |key: &str| std::env::var(key).as_deref() == Ok("1");
        let selected = selected(vendor, device, discrete, name);
        let options = resolve(selected, cfg!(feature = "bench"), read);
        if read("JAXE_RX6000_RENDER_AUTO") || selected == Some(Series::Rx6000) {
            tracing::info!(?selected, ?options, "RX 6000 rendering options");
        }
        if read("JAXE_RX7000_AUTO") || selected == Some(Series::Rx7000) {
            tracing::info!(?selected, ?options, "RX 7000 rendering options");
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
        let supported =
            |v, d, discrete, n: &str| selected(v, d, discrete, n) == Some(Series::Rx7000);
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
    fn rx6000_needs_discrete_amd_model_and_navi2x_id() {
        for (device, name) in [
            (0x743f, "AMD Radeon RX 6400"),
            (0x73ff, "RX6600M"),
            (0x73df, "RX 6700S"),
            (0x73bf, "Radeon RX 6900 XT\0"),
        ] {
            assert_eq!(selected(0x1002, device, true, name), Some(Series::Rx6000));
            assert_eq!(selected(0x1002, device, false, name), None);
            assert_eq!(selected(0x10de, device, true, name), None);
            for wrong in [0x73f0, 0x7480, 0x7550, 0] {
                assert_eq!(selected(0x1002, wrong, true, name), None);
            }
        }
        for name in [
            "RX 60000",
            "TRX 6700",
            "Radeon 680M",
            "RX 7900 XT",
            "PRO W6800",
        ] {
            assert_eq!(selected(0x1002, 0x73df, true, name), None);
        }
    }

    #[test]
    fn auto_checks_selected_adapter_and_preserves_each_override() {
        let all = Options {
            packed_positions: true,
            packed_reuse: true,
            staged_batch: true,
            gather_opt: false,
        };
        let rx6 = "JAXE_RX6000_RENDER_AUTO";
        let rx7 = "JAXE_RX7000_AUTO";
        for (series, other) in [(Series::Rx6000, rx7), (Series::Rx7000, rx6)] {
            let all = Options {
                gather_opt: series == Series::Rx6000,
                ..all
            };
            let on = |key: &str| key != other;
            assert_eq!(resolve(Some(series), false, on), all);
            assert_eq!(resolve(None, true, on), Options::default());
            assert_eq!(resolve(Some(series), false, |_| true), Options::default());
            assert_eq!(
                resolve(Some(series), true, |k| k == other || (k != rx6 && k != rx7)),
                Options::default()
            );
            for (key, expected) in [
                (
                    "JAXE_RX6000_GATHER_OPT",
                    Options {
                        gather_opt: false,
                        ..all
                    },
                ),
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
                assert_eq!(
                    resolve(Some(series), false, |k| on(k) && k != key),
                    expected
                );
            }
        }
        let standalone = |k: &str| k != rx6 && k != rx7;
        assert_eq!(resolve(None, true, standalone), all);
        assert_eq!(
            resolve(None, false, standalone),
            Options {
                staged_batch: false,
                ..all
            }
        );
        assert_eq!(
            resolve(Some(Series::Rx6000), false, |_| false),
            Options::default()
        );
    }
}
