//! Adapter-local choices. A launcher label, a VRAM override or an unavailable
//! feature query alone must never redirect a native GPU.
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Card {
    Pascal,
    TuringGtx,
    Vega,
    Polaris,
    Rdna1,
    SmallDiscrete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Off,
    Auto,
    Experimental,
}

pub(crate) fn mode() -> Mode {
    match std::env::var("JAXE_LEGACY_GPU")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "0" | "off" | "false" => Mode::Off,
        "experimental" => Mode::Experimental,
        _ => Mode::Auto,
    }
}

fn model(name: &str, prefix: &str, allowed: &[&str]) -> bool {
    let Some((before, after)) = name.split_once(prefix) else {
        return false;
    };
    if before.ends_with(|c: char| c.is_ascii_alphanumeric()) {
        return false;
    }
    let token = after.split_ascii_whitespace().next().unwrap_or("");
    let number = token.trim_end_matches(char::is_alphabetic);
    allowed.contains(&number) && matches!(&token[number.len()..], "" | "TI" | "M" | "SUPER")
}

/// Require the physical DXGI adapter as well as the launcher's opt-in. A
/// software memory limit or the Classic Windows 4 GB reading is insufficient.
pub(crate) fn nvidia_4gb(vendor: u32, name: &str, discrete: bool, bytes: u64) -> bool {
    let n = name.trim_end_matches('\0').to_ascii_uppercase();
    vendor == 0x10de && discrete && (3584..4608).contains(&(bytes >> 20))
        && (model(&n, "GTX", &["1050", "1630", "1650"]) || model(&n, "RTX", &["3050"]))
}

#[test]
fn nvidia_4gb_excludes_spoofed_budgets_and_other_adapters() {
    for name in ["GTX 1050 Ti", "GTX 1630", "GTX 1650 SUPER", "RTX 3050 Ti Laptop GPU"] {
        assert!(nvidia_4gb(0x10de, name, true, 4095 << 20));
        for gb in [0, 3, 5, 6, 8, 16] {
            assert!(!nvidia_4gb(0x10de, name, true, gb << 30));
        }
        assert!(!nvidia_4gb(0x1002, name, true, 4 << 30));
        assert!(!nvidia_4gb(0x10de, name, false, 4 << 30));
    }
    assert!(!nvidia_4gb(0x10de, "RTX 30500", true, 4 << 30));
}

pub(crate) fn card(vendor: u32, name: &str) -> Option<Card> {
    let n = name.trim_end_matches('\0').to_ascii_uppercase();
    match vendor {
        0x10de if model(&n, "GTX", &["1050", "1060", "1070", "1080"]) => Some(Card::Pascal),
        0x10de if model(&n, "GTX", &["1630", "1650", "1660"]) => Some(Card::TuringGtx),
        0x1002 if model(&n, "VEGA", &["56", "64"]) => Some(Card::Vega),
        0x10de if model(&n, "RTX", &["2060", "3050"]) => Some(Card::SmallDiscrete),
        _ => None,
    }
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
struct Tuning {
    stream: bool,
    batch: bool,
}
static TUNING: OnceLock<Tuning> = OnceLock::new();

fn tuning(
    card: Option<Card>,
    discrete: bool,
    bytes: u64,
    uploads: Option<bool>,
    batch: bool,
    memory: bool,
) -> Tuning {
    if !discrete || card.is_none() || bytes == 0 {
        return Tuning::default();
    }
    let small = bytes <= 8 << 30;
    Tuning {
        stream: small && memory,
        // A disabled upload setting on a capable card is not missing hardware.
        batch: batch && uploads == Some(false) && (small || card != Some(Card::SmallDiscrete)),
    }
}

pub(crate) fn init(
    device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    card: Option<Card>,
    discrete: bool,
    bytes: u64,
) {
    if card.is_none() || !discrete {
        return;
    }
    let uploads = crate::rebar::upload_support(device);
    let batch = std::env::var("JAXE_STAGED_UPLOAD_BATCH").map_or(true, |v| v == "1")
        && std::env::var("JAXE_GPU_UPLOAD").as_deref() != Ok("0");
    let policy = tuning(
        card,
        discrete,
        bytes,
        uploads,
        batch,
        crate::cardmem::auto::enabled(),
    );
    tracing::info!(
        ?card,
        ?uploads,
        ?policy,
        "experimental GPU memory and transfer policy"
    );
    let _ = TUNING.set(policy);
}

pub(crate) fn stream() -> bool {
    TUNING.get().is_some_and(|t| t.stream)
}

pub(crate) fn batch() -> bool {
    TUNING.get().is_some_and(|t| t.batch)
}

#[cfg(test)]
pub(crate) fn simulate_small_card() {
    // Test-only policy injection after device creation. No release switch can
    // spoof an upload heap query or bypass a driver's capability checks.
    TUNING
        .set(tuning(
            Some(Card::Pascal),
            true,
            6 << 30,
            Some(false),
            true,
            true,
        ))
        .unwrap();
}

#[test]
fn legacy_models_require_matching_vendor_and_a_complete_model() {
    for name in [
        "GTX 1050 Ti",
        "GeForce GTX1060",
        "GTX 1070M",
        "NVIDIA GeForce GTX 1080Ti",
    ] {
        assert_eq!(card(0x10de, name), Some(Card::Pascal));
        assert_eq!(card(0x1002, name), None);
    }
    assert_eq!(card(0x10de, "GTX 1660 SUPER"), Some(Card::TuringGtx));
    assert_eq!(card(0x1002, "AMD Radeon RX Vega 56"), Some(Card::Vega));
    assert_eq!(card(0x1002, "Radeon RX Vega 64"), Some(Card::Vega));
    assert_eq!(
        card(0x10de, "NVIDIA GeForce RTX 3050 Laptop GPU"),
        Some(Card::SmallDiscrete)
    );
    for name in [
        "RTX 5090",
        "GTX 10800",
        "GTX 980",
        "RTX 3060",
        "AGTX 1060",
        "Radeon RX 9070 XT",
        "Vega 8",
    ] {
        assert_eq!(card(0x10de, name), None);
        assert_eq!(card(0x1002, name), None);
    }
}

#[test]
fn legacy_transfers_require_confirmed_missing_upload_heaps() {
    let gpu = Some(Card::Pascal);
    let policy = |gpu, gb: u64, uploads| tuning(gpu, true, gb << 30, uploads, true, true);
    for uploads in [Some(true), None] {
        assert!(!policy(gpu, 6u64, uploads).batch);
    }
    assert!(policy(gpu, 11, Some(false)).batch);
    assert!(!policy(gpu, 11, Some(false)).stream);
    assert!(policy(Some(Card::SmallDiscrete), 8, Some(true)).stream);
    assert_eq!(policy(None, 4, Some(false)), Tuning::default());
    assert_eq!(
        tuning(gpu, false, 4 << 30, Some(false), true, true),
        Tuning::default()
    );
    assert_eq!(
        tuning(gpu, true, 6 << 30, Some(false), false, false),
        Tuning::default()
    );
}
