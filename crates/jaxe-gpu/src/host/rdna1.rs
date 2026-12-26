//! RX 5000 selection is independent of the command list barrier model.
//! Probe only here. Publish the chosen device's mode once, before queue and shader setup.
use super::*;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Profile {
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

pub(super) fn probe(
    device: &ID3D12Device,
    desc: &DXGI_ADAPTER_DESC1,
    name: &str,
) -> Option<Profile> {
    if !matches_card(desc.VendorId, desc.DeviceId, name) {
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
        if !eligible(mesh, sm66, enabled("JAXE_RDNA1_AUTO")) {
            return None;
        }
        let bary = device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS3,
                (&raw mut o3).cast(),
                size_of_val(&o3) as u32,
            )
            .is_ok()
            && o3.BarycentricsSupported.as_bool();
        let rt = device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS5,
                (&raw mut o5).cast(),
                size_of_val(&o5) as u32,
            )
            .is_ok()
            && o5.RaytracingTier.0 >= D3D12_RAYTRACING_TIER_1_1.0;
        Some(Profile {
            vram_mb: (desc.DedicatedVideoMemory >> 20) as u64,
            bary,
            rt,
        })
    }
}

impl Profile {
    pub(super) fn apply(self, legacy: bool) {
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
