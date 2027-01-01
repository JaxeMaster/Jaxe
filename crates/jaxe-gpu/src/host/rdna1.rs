//! Mesh emulation and command list barrier support are independent.
//! Probe only here. Publish the chosen device's mode once, before queue and shader setup.
use super::*;

use crate::legacy_gpu::{Card, Mode};

#[derive(Clone, Copy, Debug)]
pub(super) struct Profile {
    pub card: Card,
    pub wave64_only: bool,
    pub vram_mb: u64,
    pub bary: bool,
    pub rt: bool,
}

fn enabled(name: &str) -> bool {
    !std::env::var(name).is_ok_and(|s| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    })
}

fn matches_card(vendor: u32, device: u32, name: &str) -> bool {
    if vendor != 0x1002 {
        return false;
    }
    // Navi 10, 14 and 12, including mobile and OEM adapter names.
    if matches!(device, 0x7310..=0x731f | 0x7340..=0x734f | 0x7360..=0x736f) {
        return true;
    }
    let upper = name.to_ascii_uppercase();
    let Some((_, rest)) = upper.split_once("RX") else {
        return false;
    };
    let token = rest
        .split_ascii_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches('\0');
    let digits = token
        .strip_suffix("XT")
        .or_else(|| token.strip_suffix('M'))
        .unwrap_or(token);
    matches!(digits, "5300" | "5500" | "5600" | "5700")
}

fn eligible(mesh: Option<bool>, sm66: bool, auto: bool) -> bool {
    auto && sm66 && mesh == Some(false)
}

fn candidate(vendor: u32, device: u32, name: &str, mode: Mode) -> Option<Card> {
    if matches_card(vendor, device, name) {
        return enabled("JAXE_RDNA1_AUTO").then_some(Card::Rdna1);
    }
    if mode == Mode::Off {
        return None;
    }
    if mode == Mode::Experimental && polaris(vendor, name) && enabled("JAXE_POLARIS_AUTO") {
        return Some(Card::Polaris);
    }
    match crate::legacy_gpu::card(vendor, name)? {
        card @ (Card::Pascal | Card::Vega) => Some(card),
        Card::TuringGtx if mode == Mode::Experimental => Some(Card::TuringGtx),
        _ => None,
    }
}

fn choose(
    card: Card,
    sm66: bool,
    mesh: Option<bool>,
    bary: Option<bool>,
    rt: Option<bool>,
    waves: Option<(u32, u32)>,
    vram_mb: u64,
) -> Option<Profile> {
    let gcn = matches!(card, Card::Polaris | Card::Vega);
    if card == Card::TuringGtx {
        // Keep Turing's native mesh and barycentric support. Only replace
        // unsupported inline ray queries on a confirmed non-DXR device.
        if !sm66 || mesh != Some(true) || bary != Some(true) || rt != Some(false) {
            return None;
        }
    } else if card == Card::SmallDiscrete || !eligible(mesh, sm66, true) {
        return None;
    }
    if gcn && waves != Some((64, 64)) {
        return None;
    }
    if card != Card::Rdna1 && (bary.is_none() || rt.is_none()) {
        return None;
    }
    Some(Profile {
        card,
        wave64_only: gcn,
        vram_mb,
        bary: bary == Some(true),
        rt: rt == Some(true),
    })
}

pub(super) fn probe(
    device: &ID3D12Device,
    desc: &DXGI_ADAPTER_DESC1,
    name: &str,
) -> Option<Profile> {
    let card = candidate(
        desc.VendorId,
        desc.DeviceId,
        name,
        crate::legacy_gpu::mode(),
    )?;
    if card != Card::Rdna1 && !discrete_device(device) {
        return None;
    }
    let luid = unsafe { device.GetAdapterLuid() };
    if (luid.LowPart, luid.HighPart) != (desc.AdapterLuid.LowPart, desc.AdapterLuid.HighPart) {
        return None;
    }
    let mut model = D3D12_FEATURE_DATA_SHADER_MODEL {
        HighestShaderModel: D3D_SHADER_MODEL_6_6,
    };
    let mut o7 = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
    let mut o3 = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
    let mut o5 = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    // Each feature and structure must match. A failed mesh or model query cannot opt a GPU in.
    unsafe {
        let mesh = device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS7,
                (&raw mut o7).cast(),
                size_of_val(&o7) as u32,
            )
            .ok()
            .map(|_| o7.MeshShaderTier != D3D12_MESH_SHADER_TIER_NOT_SUPPORTED);
        let sm66 = device
            .CheckFeatureSupport(
                D3D12_FEATURE_SHADER_MODEL,
                (&raw mut model).cast(),
                size_of_val(&model) as u32,
            )
            .is_ok()
            && model.HighestShaderModel.0 >= D3D_SHADER_MODEL_6_6.0;
        let mut o1 = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        let waves = if matches!(card, Card::Vega | Card::Polaris) {
            device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS1,
                    (&raw mut o1).cast(),
                    size_of_val(&o1) as u32,
                )
                .ok()
                .map(|_| (o1.WaveLaneCountMin, o1.WaveLaneCountMax))
        } else {
            None
        };
        let bary = device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS3,
                (&raw mut o3).cast(),
                size_of_val(&o3) as u32,
            )
            .ok()
            .map(|_| o3.BarycentricsSupported.as_bool());
        let rt = device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS5,
                (&raw mut o5).cast(),
                size_of_val(&o5) as u32,
            )
            .ok()
            .map(|_| o5.RaytracingTier.0 >= D3D12_RAYTRACING_TIER_1_1.0);
        choose(
            card,
            sm66,
            mesh,
            bary,
            rt,
            waves,
            (desc.DedicatedVideoMemory >> 20) as u64,
        )
    }
}

impl Profile {
    pub(super) fn mesh(self) -> bool {
        self.card != Card::TuringGtx
    }

    pub(super) fn apply(self, legacy: bool) {
        if self.card != Card::Rdna1 {
            let rt = !legacy
                && self.rt
                && !crate::frame_work::ray_setting().is_some_and(|v| v.trim().eq_ignore_ascii_case("off"));
            jaxe_shader::emit::set_legacy_gpu(self.mesh(), self.bary, self.wave64_only, rt);
            if self.mesh() {
                crate::mesh_emu::set_legacy(self.vram_mb);
            }
            tracing::info!(card = ?self.card, legacy, mesh_emulation = self.mesh(),
                native_bary = self.bary, wave64_only = self.wave64_only, rt,
                vram_mb = self.vram_mb, "experimental GPU compatibility");
            return;
        }
        let guard = enabled("JAXE_RDNA1_PIXEL_GUARD");
        let exact = !self.bary && enabled("JAXE_RDNA1_BARY");
        let rt = !legacy && self.rt;
        jaxe_shader::emit::set_rdna1(self.bary, exact, guard, rt);
        crate::mesh_emu::set_rdna1(self.vram_mb, enabled("JAXE_RDNA1_FAST_MESH"));
        tracing::info!(
            legacy,
            native_bary = self.bary,
            exact,
            guard,
            rt,
            vram_mb = self.vram_mb,
            "RX 5000 RDNA1 mesh emulation enabled"
        );
    }
}

#[cfg(test)]
pub(crate) fn simulate(card: Card, native_bary: bool, legacy: bool) {
    let gcn = matches!(card, Card::Vega | Card::Polaris);
    choose(
        card,
        true,
        Some(card == Card::TuringGtx),
        Some(native_bary),
        Some(false),
        Some(if gcn { (64, 64) } else { (32, 32) }),
        4096,
    )
    .unwrap()
    .apply(legacy);
    jaxe_shader::emit::set_host_max_wave(if gcn { 64 } else { 32 });
    jaxe_shader::emit::set_host_amd(gcn);
}

#[test]
fn legacy_features_fail_closed_and_never_redirect_native_mesh() {
    let pick = |card, sm, mesh, bary, rt, waves| choose(card, sm, mesh, bary, rt, waves, 6144);
    let no = Some(false);
    let yes = Some(true);
    let wave64 = Some((64, 64));
    let p = pick(Card::Pascal, true, no, no, no, None).unwrap();
    assert!(p.mesh() && !p.bary && !p.rt && !p.wave64_only);
    assert!(pick(Card::Pascal, true, no, yes, no, None).unwrap().bary);
    for (sm, mesh, bary, rt) in [
        (false, no, no, no),
        (true, None, no, no),
        (true, yes, no, no),
        (true, no, None, no),
        (true, no, no, None),
    ] {
        assert!(pick(Card::Pascal, sm, mesh, bary, rt, None).is_none());
    }
    for gcn in [Card::Vega, Card::Polaris] {
        assert!(pick(gcn, true, no, no, no, wave64).unwrap().wave64_only);
        assert!(pick(gcn, true, no, no, no, Some((32, 64))).is_none());
        assert!(pick(gcn, true, no, no, no, None).is_none());
    }
    let gtx = pick(Card::TuringGtx, true, yes, yes, no, None).unwrap();
    assert!(!gtx.mesh() && gtx.bary && !gtx.rt);
    assert!(pick(Card::TuringGtx, true, yes, yes, yes, None).is_none());
    assert!(pick(Card::TuringGtx, true, no, no, no, None).is_none());
    assert_eq!(candidate(0x10de, 0, "GTX 1060", Mode::Off), None);
    assert_eq!(
        candidate(0x10de, 0, "GTX 1060", Mode::Auto),
        Some(Card::Pascal)
    );
    assert_eq!(candidate(0x10de, 0, "GTX 1660", Mode::Auto), None);
    assert_eq!(
        candidate(0x10de, 0, "GTX 1660", Mode::Experimental),
        Some(Card::TuringGtx)
    );
    for name in ["RX 9070 XT", "RX 6700 XT", "Vega 8"] {
        assert!(candidate(0x1002, 0, name, Mode::Experimental).is_none());
    }
}

#[test]
fn rx5000_requires_amd_sm66_and_confirmed_missing_mesh() {
    for name in ["RX 5300M", "RX5500XT", "Radeon RX 5600 XT", "RX 5700"] {
        assert!(matches_card(0x1002, 0, name));
        assert!(!matches_card(0x10de, 0x731f, name));
    }
    for id in [0x731f, 0x7340, 0x7360] {
        assert!(matches_card(0x1002, id, "Radeon"));
    }
    for name in [
        "RX 570",
        "RX 580",
        "RX 57000",
        "RX 6700 XT",
        "RX 7900",
        "RX 9070 XT",
    ] {
        assert!(!matches_card(0x1002, 0, name));
    }
    assert!(eligible(Some(false), true, true));
    assert!(!eligible(Some(false), false, true));
    assert!(!eligible(Some(true), true, true));
    assert!(!eligible(None, true, true));
    assert!(!eligible(Some(false), true, false));
}
