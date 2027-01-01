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

pub(crate) fn supports_stream_tuning(vendor: u32, device: u32, discrete: bool, name: &str) -> bool {
    selected(vendor, device, discrete, name).is_some()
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

/// Automatic choices require both launcher markers. Never infer these from
/// the modeled memory size, compatibility mode or a forced benchmark profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tuning {
    pub(crate) compute: bool,
    pub(crate) small_textures: bool,
    pub(crate) compact_rt: bool,
    pub(crate) whole_rt: bool,
    pub(crate) upload_ranges: bool,
}

static TUNING: OnceLock<Tuning> = OnceLock::new();

pub(crate) fn tuning() -> Tuning {
    TUNING.get().copied().unwrap_or_default()
}

fn tune(
    selected: Option<Series>,
    native: bool,
    bytes: u64,
    free: u64,
    ram: u64,
    env: impl Fn(&str) -> Option<String>,
) -> Tuning {
    let on = |key| env(key).as_deref() == Some("1");
    if !native
        || selected != Some(Series::Rx6000)
        || !on("JAXE_RX6000_RENDER_AUTO")
        || !on("JAXE_RX6000_TUNING")
        || on("JAXE_RX7000_AUTO")
    {
        return Tuning::default();
    }
    let automatic = |key| env(key).is_none_or(|v| v == "1");
    // Tolerate small firmware reservations. Unknown capacity never selects
    // either allocation strategy. Honor even an explicit compact-heaps Off.
    let gb = super::auto::profile(bytes, true);
    let small = (4..=8).contains(&gb);
    let managed = automatic("JAXE_MEMORY_AUTO");
    let rt = managed
        && env("JAXE_RT_WHOLE").is_none()
        && !env("JAXE_RT").is_some_and(|s| s.eq_ignore_ascii_case("off"));
    Tuning {
        compute: env("JAXE_UNIFORM_LOADS").is_none() && on("JAXE_RX6000_LIVE_LANES"),
        small_textures: managed
            && small
            && env("JAXE_TEX_BLOCK_MB").is_none()
            && env("JAXE_COMPACT_HEAPS").is_none(),
        compact_rt: rt && (4..=12).contains(&gb) && automatic("JAXE_RX6000_COMPACT_RT"),
        whole_rt: rt && gb >= 16 && free >= 13 << 30 && automatic("JAXE_RX6000_WHOLE_RT"),
        upload_ranges: on("JAXE_RX6000_UPLOAD_RANGES")
            && env("JAXE_GPU_UPLOAD").as_deref() != Some("0")
            && ram >= 4 << 30,
    }
}

pub(crate) fn init(
    vendor: u32,
    device: u32,
    discrete: bool,
    name: &str,
    bytes: u64,
    free: impl FnOnce() -> u64,
) {
    OPTIONS.get_or_init(|| {
        let read = |key: &str| match std::env::var_os(key) {
            Some(v) => v == "1",
            None => key == "JAXE_RT_EXACT_PACKED_REUSE" && crate::gpu_cost::blas(),
        };
        let selected = selected(vendor, device, discrete, name);
        let options = resolve(selected, cfg!(feature = "bench"), read);
        if read("JAXE_RX6000_RENDER_AUTO") || selected == Some(Series::Rx6000) {
            let tuning = TUNING.get_or_init(|| {
                tune(
                    selected,
                    !crate::host::on_wine(),
                    bytes,
                    free(),
                    crate::host::memory_headroom().map_or(0, |(ram, commit)| ram.min(commit)),
                    |k| match k {
                        "JAXE_RT" => crate::frame_work::ray_setting(),
                        _ => std::env::var(k).ok(),
                    },
                )
            });
            jaxe_shader::emit::set_rx6000_compute(tuning.compute);
            tracing::info!(?selected, ?options, ?tuning, "RX 6000 rendering options");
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
    fn rx6000_tuning_requires_native_profile_and_respects_pressure_and_overrides() {
        let rx6 = selected(0x1002, 0x73ff, true, "Radeon RX 6600");
        let run = |series, native, gb: u64, free: u64, ram: u64, overrides: &[(&str, &str)]| {
            tune(series, native, gb << 30, free << 30, ram << 30, |k| {
                overrides
                    .iter()
                    .find(|p| p.0 == k)
                    .map(|p| p.1.to_string())
                    .or_else(|| {
                        matches!(
                            k,
                            "JAXE_RX6000_RENDER_AUTO"
                                | "JAXE_RX6000_TUNING"
                                | "JAXE_RX6000_UPLOAD_RANGES"
                                | "JAXE_RX6000_LIVE_LANES"
                        )
                        .then(|| "1".into())
                    })
            })
        };
        let off = Tuning::default();
        for other in [None, Some(Series::Rx7000)] {
            assert_eq!(run(other, true, 8, 7, 8, &[]), off);
        }
        assert_eq!(run(rx6, false, 8, 7, 8, &[]), off);
        for opt in [
            ("JAXE_RX6000_RENDER_AUTO", "0"),
            ("JAXE_RX6000_TUNING", "0"),
            ("JAXE_RX7000_AUTO", "1"),
        ] {
            assert_eq!(run(rx6, true, 8, 7, 8, &[opt]), off);
        }
        for gb in [0, 4, 8, 10, 12, 16] {
            let t = run(rx6, true, gb, gb, 5, &[]);
            assert_eq!(t.small_textures, gb == 4 || gb == 8);
            assert_eq!(t.compact_rt, (4..=12).contains(&gb));
            assert_eq!(t.whole_rt, gb == 16);
            assert!(t.compute && t.upload_ranges);
        }
        assert!(!run(rx6, true, 15, 14, 8, &[]).whole_rt);
        assert!(!run(rx6, true, 8, 7, 8, &[("JAXE_GPU_UPLOAD", "0")]).upload_ranges);
        let low = run(rx6, true, 16, 11, 3, &[]);
        assert!(!low.whole_rt && !low.upload_ranges);
        let manual = run(
            rx6,
            true,
            8,
            7,
            8,
            &[
                ("JAXE_TEX_BLOCK_MB", "16"),
                ("JAXE_RT", "off"),
                ("JAXE_RX6000_UPLOAD_RANGES", "0"),
                ("JAXE_UNIFORM_LOADS", "1"),
            ],
        );
        assert_eq!(manual, off);
        let unmanaged = run(rx6, true, 8, 7, 8, &[("JAXE_MEMORY_AUTO", "0")]);
        assert!(!unmanaged.small_textures && !unmanaged.compact_rt);
        assert!(unmanaged.compute && unmanaged.upload_ranges);
    }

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
