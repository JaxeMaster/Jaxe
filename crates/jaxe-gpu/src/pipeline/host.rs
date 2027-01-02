//! Host pipelines for title pipelines (decision 0007, step 3): the
//! title's graphics state with the translated shaders, under a root
//! signature of our own that the translated shaders' bindings define
//! (`jaxe_shader::emit`): per stage one block of root constants for the
//! user data, root views for the title's root views, static samplers for
//! the immediate samplers, and directly indexed heaps.

pub(crate) mod ret_b;
pub(crate) mod waxman;

#[cfg(test)]
mod depth_tests;
#[cfg(test)]
mod fog_tests;
#[cfg(test)]
mod rdna1_tests;
#[cfg(test)]
mod road_tests;

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use crate::barriers::MeshOrder;
use jaxe_shader::emit::{ROOT_CBV_SPACE, SAMPLER_SPACE, USER_DATA_SPACE};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::PCSTR;

use super::{Shader, Translated};
use crate::host::host;

/// A stream's graphics state, owned (the title's stream lives only for the
/// creation call). Subobjects the stream leaves out keep D3D12's defaults.
pub(crate) struct GraphicsState {
    blend: D3D12_BLEND_DESC,
    sample_mask: u32,
    rasterizer: D3D12_RASTERIZER_DESC,
    depth: D3D12_DEPTH_STENCIL_DESC,
    depth_bounds: bool,
    /// Input elements, their names pointing into `names`.
    inputs: Vec<D3D12_INPUT_ELEMENT_DESC>,
    names: Vec<CString>,
    strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE,
    pub(crate) topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE,
    pub(crate) targets: D3D12_RT_FORMAT_ARRAY,
    depth_format: DXGI_FORMAT,
    // Preserve the original precision even when the host format is D24.
    promoted_depth: bool,
    samples: DXGI_SAMPLE_DESC,
}

impl Default for GraphicsState {
    fn default() -> Self {
        let target = D3D12_RENDER_TARGET_BLEND_DESC {
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ZERO,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let keep = D3D12_DEPTH_STENCILOP_DESC {
            StencilFailOp: D3D12_STENCIL_OP_KEEP,
            StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
            StencilPassOp: D3D12_STENCIL_OP_KEEP,
            StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        };
        GraphicsState {
            blend: D3D12_BLEND_DESC {
                RenderTarget: [target; 8],
                ..Default::default()
            },
            sample_mask: u32::MAX,
            rasterizer: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_BACK,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            depth: D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                DepthFunc: D3D12_COMPARISON_FUNC_LESS,
                StencilReadMask: 0xff,
                StencilWriteMask: 0xff,
                FrontFace: keep,
                BackFace: keep,
                ..Default::default()
            },
            depth_bounds: false,
            inputs: Vec::new(),
            names: Vec::new(),
            strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED,
            topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE_UNDEFINED,
            targets: D3D12_RT_FORMAT_ARRAY::default(),
            depth_format: DXGI_FORMAT_UNKNOWN,
            promoted_depth: false,
            samples: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
        }
    }
}

/// Integer render target formats: D3D12 cannot blend into them.
fn integer_format(f: DXGI_FORMAT) -> bool {
    matches!(
        f,
        DXGI_FORMAT_R32G32B32A32_UINT
            | DXGI_FORMAT_R32G32B32A32_SINT
            | DXGI_FORMAT_R32G32B32_UINT
            | DXGI_FORMAT_R32G32B32_SINT
            | DXGI_FORMAT_R16G16B16A16_UINT
            | DXGI_FORMAT_R16G16B16A16_SINT
            | DXGI_FORMAT_R32G32_UINT
            | DXGI_FORMAT_R32G32_SINT
            | DXGI_FORMAT_R10G10B10A2_UINT
            | DXGI_FORMAT_R8G8B8A8_UINT
            | DXGI_FORMAT_R8G8B8A8_SINT
            | DXGI_FORMAT_R16G16_UINT
            | DXGI_FORMAT_R16G16_SINT
            | DXGI_FORMAT_R32_UINT
            | DXGI_FORMAT_R32_SINT
            | DXGI_FORMAT_R8G8_UINT
            | DXGI_FORMAT_R8G8_SINT
            | DXGI_FORMAT_R16_UINT
            | DXGI_FORMAT_R16_SINT
            | DXGI_FORMAT_R8_UINT
            | DXGI_FORMAT_R8_SINT
    )
}

/// The title's blend state as the host takes it: blending off on integer
/// render targets. The console ignores blending there, and titles leave it
/// on (the world sets it on an `R8_UINT` target), but D3D12 does not allow
/// it: vkd3d-proton refuses such a pipeline with `E_INVALIDARG` ("using
/// integer format is not supported"), and its draws are lost. With one
/// description for every target, each target gets its own copy so the
/// others keep theirs.
fn host_blend(blend: &D3D12_BLEND_DESC, targets: &D3D12_RT_FORMAT_ARRAY) -> D3D12_BLEND_DESC {
    let count = (targets.NumRenderTargets as usize).min(8);
    let per_target = blend.IndependentBlendEnable.as_bool();
    let blends = |i: usize| {
        blend.RenderTarget[if per_target { i } else { 0 }]
            .BlendEnable
            .as_bool()
    };
    let unsupported = |i: usize| {
        let format = targets.RTFormats[i];
        if integer_format(format) {
            return true;
        }
        if !jaxe_shader::emit::emulate_mesh() {
            return false;
        }
        let Some(host) = host() else { return false };
        let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
            Format: format,
            ..Default::default()
        };
        // SAFETY: the format query fills this exact structure.
        unsafe {
            host.device
                .CheckFeatureSupport(
                    D3D12_FEATURE_FORMAT_SUPPORT,
                    (&raw mut support).cast(),
                    size_of_val(&support) as u32,
                )
                .is_ok()
                && !support.Support1.contains(D3D12_FORMAT_SUPPORT1_BLENDABLE)
        }
    };
    if !(0..count).any(|i| blends(i) && unsupported(i)) {
        return *blend;
    }
    let mut host = *blend;
    if !per_target {
        host.IndependentBlendEnable = true.into();
        host.RenderTarget = [blend.RenderTarget[0]; 8];
    }
    for i in 0..count {
        if unsupported(i) {
            host.RenderTarget[i].BlendEnable = false.into();
        }
    }
    host
}

fn rdna4_pair(mesh: &str, pixel: &str, replaced: bool, legacy: bool) -> bool {
    !legacy && !replaced && mesh == "7036663534e997a7" && pixel == "e0a6962789823b4c"
}

#[test]
fn rdna4_orders_only_the_unmodified_reported_direct_pair() {
    let (mesh, pixel) = ("7036663534e997a7", "e0a6962789823b4c");
    assert!(rdna4_pair(mesh, pixel, false, false));
    assert!(!rdna4_pair(mesh, pixel, false, true));
    assert!(!rdna4_pair(mesh, pixel, true, false));
    assert!(!rdna4_pair(mesh, "other", false, false));
    assert!(!rdna4_pair("other", pixel, false, false));
}

// The host and the environment are fixed for the lifetime of the pipeline cache.
static MESH_TRIALS: std::sync::OnceLock<MeshTrials> = std::sync::OnceLock::new();

struct MeshTrials {
    cables: MeshOrder,
    reported: bool,
    shop: bool,
}

impl MeshTrials {
    fn for_adapter(ids: Option<(u32, u32)>, name: &str, legacy: bool, vkd3d: bool) -> Self {
        let native = match ids {
            Some((0x1002, device)) if !legacy && !vkd3d => Some((device, name)),
            _ => None,
        };
        Self::new(
            &std::env::var("JAXE_CABLE_BARRIER").unwrap_or_default(),
            &std::env::var("JAXE_MESH_BARRIER").unwrap_or_default(),
            &std::env::var("JAXE_RDNA3_SHOP_BARRIER").unwrap_or_default(),
            native,
        )
    }

    fn new(cables: &str, indirect: &str, shop: &str, native: Option<(u32, &str)>) -> Self {
        // The GRE shares a PCI id with the XT and XTX, but only the latter
        // two support the launcher's indirect and full cable profile.
        let (device, name) = native.unwrap_or_default();
        let model = name.split_ascii_whitespace().collect::<String>().to_ascii_uppercase();
        let profile = model.ends_with("RX7900XT") || model.ends_with("RX7900XTX");
        let cables = match cables {
            "1" => MeshOrder::Cable,
            _ if profile && cables.trim() == "full" => MeshOrder::Full,
            _ if profile && cables.trim() == "full8" => MeshOrder::Full8,
            _ => MeshOrder::Off,
        };
        let reported = profile && indirect.trim() == "reported";
        // The direct draw suspected in #258 has a separate hardware scope.
        let shop = matches!(shop.trim().to_ascii_lowercase().as_str(), "" | "auto" | "1")
            && match device {
                0x744c => profile || model.ends_with("RX7900GRE"),
                0x7480 => model.ends_with("RX7600") || model.ends_with("RX7600XT"),
                _ => false,
            };
        Self { cables, reported, shop }
    }

    // Decide the raster state and ordering together before naming the PSO.
    // Reusing a cached blob must not lose the barrier on a full cable draw.
    fn apply(
        &self,
        raster: &mut D3D12_RASTERIZER_DESC,
        mesh: &str,
        pixel: &str,
        replaced: bool,
        lod_fix: bool,
    ) -> MeshOrder {
        if mesh == "38ad582f523fd7cf" && pixel == "d42a2d8a9d2c954a" {
            if lod_fix && !replaced {
                if matches!(self.cables, MeshOrder::Full | MeshOrder::Full8) {
                    return self.cables;
                }
                // VIctoryBogdy #303. Keep the cable fade in the RDNA3 modes.
                raster.ConservativeRaster = D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF;
            }
            // Preserve the original explicit 1 switch even outside RDNA3.
            if self.cables == MeshOrder::Cable {
                return MeshOrder::Cable;
            }
        } else if self.shop && !replaced
            && mesh == "04b9be3756e8f41c" && pixel == "1af4a50c7fb40c97"
        {
            // The same wrapped pixel shader name also occurs on b37565055f2f7d3b.
            return MeshOrder::ShopDirect;
        } else if self.reported && !replaced
            && let Some(pair) = crate::indirect::ReportedPair::find(mesh, pixel)
        {
            return MeshOrder::Reported(pair);
        }
        MeshOrder::Off
    }
}

#[test]
fn gre_orders_the_reported_shop_pair_without_the_xt_profile() {
    let mut raster = GraphicsState::default().rasterizer;
    let gre = Some((0x744c, "AMD Radeon RX 7900 GRE"));
    let trials = MeshTrials::new("", "", "", gre);
    let order = trials.apply(&mut raster, "04b9be3756e8f41c", "1af4a50c7fb40c97", false, false);
    assert_eq!(order, MeshOrder::ShopDirect);
    let trials = MeshTrials::new("full8", "reported", "auto", gre);
    assert!(trials.shop && !trials.reported);
    assert_eq!(trials.cables, MeshOrder::Off);
}

#[test]
fn shop_barrier_requires_original_pair_and_selected_native_adapter() {
    let (mesh, pixel) = ("04b9be3756e8f41c", "1af4a50c7fb40c97");
    for (device, name) in [
        (0x744c, "RX 7900 XT"),
        (0x744c, "AMD Radeon RX7900XTX"),
        (0x744c, "radeon rx 7900 gre"),
        (0x7480, "AMD Radeon RX 7600"),
        (0x7480, "Radeon RX7600 XT"),
    ] {
        let native = Some((device, name));
        let mut raster = GraphicsState::default().rasterizer;
        for setting in ["", " auto ", "1"] {
            let trials = MeshTrials::new("full8", "reported", setting, native);
            assert_eq!(trials.apply(&mut raster, mesh, pixel, false, true), MeshOrder::ShopDirect);
            for (ms, ps, replaced) in [
                (mesh, pixel, true),
                (mesh, "b37565055f2f7d3b", false),
                ("ba8d52f4ea1a1bac", pixel, false),
            ] {
                assert_eq!(trials.apply(&mut raster, ms, ps, replaced, true), MeshOrder::Off);
            }
        }
        for setting in ["0", "off", "false", "unknown"] {
            let trials = MeshTrials::new("", "", setting, native);
            assert_eq!(trials.apply(&mut raster, mesh, pixel, false, false), MeshOrder::Off);
        }
    }
    let gre = "RX 7900 GRE";
    for adapter in [
        None, Some((0x7550, gre)), Some((0x744c, "Radeon PRO W7900")),
        Some((0x7480, "RX 7600M XT")), Some((0x7480, "RX 7600 XT OC")),
        Some((0x73bf, "RX 6800 XT")), Some((0x7550, "RX 9070 XT")),
    ] {
        assert!(!MeshTrials::new("", "", "1", adapter).shop);
    }
    for (vendor, legacy, vkd3d) in [(0x10de, false, false), (0x1002, true, false), (0x1002, false, true)] {
        assert!(!MeshTrials::for_adapter(Some((vendor, 0x744c)), gre, legacy, vkd3d).shop);
    }
}

#[test]
fn full_cables_keep_the_original_conservative_raster() {
    let g = GraphicsState::default();
    let mut raster = g.rasterizer;
    raster.ConservativeRaster = D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON;
    let original = g.describe_raster(raster);
    let (mesh, pixel) = ("38ad582f523fd7cf", "d42a2d8a9d2c954a");
    for name in ["AMD Radeon RX 7900 XT", "Radeon RX7900XTX"] {
        for (setting, expected) in [("full", MeshOrder::Full), ("full8", MeshOrder::Full8)] {
            let trials = MeshTrials::new(setting, "reported", "", Some((0x744c, name)));
            assert_eq!(trials.apply(&mut raster, mesh, pixel, false, true), expected);
            assert_eq!(trials.apply(&mut raster, mesh, pixel, false, false), MeshOrder::Off);
            assert_eq!(trials.apply(&mut raster, mesh, pixel, true, true), MeshOrder::Off);
            assert_eq!(g.describe_raster(raster), original);
        }
    }
    for name in ["RX 7900 GRE", "RX 7900 XTXM", "RX 7800 XT", "RX 9070 XT", ""] {
        let trials = MeshTrials::new("full8", "reported", "", Some((0x744c, name)));
        assert_eq!(trials.cables, MeshOrder::Off);
        assert!(!trials.reported);
    }
    for setting in ["", "0", "1", "full", "full8", "full9"] {
        let trials = MeshTrials::new(setting, "reported", "", None);
        assert!(!trials.reported);
        let expected = if setting == "1" { MeshOrder::Cable } else { MeshOrder::Off };
        assert_eq!(trials.apply(&mut raster, mesh, pixel, false, true), expected);
        assert_eq!(g.describe_raster(raster), g.describe());
    }
}

#[test]
fn reported_mesh_ordering_is_independent_of_cables_and_lod() {
    let mut raster = GraphicsState::default().rasterizer;
    raster.ConservativeRaster = D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON;
    let (mesh, pixel) = ("4e12d1e7c112dfc2", "a5650efaef2741c6");
    for cables in ["", "1", "full", "full8"] {
        let trials = MeshTrials::new(cables, "reported", "", Some((0x744c, "RX 7900 XT")));
        for lod in [false, true] {
            let expected = MeshOrder::Reported(crate::indirect::ReportedPair::Waxman);
            assert_eq!(trials.apply(&mut raster, mesh, pixel, false, lod), expected);
            assert_eq!(trials.apply(&mut raster, mesh, pixel, true, lod), MeshOrder::Off);
            assert_eq!(trials.apply(&mut raster, mesh, "d42a2d8a9d2c954a", false, lod), MeshOrder::Off);
            assert_eq!(trials.apply(&mut raster, "38ad582f523fd7cf", pixel, false, lod), MeshOrder::Off);
        }
    }
    for setting in ["", "0", "1", "all"] {
        let trials = MeshTrials::new("full8", setting, "", Some((0x744c, "RX 7900 XT")));
        assert_eq!(trials.apply(&mut raster, mesh, pixel, false, true), MeshOrder::Off);
    }
    assert_eq!(raster.ConservativeRaster, D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON);
}

#[test]
fn cable_raster_preserves_other_materials_and_replacements() {
    let g = GraphicsState::default();
    let mut raster = g.rasterizer;
    raster.ConservativeRaster = D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON;
    let original = g.describe_raster(raster);
    let (mesh, pixel) = ("38ad582f523fd7cf", "d42a2d8a9d2c954a");
    let trials = MeshTrials::new("", "", "", None);
    trials.apply(&mut raster, mesh, "other", false, true);
    trials.apply(&mut raster, "other", pixel, false, true);
    trials.apply(&mut raster, mesh, pixel, true, true);
    assert_eq!(g.describe_raster(raster), original);
    trials.apply(&mut raster, mesh, pixel, false, true);
    assert_ne!(g.describe_raster(raster), original);
    assert_eq!(g.describe_raster(raster), g.describe());
}

impl GraphicsState {
    /// Takes in one subobject of a stream: its type, then its data at +4
    /// (+8 for those holding pointers). Whether it took anything from it.
    ///
    /// # Safety
    /// `at` points at a whole subobject of type `kind`.
    pub(crate) unsafe fn read(&mut self, kind: u32, at: *const u8) -> bool {
        // SAFETY: the caller passes a whole subobject.
        unsafe {
            let data = at.add(4);
            match kind {
                8 => self.blend = data.cast::<D3D12_BLEND_DESC>().read_unaligned(),
                9 => self.sample_mask = data.cast::<u32>().read_unaligned(),
                10 => self.rasterizer = data.cast::<D3D12_RASTERIZER_DESC>().read_unaligned(),
                11 => {
                    self.depth = data.cast::<D3D12_DEPTH_STENCIL_DESC>().read_unaligned();
                    self.depth_bounds = false;
                }
                21 => {
                    let d = data.cast::<D3D12_DEPTH_STENCIL_DESC1>().read_unaligned();
                    self.depth_bounds = d.DepthBoundsTestEnable.as_bool();
                    self.depth = D3D12_DEPTH_STENCIL_DESC {
                        DepthEnable: d.DepthEnable,
                        DepthWriteMask: d.DepthWriteMask,
                        DepthFunc: d.DepthFunc,
                        StencilEnable: d.StencilEnable,
                        StencilReadMask: d.StencilReadMask,
                        StencilWriteMask: d.StencilWriteMask,
                        FrontFace: d.FrontFace,
                        BackFace: d.BackFace,
                    };
                }
                12 => {
                    let layout = at.add(8).cast::<D3D12_INPUT_LAYOUT_DESC>().read_unaligned();
                    if layout.pInputElementDescs.is_null() {
                        return false;
                    }
                    let elements = std::slice::from_raw_parts(
                        layout.pInputElementDescs,
                        layout.NumElements as usize,
                    );
                    self.names = elements
                        .iter()
                        .map(|e| CStr::from_ptr(e.SemanticName.0.cast()).to_owned())
                        .collect();
                    self.inputs = elements
                        .iter()
                        .zip(&self.names)
                        .map(|(e, name)| D3D12_INPUT_ELEMENT_DESC {
                            SemanticName: PCSTR(name.as_ptr().cast()),
                            Format: DXGI_FORMAT(
                                crate::resource::pc_format(e.Format.0 as u32) as i32
                            ),
                            ..*e
                        })
                        .collect();
                }
                13 => {
                    self.strip_cut =
                        D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(data.cast::<i32>().read_unaligned())
                }
                14 => {
                    self.topology =
                        D3D12_PRIMITIVE_TOPOLOGY_TYPE(data.cast::<i32>().read_unaligned())
                }
                15 => {
                    self.targets = data.cast::<D3D12_RT_FORMAT_ARRAY>().read_unaligned();
                    for f in &mut self.targets.RTFormats {
                        f.0 = crate::resource::target_format(crate::resource::pc_format(f.0 as u32))
                            as i32;
                    }
                }
                16 => {
                    let f = data.cast::<u32>().read_unaligned();
                    self.depth_format = DXGI_FORMAT(crate::resource::pc_format(f) as i32);
                    self.promoted_depth = f == 118;
                }
                17 => self.samples = data.cast::<DXGI_SAMPLE_DESC>().read_unaligned(),
                _ => return false,
            }
        }
        true
    }

    /// Beer and LARP More Better identified the shadow bias mismatch.
    /// One 16-bit UNORM step spans about 256 steps on the 24-bit host.
    /// Keep the original descriptor intact across stream order and PSO retries.
    fn raster_for_host(&self) -> D3D12_RASTERIZER_DESC {
        let mut raster = self.rasterizer;
        if self.promoted_depth && raster.DepthBias != 0 {
            static ENABLED: LazyLock<bool> = LazyLock::new(|| {
                std::env::var("JAXE_D16_BIAS").is_ok_and(|v| v.trim() == "1")
            });
            if *ENABLED {
                raster.DepthBias = raster.DepthBias.saturating_mul(1 << (24 - 16));
            }
        }
        raster
    }

    /// Only migrate biased shadows in the depth formats checked against static rendering
    /// (ported from a fork of this layer, GPL-3.0-or-later). The common zero-bias path keeps its existing cache entry.
    fn host_raster(&self, dynamic_bias: bool) -> (D3D12_RASTERIZER_DESC, Option<[f32; 3]>) {
        let r = self.raster_for_host();
        let bias = [r.DepthBias as f32, r.DepthBiasClamp, r.SlopeScaledDepthBias];
        if dynamic_bias
            && matches!(
                self.depth_format,
                DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_D32_FLOAT_S8X24_UINT
            )
            && r.DepthBias.unsigned_abs() <= 1 << 24
            && bias.iter().all(|v| v.is_finite())
            && bias != [0.0; 3]
        {
            (
                D3D12_RASTERIZER_DESC {
                    DepthBias: 0,
                    DepthBiasClamp: 0.0,
                    SlopeScaledDepthBias: 0.0,
                    ..r
                },
                Some(bias),
            )
        } else {
            (r, None)
        }
    }

    /// Everything the state holds, as text: part of a pipeline's name in
    /// its blob on disk and of the key a title pipeline has across runs.
    pub(crate) fn describe(&self) -> String {
        self.describe_raster(self.raster_for_host())
    }

    fn describe_raster(&self, raster: D3D12_RASTERIZER_DESC) -> String {
        let inputs: Vec<String> = self
            .inputs
            .iter()
            .zip(&self.names)
            .map(|(e, name)| {
                format!(
                    "{name:?} {} {} {} {} {} {}",
                    e.SemanticIndex,
                    e.Format.0,
                    e.InputSlot,
                    e.AlignedByteOffset,
                    e.InputSlotClass.0,
                    e.InstanceDataStepRate
                )
            })
            .collect();
        let bounds = if self.depth_bounds {
            " depth-bounds"
        } else {
            ""
        };
        format!(
            "{:?} {} {:?} {:?}{bounds} {inputs:?} {} {} {:?} {} {:?}",
            self.blend,
            self.sample_mask,
            raster,
            self.depth,
            self.strip_cut.0,
            self.topology.0,
            self.targets,
            self.depth_format.0,
            self.samples
        )
    }

    /// The targets it draws to, as text: their formats and the depth
    /// format (`make::listed`'s choice of quad mask variants).
    pub(crate) fn target_set(&self) -> String {
        format!("{:?} {}", self.targets, self.depth_format.0)
    }

    fn depth1(&self) -> D3D12_DEPTH_STENCIL_DESC1 {
        let d = &self.depth;
        D3D12_DEPTH_STENCIL_DESC1 {
            DepthEnable: d.DepthEnable,
            DepthWriteMask: d.DepthWriteMask,
            DepthFunc: d.DepthFunc,
            StencilEnable: d.StencilEnable,
            StencilReadMask: d.StencilReadMask,
            StencilWriteMask: d.StencilWriteMask,
            FrontFace: d.FrontFace,
            BackFace: d.BackFace,
            DepthBoundsTestEnable: self.depth_bounds.into(),
        }
    }

    /// The vertex buffer slots the input layout reads.
    fn slots(&self) -> u32 {
        self.inputs
            .iter()
            .fold(0, |m, e| m | 1 << e.InputSlot.min(31))
    }

    /// The input elements with their byte offsets worked out.
    fn elements(&self) -> Vec<Input> {
        let mut next = [0u32; 32];
        self.inputs
            .iter()
            .map(|e| {
                let slot = e.InputSlot.min(31) as usize;
                let format = e.Format.0 as u32;
                let offset = if e.AlignedByteOffset == D3D12_APPEND_ALIGNED_ELEMENT {
                    next[slot]
                } else {
                    e.AlignedByteOffset
                };
                let bytes = crate::resource::element(format).map_or(0, |(b, _)| b as u32);
                next[slot] = offset + bytes;
                Input {
                    slot: slot as u32,
                    offset,
                    format,
                    per_instance: e.InputSlotClass == D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                }
            })
            .collect()
    }
}

/// One input element: vertex buffer slot, byte offset, format.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Input {
    pub(crate) slot: u32,
    pub(crate) offset: u32,
    pub(crate) format: u32,
    pub(crate) per_instance: bool,
}

/// The console's own primitive topology types.
const RECTANGLES: i32 = 19;
const QUADS: i32 = 32;

/// One stage of a host pipeline and where its bindings go.
pub(crate) struct Stage {
    pub(crate) shader: Arc<Shader>,
    /// The root parameter of its user data, and its size in dwords.
    pub(crate) user_data: Option<(u32, u32)>,
    /// Root parameters of its root views: (title root parameter, ours).
    pub(crate) native_reads: Box<[crate::draw::native_roots::Read]>,
    pub(crate) root_cbvs: Vec<(u8, u32)>,
    pub(crate) root_srvs: Vec<(u8, u32)>,
    /// Root UAVs: one-view tables.
    pub(crate) root_uavs: Vec<(u8, u32)>,
    /// The program walks structures by the sites table
    /// (`jaxe_shader::emit::sites::listed`) and binds no host structure
    /// view: what `crate::rt::walks_bound` is told of at each bind.
    pub(crate) walks_listed: bool,
    /// Its replacement picks structures from the view heap
    /// (`crate::shader_replace::heap_structures`): each bind keeps what the
    /// heap's structure slots show (`crate::rt::heap_structures`).
    pub(crate) heap_structures: bool,
    /// The stage runs its program's quad mask variant (`Shader::quad_translated`).
    pub(crate) quad: bool,
    /// What a bind reads of the stage's program ([`Plan`]), shared across all
    /// host pipelines built from the same translated shader.
    pub(crate) plan: Arc<Plan>,
}

/// What a bind of a stage reads of its program alone, laid out once when
/// the host pipeline is made (`crate::draw`'s `bind` and `table_lists`).
pub(crate) struct Plan {
    /// It reads its view tables through lists (`t<SLOT_TABLES>`).
    pub(crate) lists: bool,
    /// It reads title memory by address (`t<SLOT_MEMORY>`); it traces a
    /// host structure (a structure view's root SRV).
    pub(crate) memory: bool,
    pub(crate) structures: bool,
    /// The root SRV slots whose raw view's early bytes the shader adds
    /// (`USER_VIEW_BIAS`), one bit per slot.
    pub(crate) biased: [u64; 4],
    /// The user-data entry that holds structure view k's title address:
    /// (root parameter, dword).
    pub(crate) structure_user: [Option<(u8, u32)>; jaxe_shader::emit::sites::RTAS_VIEWS as usize],
    /// The used-resource entries read through tables.
    pub(crate) table_used: Vec<jaxe_shader::UsedResource>,
    /// The tables whose user-data dword the stage reads or whose entries it
    /// names, by root parameter in order.
    pub(crate) tables: Vec<TablePlan>,
}

/// One table of a [`Plan`].
pub(crate) struct TablePlan {
    pub(crate) slot: u8,
    /// Its used-resource entries.
    pub(crate) used: Vec<jaxe_shader::UsedResource>,
    /// The kind the stage names entry k as (its first used-resource entry
    /// there), for k up to the highest entry it names.
    pub(crate) named: Vec<Option<jaxe_shader::ResourceType>>,
    /// The entries it names, a bit each (entry k: bit k % 64 of word
    /// k / 64): what a bind tests a list's owed entries against.
    pub(crate) named_bits: Vec<u64>,
    /// The views it picks by a root constant (`root_indexed_views`).
    pub(crate) indexed: Vec<jaxe_shader::resource::RootIndexedView>,
    /// Entries needing an unsigned view, in order, and their table dwords.
    pub(crate) halves: Vec<u32>,
    pub(crate) half_dwords: Vec<u32>,
    /// Only this dword needs R32_UINT. All other twins remain 16-bit.
    pub(crate) fog_dword: Option<u32>,
    /// The entries whose dword the shader takes as a view's slot alone
    /// (`slot_views`), as bits (entry k is bit k % 64 of word k / 64);
    /// `every_slot`: every entry of the table. At the others a buffer
    /// view's bytes may be named by their place.
    pub(crate) slot_bits: Vec<u64>,
    pub(crate) every_slot: bool,
    /// The constant views in the table the shader reads (`constant_reads`):
    /// dword of the view, end of its reads at fixed offsets, reads at
    /// computed ones. Diagnostics builds.
    #[cfg(feature = "diagnostics")]
    pub(crate) constant_reads: Vec<(u32, u32, u32)>,
}

impl Translated {
    pub(super) fn binding_plan(&self, hash: &str) -> Arc<Plan> {
        self.binding_plan
            .get_or_init(|| {
                let mut plan = Plan::of(self);
                // A cache hit carries the same unsigned requests as a new
                // translation. Never change a replacement's descriptors.
                if !self.replaced
                    && !self.host.half_views.is_empty()
                    && self.host.stage == jaxe_shader::HwStage::Cs
                    && let Ok(id) = u64::from_str_radix(hash, 16)
                {
                    for table in &mut plan.tables {
                        table.fog_dword = table.used.iter().find_map(|u| {
                            (jaxe_shader::emit::fog_coordinate(id, u)
                                && table.half_dwords.contains(&u.table_offset_dwords))
                                .then_some(u.table_offset_dwords)
                        });
                    }
                }
                Arc::new(plan)
            })
            .clone()
    }
}

impl Plan {
    fn of(t: &Translated) -> Plan {
        use jaxe_shader::RootType;
        use jaxe_shader::emit::{SLOT_MEMORY, SLOT_TABLES, USER_VIEW_BIAS, sites};
        let host = &t.host;
        let mut biased = [0u64; 4];
        for u in host
            .user_data
            .iter()
            .filter(|u| u.root == RootType::Other(USER_VIEW_BIAS))
        {
            biased[usize::from(u.slot / 64)] |= 1 << (u.slot % 64);
        }
        let mut structure_user = [None; sites::RTAS_VIEWS as usize];
        for (k, user) in structure_user.iter_mut().enumerate() {
            *user = host
                .user_data
                .iter()
                .find(|u| u.root == RootType::Other(sites::USER_RTAS + k as u32))
                .map(|u| (u.slot, u.dword));
        }
        let table_used: Vec<_> = t
            .used
            .iter()
            .filter(|u| u.root == RootType::Table)
            .copied()
            .collect();
        let mut slots: Vec<u8> = host
            .user_data
            .iter()
            .filter(|u| u.root == RootType::Table)
            .map(|u| u.slot)
            .chain(table_used.iter().map(|u| u.slot))
            .collect();
        slots.sort_unstable();
        slots.dedup();
        let tables = slots
            .into_iter()
            .map(|slot| {
                let used: Vec<_> = table_used
                    .iter()
                    .filter(|u| u.slot == slot)
                    .copied()
                    .collect();
                let mut named = Vec::new();
                for u in &used {
                    let k = (u.table_offset_dwords / 8) as usize;
                    if named.len() <= k {
                        named.resize(k + 1, None);
                    }
                    named[k].get_or_insert(u.kind);
                }
                let mut named_bits = vec![0u64; named.len().div_ceil(64)];
                for (k, _) in named.iter().enumerate().filter(|(_, kind)| kind.is_some()) {
                    named_bits[k / 64] |= 1 << (k % 64);
                }
                let half_dwords: Vec<u32> = host
                    .half_views
                    .iter()
                    .filter(|h| h.0 == slot)
                    .map(|h| h.1)
                    .collect();
                let mut halves: Vec<u32> = half_dwords.iter().map(|d| d / 8).collect();
                halves.sort_unstable();
                halves.dedup();
                TablePlan {
                    slot,
                    used,
                    named,
                    named_bits,
                    indexed: host
                        .root_indexed_views
                        .iter()
                        .filter(|v| v.table_slot == slot)
                        .copied()
                        .collect(),
                    halves,
                    half_dwords,
                    fog_dword: None,
                    slot_bits: {
                        let mut bits = Vec::new();
                        for v in host
                            .slot_views
                            .iter()
                            .filter(|v| v.0 == slot && v.1 != jaxe_shader::emit::EVERY_ENTRY)
                        {
                            let at = v.1 as usize / 64;
                            if bits.len() <= at {
                                bits.resize(at + 1, 0u64);
                            }
                            bits[at] |= 1 << (v.1 % 64);
                        }
                        bits
                    },
                    every_slot: host
                        .slot_views
                        .contains(&(slot, jaxe_shader::emit::EVERY_ENTRY)),
                    #[cfg(feature = "diagnostics")]
                    constant_reads: host
                        .constant_reads
                        .iter()
                        .filter(|r| r.0 == slot)
                        .map(|&(_, dword, end, computed)| (dword, end, computed))
                        .collect(),
                }
            })
            .collect();
        Plan {
            lists: host.root_srvs.contains(&SLOT_TABLES),
            memory: host.root_srvs.contains(&SLOT_MEMORY),
            structures: host.root_srvs.iter().any(|&s| sites::is_rtas_slot(s)),
            biased,
            structure_user,
            table_used,
            tables,
        }
    }

    /// Whether the shader adds the early bytes of root SRV `slot`'s raw view.
    pub(crate) fn biased(&self, slot: u8) -> bool {
        self.biased[usize::from(slot / 64)] & 1 << (slot % 64) != 0
    }
}

impl Stage {
    fn prepare_reads(&mut self) {
        if crate::native_trials::options().roots {
            self.native_reads = crate::draw::native_roots::compile(
                &self.root_cbvs, &self.root_srvs, |s| self.plan.biased(s),
            );
        }
    }

    pub(crate) fn translated(&self) -> &Translated {
        if self.quad {
            self.shader.quad_translated()
        } else {
            self.shader.translated()
        }
        .expect("host pipelines are made from translated shaders")
    }
}

// A weak index allows the existing warm-and-release policy to reclaim driver objects.
type ShadowSlot = Mutex<Option<ID3D12PipelineState>>;
static SHADOWS: LazyLock<Mutex<HashMap<String, Weak<ShadowSlot>>>> =
    LazyLock::new(Default::default);

fn shadow_pipeline(
    name: &str,
    dynamic: bool,
    create: impl FnOnce() -> windows::core::Result<ID3D12PipelineState>,
) -> windows::core::Result<(ID3D12PipelineState, Option<Arc<ShadowSlot>>)> {
    if !dynamic {
        return create().map(|pso| (pso, None));
    }
    let slot = {
        let mut shadows = SHADOWS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = shadows.get(name).and_then(Weak::upgrade) {
            slot
        } else {
            if shadows.len() == shadows.capacity() {
                shadows.retain(|_, slot| slot.strong_count() != 0);
            }
            let slot = Arc::new(Mutex::new(None));
            shadows.insert(name.to_owned(), Arc::downgrade(&slot));
            slot
        }
    };
    // Only builds for this exact shader code and normalized render state wait on each other.
    let mut entry = slot.lock().unwrap_or_else(|e| e.into_inner());
    let pso = match entry.as_ref() {
        Some(pso) => pso.clone(),
        None => {
            let pso = create()?;
            *entry = Some(pso.clone());
            pso
        }
    };
    drop(entry);
    Ok((pso, Some(slot)))
}

pub(crate) struct HostPipeline {
    pub(crate) mesh_emu: Option<Box<EmulatedMeshPipeline>>,
    pub(crate) lighting: bool,
    pub(crate) contact_light: bool,
    pub(crate) reduced_volume: bool,
    pub(crate) corona: bool,
    pub(crate) coarse_geometry: bool,
    pub(crate) depth_bias: Option<[f32; 3]>,
    _shared_shadow: Option<Arc<ShadowSlot>>,
    /// A compute pipeline (else graphics).
    pub(crate) compute: bool,
    /// A mesh pipeline (graphics without vertex input).
    pub(crate) mesh: bool,
    pub(crate) mesh_order: MeshOrder,
    pub(crate) pso: ID3D12PipelineState,
    pub(crate) wire: Option<ID3D12PipelineState>,
    pub(crate) root: ID3D12RootSignature,
    /// Vertex, then pixel stage, or the compute stage.
    pub(crate) stages: Vec<Stage>,
    /// The vertex buffer slots it reads (bit per slot).
    pub(crate) slots: u32,
    pub(crate) inputs: Vec<Input>,
    /// Has the geometry stage that completes the console's rectangles
    /// (`jaxe_shader::emit::rect_list_gs`): its rectangle draws go out
    /// as the title gives them, three vertices a rectangle.
    pub(crate) rects: bool,
    /// Its shaders, for reports of slow submissions.
    pub(crate) name: String,
    /// Its depth, stencil, cull and blend state in short, for the frame
    /// listing (empty for compute).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    pub(crate) state: String,
    /// The title's sample count and sample mask for it (1 and all enabled for
    /// compute): what the quad sample mask is compared with
    /// (`crate::draw::State::quad_class`).
    pub(crate) samples: u32,
    pub(crate) sample_mask: u32,
    /// A quad mask variant (`super::quad_pipeline`) of a title pipeline with
    /// no pixel stage, which it was given (`super::quad_mask_stage`).
    pub(crate) quad_stage: bool,
    /// What the card's time spent in it goes under (`crate::cardzones::pipeline`): made at its
    /// first mark and kept for the run.
    pub(crate) card_name: std::sync::OnceLock<&'static str>,
}

/// Logs a pipeline that gets no host pipeline, once per reason.
fn refuse(reason: &'static str, shaders: &[Arc<Shader>]) -> Option<HostPipeline> {
    static SEEN: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&reason) {
        seen.push(reason);
        tracing::warn!(?shaders, "host pipeline: none for this pipeline, {reason}");
    }
    None
}

/// Compute + unpack-VS pipeline state for a mesh shader emulated on GPUs
/// without hardware mesh shaders (`Polaris`).
pub(crate) struct EmulatedMeshPipeline {
    pub(crate) pair_safe: bool,
    /// Reuse title bindings only between slices of one read-only RX 5000 draw.
    pub(crate) reuse_bindings: bool,
    pub(crate) indexed: bool,
    pub(crate) info: jaxe_shader::emit::MeshEmu,
    pub(crate) cs_pso: ID3D12PipelineState,
    pub(crate) cs_root: ID3D12RootSignature,
    pub(crate) cs_stage: Stage,
    /// Root parameter index of `u0, space 3` (raw UAV output buffer) on `cs_root`.
    pub(crate) cs_uav_param: u32,
    /// Root parameter index of `b0, space 3` (1 uint32 `base_group` constant) on `cs_root`.
    pub(crate) cs_base_param: Option<u32>,
    /// Root parameter index of `t0, space 3` (raw SRV `slot_map`) on `cs_root`.
    pub(crate) cs_map_param: Option<u32>,
    /// Root parameter index of `t0, space 3` (raw SRV output buffer) on `HostPipeline::root`.
    pub(crate) gfx_srv_param: u32,
}

impl HostPipeline {
    /// A host pipeline for vertex and pixel shaders with the graphics
    /// state `g`, or for one compute shader. With `quad`, the quad mask
    /// variant of the graphics one (`super::quad_pipeline`).
    pub(crate) fn new(
        shaders: &[Arc<Shader>],
        g: Option<&GraphicsState>,
        quad: bool,
    ) -> Option<HostPipeline> {
        if let Some(trial) = waxman::requested()
            && let Some(state) = g
            && let Some(pipeline) = waxman::build(shaders, state, quad, trial)
        {
            return Some(pipeline);
        }
        Self::ordinary(shaders, g, quad)
    }

    fn ordinary(shaders: &[Arc<Shader>], g: Option<&GraphicsState>, quad: bool) -> Option<HostPipeline> {
        let dynamic =
            g.is_some_and(|g| g.host_raster(true).1.is_some()) && host()?.dynamic_depth_bias;
        let made = Self::build(shaders, g, quad, dynamic);
        if dynamic && made.is_none() && !super::blobs::passed_over() {
            return Self::build(shaders, g, quad, false);
        }
        made
    }

    fn build(
        shaders: &[Arc<Shader>],
        g: Option<&GraphicsState>,
        quad: bool,
        dynamic: bool,
    ) -> Option<HostPipeline> {
        let _zone = jaxe_tracy::zone!("host pipeline", "{shaders:?}");
        // For the report when the host device is removed: what this thread
        // has on disk from here on.
        super::blobs::label(format!("{shaders:?}"));
        let find = |stage| shaders.iter().find(|s| s.stage == stage);
        let compute = match shaders {
            [cs] if cs.stage == "compute" => Some(cs),
            _ => None,
        };
        if compute.is_none()
            && shaders
                .iter()
                .any(|s| !matches!(s.stage, "vertex" | "pixel" | "mesh"))
        {
            return refuse(
                "only vertex, mesh, pixel and compute stages are translated",
                shaders,
            );
        }
        let mesh = find("mesh");
        if quad && compute.is_some() {
            return refuse("a quad mask variant of a compute pipeline", shaders);
        }
        // The variant's pixel stage where the pipeline has none.
        let quad_stage = match (quad, find("pixel"), mesh.or(find("vertex"))) {
            (true, None, Some(first)) => Some(super::quad_mask_stage(first)?),
            _ => None,
        };
        // Each stage, and whether it runs its program's quad mask variant.
        let stages = if let Some(cs) = compute {
            vec![(cs, D3D12_SHADER_VISIBILITY_ALL, false)]
        } else {
            let first = match (mesh, find("vertex")) {
                (Some(ms), _) => (ms, D3D12_SHADER_VISIBILITY_MESH, false),
                (None, Some(vs)) => (vs, D3D12_SHADER_VISIBILITY_VERTEX, false),
                (None, None) => return refuse("no vertex or mesh shader", shaders),
            };
            let mut stages = vec![first];
            stages.extend(find("pixel").map(|ps| (ps, D3D12_SHADER_VISIBILITY_PIXEL, quad)));
            stages.extend(
                quad_stage
                    .as_ref()
                    .map(|ps| (ps, D3D12_SHADER_VISIBILITY_PIXEL, false)),
            );
            stages
        };
        if mesh.is_some() && !jaxe_shader::emit::emulate_mesh() && !host()?.mesh_shaders() {
            return refuse(
                "the host GPU has no mesh shaders (or no shader model 6.6)",
                shaders,
            );
        }
        fn translation(s: &Shader, quad: bool) -> Option<&Translated> {
            if quad {
                s.quad_translated()
            } else {
                s.translated()
            }
        }
        for &(s, _, quad) in &stages {
            translation(s, quad)?;
        }
        let host = host()?;

        // Emulated mesh pipeline path: split into a compute pipeline (MS -> CS_6_6
        // writing packed vertices/primitives to `u0, space 3`) and a plain graphics
        // pipeline (generated unpack VS_6_6 reading `t0, space 3` + optional title PS).
        if let Some(ms_shader) = mesh
            && let Some(ms_translated) = translation(ms_shader, false)
            && let Some(emu_meta) = ms_translated.host.mesh_emu.clone()
        {
            let Some(g) = g else {
                return refuse("graphics state not kept (emulated mesh)", shaders);
            };
            let sample_mask = if quad { u32::MAX } else { g.sample_mask };
            let state = if quad {
                format!("{} quad mask", g.describe())
            } else {
                g.describe()
            };

            // Helper to append one stage's root parameters and static samplers.
            let push_stage = |shader: &Arc<Shader>,
                              visibility: D3D12_SHADER_VISIBILITY,
                              stage_quad: bool,
                              params: &mut Vec<D3D12_ROOT_PARAMETER1>,
                              ranges: &mut Vec<Box<D3D12_DESCRIPTOR_RANGE1>>,
                              samplers: &mut Vec<D3D12_STATIC_SAMPLER_DESC>|
             -> Option<Stage> {
                let translated = translation(shader, stage_quad)?;
                let t = &translated.host;
                let mut stage = Stage {
                    shader: shader.clone(),
                    user_data: None,
                    native_reads: Box::default(),
                    root_cbvs: Vec::new(),
                    root_srvs: Vec::new(),
                    root_uavs: Vec::new(),
                    walks_listed: !t
                        .root_srvs
                        .iter()
                        .any(|&s| jaxe_shader::emit::sites::is_rtas_slot(s))
                        && u64::from_str_radix(&shader.hash, 16)
                            .is_ok_and(jaxe_shader::emit::sites::listed),
                    heap_structures: crate::shader_replace::heap_structures(&shader.hash),
                    quad: stage_quad,
                    plan: translated.binding_plan(&shader.hash),
                };
                let dwords = t.user_data_dwords();
                if dwords > 0 {
                    stage.user_data = Some((params.len() as u32, dwords));
                    params.push(D3D12_ROOT_PARAMETER1 {
                        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                        Anonymous: D3D12_ROOT_PARAMETER1_0 {
                            Constants: D3D12_ROOT_CONSTANTS {
                                ShaderRegister: 0,
                                RegisterSpace: USER_DATA_SPACE,
                                Num32BitValues: dwords,
                            },
                        },
                        ShaderVisibility: visibility,
                    });
                }
                for (slots, kind, out) in [
                    (
                        &t.root_cbvs,
                        D3D12_ROOT_PARAMETER_TYPE_CBV,
                        &mut stage.root_cbvs,
                    ),
                    (
                        &t.root_srvs,
                        D3D12_ROOT_PARAMETER_TYPE_SRV,
                        &mut stage.root_srvs,
                    ),
                    (
                        &t.root_uavs,
                        D3D12_ROOT_PARAMETER_TYPE_UAV,
                        &mut stage.root_uavs,
                    ),
                ] {
                    for &slot in slots {
                        let uav = kind == D3D12_ROOT_PARAMETER_TYPE_UAV;
                        let tabled = if uav {
                            !(slot == jaxe_shader::emit::SLOT_FAULTS
                                || slot == jaxe_shader::emit::sites::SLOT_RT_COUNTS
                                || crate::rt::is_positions_slot(slot))
                        } else {
                            kind == D3D12_ROOT_PARAMETER_TYPE_SRV
                                && slot == jaxe_shader::emit::SLOT_TABLES
                        };
                        if tabled {
                            ranges.push(Box::new(D3D12_DESCRIPTOR_RANGE1 {
                                RangeType: if uav {
                                    D3D12_DESCRIPTOR_RANGE_TYPE_UAV
                                } else {
                                    D3D12_DESCRIPTOR_RANGE_TYPE_SRV
                                },
                                NumDescriptors: 1,
                                BaseShaderRegister: u32::from(slot),
                                RegisterSpace: ROOT_CBV_SPACE,
                                Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE
                                    | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
                                OffsetInDescriptorsFromTableStart: 0,
                            }));
                            let range: *const D3D12_DESCRIPTOR_RANGE1 = &**ranges.last()?;
                            out.push((slot, params.len() as u32));
                            params.push(D3D12_ROOT_PARAMETER1 {
                                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                                Anonymous: D3D12_ROOT_PARAMETER1_0 {
                                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
                                        NumDescriptorRanges: 1,
                                        pDescriptorRanges: range,
                                    },
                                },
                                ShaderVisibility: visibility,
                            });
                            continue;
                        }
                        out.push((slot, params.len() as u32));
                        params.push(D3D12_ROOT_PARAMETER1 {
                            ParameterType: kind,
                            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                                Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                                    ShaderRegister: u32::from(slot),
                                    RegisterSpace: ROOT_CBV_SPACE,
                                    Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                                },
                            },
                            ShaderVisibility: visibility,
                        });
                    }
                }
                for (n, s) in t.static_samplers.iter().enumerate() {
                    samplers.push(D3D12_STATIC_SAMPLER_DESC {
                        Filter: crate::barriers::legacy::filter(D3D12_FILTER(s.filter as i32)),
                        AddressU: D3D12_TEXTURE_ADDRESS_MODE(s.address[0] as i32),
                        AddressV: D3D12_TEXTURE_ADDRESS_MODE(s.address[1] as i32),
                        AddressW: D3D12_TEXTURE_ADDRESS_MODE(s.address[2] as i32),
                        MipLODBias: s.mip_lod_bias,
                        MaxAnisotropy: s.max_anisotropy,
                        ComparisonFunc: D3D12_COMPARISON_FUNC(s.comparison as i32),
                        BorderColor: D3D12_STATIC_BORDER_COLOR(s.border as i32),
                        MinLOD: s.min_lod,
                        MaxLOD: s.max_lod,
                        ShaderRegister: n as u32,
                        RegisterSpace: SAMPLER_SPACE,
                        ShaderVisibility: visibility,
                    });
                }
                stage.prepare_reads();
                Some(stage)
            };

            // 1. Compute root signature & PSO for the emulated mesh CS (`cs_6_6`).
            let mut cs_params = Vec::new();
            let mut cs_ranges = Vec::new();
            let mut cs_samplers = Vec::new();
            let cs_stage = push_stage(
                ms_shader,
                D3D12_SHADER_VISIBILITY_ALL,
                false,
                &mut cs_params,
                &mut cs_ranges,
                &mut cs_samplers,
            )?;
            let cs_uav_param = cs_params.len() as u32;
            cs_params.push(D3D12_ROOT_PARAMETER1 {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
                Anonymous: D3D12_ROOT_PARAMETER1_0 {
                    Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                        ShaderRegister: 0,
                        RegisterSpace: jaxe_shader::emit::MESH_EMU_SPACE,
                        Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            });
            let (cs_base_param, cs_map_param) = if emu_meta.reads_group_id {
                let bp = cs_params.len() as u32;
                cs_params.push(D3D12_ROOT_PARAMETER1 {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    Anonymous: D3D12_ROOT_PARAMETER1_0 {
                        Constants: D3D12_ROOT_CONSTANTS {
                            ShaderRegister: 0,
                            RegisterSpace: jaxe_shader::emit::MESH_EMU_SPACE,
                            Num32BitValues: 1,
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                });
                let mp = cs_params.len() as u32;
                cs_params.push(D3D12_ROOT_PARAMETER1 {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
                    Anonymous: D3D12_ROOT_PARAMETER1_0 {
                        Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                            ShaderRegister: 0,
                            RegisterSpace: jaxe_shader::emit::MESH_EMU_SPACE,
                            Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                });
                (Some(bp), Some(mp))
            } else {
                (None, None)
            };
            let (cs_root, cs_root_blob) = match root_signature(
                &host.device,
                &cs_params,
                &cs_samplers,
                true,
            ) {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(error = %e, ?shaders, "mesh emulation: CS root signature refused");
                    return None;
                }
            };
            let cs_code = D3D12_SHADER_BYTECODE {
                pShaderBytecode: ms_translated.host.dxil.as_ptr().cast(),
                BytecodeLength: ms_translated.host.dxil.len(),
            };
            let cs_desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                // SAFETY: borrowed pointer never released by desc.
                pRootSignature: unsafe { std::mem::transmute_copy(&cs_root) },
                CS: cs_code,
                ..Default::default()
            };
            let cs_name = super::blobs::name(
                "mesh-emu-cs",
                &cs_root_blob,
                &[&ms_translated.host.dxil],
                "",
            );
            let cs_pso = match super::blobs::pipeline(&cs_name, "mesh-emu-cs", |cached| unsafe {
                host.device
                    .CreateComputePipelineState(&*with_cached(&cs_desc, cached, |d, c| {
                        d.CachedPSO = c
                    }))
            }) {
                Ok(pso) => pso,
                Err(e) => {
                    if e.code() != windows::Win32::Foundation::E_ABORT {
                        tracing::warn!(error = %e, ?shaders, "mesh emulation: CS PSO refused");
                        host.log_messages();
                    }
                    return None;
                }
            };
            crate::host::name(&cs_pso, || format!("mesh-emu-cs {shaders:?}"));

            // 2. Unpack vertex shader (`vs_6_6`) matched to the title's PS (if any).
            let ps_translated = stages.get(1).and_then(|&(s, _, sq)| translation(s, sq));
            let ps_dxil = ps_translated.map(|t| t.host.dxil.as_slice());
            let fast = crate::mesh_emu::fast_mesh().then(crate::mesh_emu::Scratch::get).flatten();
            let indexed_vs = fast
                .filter(|s| s.can_index(emu_meta.group_bytes(), emu_meta.max_primitives))
                .and_then(|_| jaxe_shader::emit::indexed_vertex_shader(&emu_meta, ps_dxil));
            let indexed = indexed_vs.is_some();
            let unpack_vs = match indexed_vs.map_or_else(
                || jaxe_shader::emit::unpack_vertex_shader(&emu_meta, ps_dxil), Ok,
            ) {
                Ok(vs) => vs,
                Err(e) => {
                    tracing::warn!(error = %e, ?shaders, "mesh emulation: unpack vertex shader failed");
                    return None;
                }
            };

            let mut gfx_params = Vec::new();
            let mut gfx_ranges = Vec::new();
            let mut gfx_samplers = Vec::new();
            let mut gfx_bound = Vec::new();
            for &(shader, visibility, sq) in stages.iter().skip(1) {
                gfx_bound.push(push_stage(
                    shader,
                    visibility,
                    sq,
                    &mut gfx_params,
                    &mut gfx_ranges,
                    &mut gfx_samplers,
                )?);
            }
            let gfx_srv_param = gfx_params.len() as u32;
            gfx_params.push(D3D12_ROOT_PARAMETER1 {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
                Anonymous: D3D12_ROOT_PARAMETER1_0 {
                    Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                        ShaderRegister: 0,
                        RegisterSpace: jaxe_shader::emit::MESH_EMU_SPACE,
                        Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_VERTEX,
            });
            let (gfx_root, gfx_root_blob) = match root_signature(
                &host.device,
                &gfx_params,
                &gfx_samplers,
                false,
            ) {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(error = %e, ?shaders, "mesh emulation: GFX root signature refused");
                    return None;
                }
            };
            let vs_code = D3D12_SHADER_BYTECODE {
                pShaderBytecode: unpack_vs.as_ptr().cast(),
                BytecodeLength: unpack_vs.len(),
            };
            let ps_code = D3D12_SHADER_BYTECODE {
                pShaderBytecode: ps_dxil.map_or(std::ptr::null(), |d| d.as_ptr().cast()),
                BytecodeLength: ps_dxil.map_or(0, |d| d.len()),
            };
            let mut gfx_desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                // SAFETY: borrowed pointer never released by desc.
                pRootSignature: unsafe { std::mem::transmute_copy(&gfx_root) },
                VS: vs_code,
                PS: ps_code,
                ..Default::default()
            };
            gfx_desc.BlendState = host_blend(&g.blend, &g.targets);
            gfx_desc.SampleMask = sample_mask;
            gfx_desc.RasterizerState = g.host_raster(false).0;
            crate::barriers::legacy::raster(
                &mut gfx_desc.RasterizerState,
                g.targets.NumRenderTargets != 0
                    || g.depth.DepthEnable.as_bool()
                    || g.depth.StencilEnable.as_bool(),
            );
            gfx_desc.DepthStencilState = g.depth;
            gfx_desc.IBStripCutValue = D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED;
            gfx_desc.PrimitiveTopologyType = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
            gfx_desc.NumRenderTargets = g.targets.NumRenderTargets;
            gfx_desc.RTVFormats = g.targets.RTFormats;
            gfx_desc.DSVFormat = g.depth_format;
            gfx_desc.SampleDesc = g.samples;
            let gfx_name = super::blobs::name(
                "mesh-emu-gfx",
                &gfx_root_blob,
                &[&unpack_vs, ps_dxil.unwrap_or(&[])],
                &state,
            );
            let made = if g.depth_bounds && host.depth_bounds() {
                graphics_depth_bounds_pipeline(
                    &host.device,
                    &gfx_root,
                    &gfx_desc,
                    g.depth1(),
                    &gfx_name,
                )
            } else {
                super::blobs::pipeline(&gfx_name, "mesh-emu-gfx", |cached| unsafe {
                    host.device.CreateGraphicsPipelineState(&*with_cached(
                        &gfx_desc,
                        cached,
                        |d, c| d.CachedPSO = c,
                    ))
                })
            };
            let gfx_pso = match made {
                Ok(pso) => pso,
                Err(e) => {
                    if e.code() != windows::Win32::Foundation::E_ABORT {
                        tracing::warn!(error = %e, ?shaders, "mesh emulation: GFX PSO refused");
                        host.log_messages();
                    }
                    return None;
                }
            };
            crate::host::name(&gfx_pso, || format!("mesh-emu-gfx {shaders:?}"));
            if !jaxe_shader::emit::emulate_mesh() {
                tracing::info!(?shaders, "JAXE_MESH_COMPUTE: this mesh program runs as compute");
            }
            let read_only = !quad && std::iter::once(&cs_stage).chain(&gfx_bound).all(|s| {
                let t = s.translated();
                !t.replaced && !t.stores && !t.stores_images && !t.stores_by_address
                    && s.root_uavs.is_empty()
                    && t.used.iter().all(|u| matches!(u.kind,
                        jaxe_shader::ResourceType::Srv | jaxe_shader::ResourceType::Sampler
                            | jaxe_shader::ResourceType::Cbv))
            });
            let pair_safe = read_only && matches!(gfx_bound.as_slice(), [ps] if
                crate::mesh_emu::pairs::audited(&ms_shader.hash, &ps.shader.hash));
            let reuse_bindings = read_only && fast.is_some()
                && !cfg!(feature = "diagnostics")
                && !cs_stage.heap_structures && !gfx_bound.iter().any(|s| s.heap_structures);
            return Some(HostPipeline {
                lighting: false,
                contact_light: false,
                reduced_volume: false,
                corona: false,
                coarse_geometry: false,
                depth_bias: None,
                _shared_shadow: None,
                wire: None,
                compute: false,
                mesh: true,
                mesh_order: MeshOrder::Off,
                pso: gfx_pso,
                root: gfx_root,
                stages: gfx_bound,
                name: format!("{shaders:?}"),
                slots: 0,
                inputs: Vec::new(),
                rects: false,
                state,
                samples: g.samples.Count.max(1),
                sample_mask: g.sample_mask,
                quad_stage: quad_stage.is_some(),
                card_name: std::sync::OnceLock::new(),
                mesh_emu: Some(Box::new(EmulatedMeshPipeline {
                    pair_safe,
                    reuse_bindings,
                    indexed,
                    info: emu_meta,
                    cs_pso,
                    cs_root,
                    cs_stage,
                    cs_uav_param,
                    cs_base_param,
                    cs_map_param,
                    gfx_srv_param,
                })),
            });
        }

        if mesh.is_some() && jaxe_shader::emit::emulate_mesh() {
            return refuse("missing mesh emulation metadata", shaders);
        }
        // The root signature the translated shaders' bindings define.
        let mut params: Vec<D3D12_ROOT_PARAMETER1> = Vec::new();
        // The ranges table parameters point at, alive until the root
        // signature is made.
        let mut ranges: Vec<Box<D3D12_DESCRIPTOR_RANGE1>> = Vec::new();
        let mut samplers = Vec::new();
        let mut bound = Vec::new();
        let mut replaced = false;
        for &(shader, visibility, quad) in &stages {
            let translated = translation(shader, quad)?;
            replaced |= translated.replaced;
            let t = &translated.host;
            let mut stage = Stage {
                shader: shader.clone(),
                user_data: None,
                native_reads: Box::default(),
                root_cbvs: Vec::new(),
                root_srvs: Vec::new(),
                root_uavs: Vec::new(),
                walks_listed: !t
                    .root_srvs
                    .iter()
                    .any(|&s| jaxe_shader::emit::sites::is_rtas_slot(s))
                    && u64::from_str_radix(&shader.hash, 16)
                        .is_ok_and(jaxe_shader::emit::sites::listed),
                heap_structures: crate::shader_replace::heap_structures(&shader.hash),
                quad,
                plan: translated.binding_plan(&shader.hash),
            };
            let dwords = t.user_data_dwords();
            if dwords > 0 {
                stage.user_data = Some((params.len() as u32, dwords));
                params.push(D3D12_ROOT_PARAMETER1 {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    Anonymous: D3D12_ROOT_PARAMETER1_0 {
                        Constants: D3D12_ROOT_CONSTANTS {
                            ShaderRegister: 0,
                            RegisterSpace: USER_DATA_SPACE,
                            Num32BitValues: dwords,
                        },
                    },
                    ShaderVisibility: visibility,
                });
            }
            for (slots, kind, out) in [
                (
                    &t.root_cbvs,
                    D3D12_ROOT_PARAMETER_TYPE_CBV,
                    &mut stage.root_cbvs,
                ),
                (
                    &t.root_srvs,
                    D3D12_ROOT_PARAMETER_TYPE_SRV,
                    &mut stage.root_srvs,
                ),
                (
                    &t.root_uavs,
                    D3D12_ROOT_PARAMETER_TYPE_UAV,
                    &mut stage.root_uavs,
                ),
            ] {
                for &slot in slots {
                    let uav = kind == D3D12_ROOT_PARAMETER_TYPE_UAV;
                    // A one-view table: the title's root UAVs, a view of
                    // the buffer's host copy whose size bounds the shader's
                    // writes, and our table lists (`SLOT_TABLES`), which the
                    // view of the scratch chunk bounds. Everything else is a
                    // root descriptor: the title's root SRVs and constant
                    // views, at their bytes in the host copy
                    // (`crate::draw`), and ours (the tables of strides and
                    // of raw view shifts, the directory of title memory by
                    // address and its fault notes, ray tracing's).
                    let tabled = if uav {
                        !(slot == jaxe_shader::emit::SLOT_FAULTS
                            || slot == jaxe_shader::emit::sites::SLOT_RT_COUNTS
                            || crate::rt::is_positions_slot(slot))
                    } else {
                        kind == D3D12_ROOT_PARAMETER_TYPE_SRV
                            && slot == jaxe_shader::emit::SLOT_TABLES
                    };
                    if tabled {
                        ranges.push(Box::new(D3D12_DESCRIPTOR_RANGE1 {
                            RangeType: if uav {
                                D3D12_DESCRIPTOR_RANGE_TYPE_UAV
                            } else {
                                D3D12_DESCRIPTOR_RANGE_TYPE_SRV
                            },
                            NumDescriptors: 1,
                            BaseShaderRegister: u32::from(slot),
                            RegisterSpace: ROOT_CBV_SPACE,
                            Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE
                                | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
                            OffsetInDescriptorsFromTableStart: 0,
                        }));
                        let range: *const D3D12_DESCRIPTOR_RANGE1 = &**ranges.last()?;
                        out.push((slot, params.len() as u32));
                        params.push(D3D12_ROOT_PARAMETER1 {
                            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
                                    NumDescriptorRanges: 1,
                                    pDescriptorRanges: range,
                                },
                            },
                            ShaderVisibility: visibility,
                        });
                        continue;
                    }
                    out.push((slot, params.len() as u32));
                    params.push(D3D12_ROOT_PARAMETER1 {
                        ParameterType: kind,
                        Anonymous: D3D12_ROOT_PARAMETER1_0 {
                            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                                ShaderRegister: u32::from(slot),
                                RegisterSpace: ROOT_CBV_SPACE,
                                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                            },
                        },
                        ShaderVisibility: visibility,
                    });
                }
            }
            for (n, s) in t.static_samplers.iter().enumerate() {
                samplers.push(D3D12_STATIC_SAMPLER_DESC {
                    Filter: crate::barriers::legacy::filter(D3D12_FILTER(s.filter as i32)),
                    AddressU: D3D12_TEXTURE_ADDRESS_MODE(s.address[0] as i32),
                    AddressV: D3D12_TEXTURE_ADDRESS_MODE(s.address[1] as i32),
                    AddressW: D3D12_TEXTURE_ADDRESS_MODE(s.address[2] as i32),
                    MipLODBias: s.mip_lod_bias,
                    MaxAnisotropy: s.max_anisotropy,
                    ComparisonFunc: D3D12_COMPARISON_FUNC(s.comparison as i32),
                    BorderColor: D3D12_STATIC_BORDER_COLOR(s.border as i32),
                    MinLOD: s.min_lod,
                    MaxLOD: s.max_lod,
                    ShaderRegister: n as u32,
                    RegisterSpace: SAMPLER_SPACE,
                    ShaderVisibility: visibility,
                });
            }
            stage.prepare_reads();
            bound.push(stage);
        }
        let (root, root_blob) =
            match root_signature(&host.device, &params, &samplers, compute.is_some()) {
                Ok(root) => root,
                Err(e) => {
                    tracing::warn!(error = %e, ?shaders, "host root signature: refused");
                    root_failure(e.code());
                    return None;
                }
            };
        // Each private UAV is accessed only for its exact shader pair. The PSO
        // cache hashes the selected bytes, while the shader cache stays clean.
        let probe = mesh.zip(find("pixel")).and_then(|(ms, ps)| {
            if crate::indirect::mesh_probes_enabled()
                && let Some(probe) = crate::mesh_report::probe(crate::mesh_report::watch(&ms.hash, &ps.hash))
                && !ms.translated()?.replaced
                && !translation(ps, quad)?.replaced
            {
                probe.variant(&ms.container)
            } else {
                None
            }
        });
        let code = |i: usize| {
            if i == 0 && let Some(dxil) = probe {
                return D3D12_SHADER_BYTECODE {
                    pShaderBytecode: dxil.as_ptr().cast(),
                    BytecodeLength: dxil.len(),
                };
            }
            stages
                .get(i)
                .and_then(|&(s, _, quad)| translation(s, quad))
                .map_or(D3D12_SHADER_BYTECODE::default(), |t| {
                    D3D12_SHADER_BYTECODE {
                        pShaderBytecode: t.host.dxil.as_ptr().cast(),
                        BytecodeLength: t.host.dxil.len(),
                    }
                })
        };
        if compute.is_some() {
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                // SAFETY: a borrowed pointer the description never releases.
                pRootSignature: unsafe { std::mem::transmute_copy(&root) },
                CS: code(0),
                ..Default::default()
            };
            let name = super::blobs::name("compute", &root_blob, &[&code_bytes(&code(0))], "");
            // Before the host compiles it: a crash in the driver's compiler
            // leaves this line without the "made" line after it.
            tracing::trace!(?shaders, "host pipeline: creating");
            let made = super::blobs::pipeline(
                &name,
                "compute",
                // SAFETY: the description points at live data; the cached
                // blob outlives the call.
                |cached| unsafe {
                    host.device
                        .CreateComputePipelineState(&*with_cached(&desc, cached, |d, c| {
                            d.CachedPSO = c
                        }))
                },
            );
            let pso = match made {
                Ok(pso) => pso,
                // Its blob is on disk: not made now (`super::blobs::unless_on_disk`).
                Err(_) if super::blobs::passed_over() => return None,
                Err(e) => {
                    tracing::warn!(error = %e, ?shaders, "host pipeline: refused");
                    host.log_messages();
                    return None;
                }
            };
            tracing::trace!(?shaders, "host pipeline: made");
            crate::host::name(&pso, || format!("{shaders:?}"));
            return Some(HostPipeline {
                mesh_emu: None,
                wire: None,
                corona: false,
                depth_bias: None,
                _shared_shadow: None,
                compute: true,
                contact_light: bound.first().is_some_and(|s| {
                    s.shader.translated().is_some_and(|t| {
                        t.replaced
                            && crate::shader_replace::contact_variant(&s.shader.hash, &t.host.dxil)
                    })
                }),
                reduced_volume: bound.first().is_some_and(|s| {
                    crate::gpu_cost::volumes() && s.shader.translated().is_some_and(|t| {
                        t.replaced && crate::shader_replace::reduced_volume(&s.shader.hash, &t.host.dxil)
                    })
                }),
                lighting: bound.first().is_some_and(|s| {
                    crate::lighting::recognized(&s.shader.hash, s.shader.reflection.is_some())
                }),
                mesh: false,
                mesh_order: MeshOrder::Off,
                pso,
                root,
                stages: bound,
                name: format!("{shaders:?}"),
                slots: 0,
                inputs: Vec::new(),
                rects: false,
                state: String::new(),
                coarse_geometry: false,
                samples: 1,
                sample_mask: u32::MAX,
                quad_stage: false,
                card_name: std::sync::OnceLock::new(),
            });
        }
        let Some(g) = g else {
            return refuse("graphics state not kept (plain description)", shaders);
        };
        let depth_bounds = if g.depth_bounds {
            if host.depth_bounds() {
                true
            } else {
                static SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                if SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 4 {
                    tracing::warn!(
                        "depth bounds test: a pipeline enables it and the host GPU does not support it, its draws pass \
                         at every depth"
                    );
                }
                false
            }
        } else {
            false
        };
        // The variant's sample mask: all enabled, the quad mask in its place.
        let sample_mask = if quad { u32::MAX } else { g.sample_mask };
        let (mut raster, depth_bias) = g.host_raster(dynamic);
        if crate::barriers::legacy::enabled() {
            crate::barriers::legacy::raster(
                &mut raster,
                g.targets.NumRenderTargets != 0
                    || g.depth.DepthEnable.as_bool()
                    || g.depth.StencilEnable.as_bool(),
            );
        }
        // Change the descriptor before naming the PSO. An old conservative
        // blob must never satisfy this request (including the quad variant).
        let mesh_order = if let Some(ms) = mesh
            && let Some(ps) = find("pixel")
            && bound.len() == 2
        {
            let trials = MESH_TRIALS.get_or_init(|| {
                MeshTrials::for_adapter(
                    host.adapter_ids(),
                    &host.adapter_name(),
                    crate::barriers::legacy::enabled(),
                    jaxe_shader::emit::on_vkd3d(),
                )
            });
            use jaxe_shader::emit::rdna4;
            if rdna4::enabled(rdna4::MESH)
                && rdna4_pair(&ms.hash, &ps.hash, replaced, crate::barriers::legacy::enabled())
            {
                MeshOrder::Rdna4Direct
            } else {
                trials.apply(&mut raster, &ms.hash, &ps.hash, replaced, jaxe_shader::emit::rdna3_lod_trial())
            }
        } else {
            MeshOrder::Off
        };
        let mut state = g.describe_raster(raster);
        if quad {
            state.push_str(" quad mask");
        }
        let flags = if depth_bias.is_some() {
            state.push_str(" dynamic depth bias");
            D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS
        } else {
            D3D12_PIPELINE_STATE_FLAG_NONE
        };
        if mesh.is_some() {
            // "triangles": the stream names its topology (`mesh_pipeline`).
            let name = super::blobs::name(
                "mesh triangles",
                &root_blob,
                &[&code_bytes(&code(0)), &code_bytes(&code(1))],
                &state,
            );
            // Before the host compiles it: a crash in the driver's compiler
            // leaves this line without the "made" line after it.
            tracing::trace!(?shaders, "host pipeline: creating");
            let made = shadow_pipeline(&name, depth_bias.is_some(), || {
                mesh_pipeline(
                    &host.device,
                    &root,
                    code(0),
                    code(1),
                    g,
                    raster,
                    flags,
                    sample_mask,
                    depth_bounds,
                    &name,
                )
            });
            let (pso, shared) = match made {
                Ok(pso) => pso,
                // Its blob is on disk: not made now (`super::blobs::unless_on_disk`).
                Err(_) if super::blobs::passed_over() => return None,
                Err(e) => {
                    tracing::warn!(error = %e, ?shaders, "host mesh pipeline: refused");
                    host.log_messages();
                    return None;
                }
            };
            tracing::trace!(?shaders, "host mesh pipeline: made");
            crate::host::name(&pso, || format!("{shaders:?}"));
            return Some(HostPipeline {
                mesh_emu: None,
                wire: None,
                corona: false,
                depth_bias,
                _shared_shadow: shared,
                compute: false,
                lighting: false,
                contact_light: false,
                reduced_volume: false,
                mesh: true,
                mesh_order,
                pso,
                root,
                stages: bound,
                name: format!("{shaders:?}"),
                slots: 0,
                inputs: Vec::new(),
                rects: false,
                // Expose the exact blob-key descriptor to pipeline replay tests.
                #[cfg(test)]
                state,
                #[cfg(not(test))]
                state: String::new(),
                coarse_geometry: false,
                samples: g.samples.Count.max(1),
                sample_mask: g.sample_mask,
                quad_stage: quad_stage.is_some(),
                card_name: std::sync::OnceLock::new(),
            });
        }

        // A pipeline the title makes for rectangles gets a geometry stage
        // that completes each one from the three vertices the vertex
        // shader made. Without it (refused here or by the host) the draws
        // fall back on what `draw` does for rectangles.
        // Emulated meshes emit the corner data in the unpack VS. Ordinary triangle
        // pipelines need a geometry stage to see all three vertices together.
        let mut bary_gs = None;
        if jaxe_shader::emit::triangle_weights()
            && let Some(ps) = stages.get(1).and_then(|&(s, _, quad)| translation(s, quad))
            && jaxe_shader::emit::needs_barycentrics_gs(&ps.host.dxil)
        {
            if g.topology != D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE && g.topology.0 != QUADS {
                tracing::warn!(?shaders, "unsupported topology for triangle interpolation");
                return None;
            }
            let vs = &stages[0].0.translated()?.host.dxil;
            bary_gs = Some(jaxe_shader::emit::barycentrics_gs(vs, &ps.host.dxil)
                .inspect_err(|e| tracing::warn!(error = %e, ?shaders, "triangle interpolation GS refused"))
                .ok()?);
        }
        let mut rect_gs = None;
        if g.topology.0 == RECTANGLES {
            let ps = stages.get(1).and_then(|&(s, _, quad)| translation(s, quad));
            let vs = &stages[0].0.translated()?.host.dxil;
            match jaxe_shader::emit::rect_list_gs(vs, ps.map(|t| &t.host.dxil[..])) {
                Ok(gs) => rect_gs = Some(gs),
                Err(e) => {
                    tracing::warn!(error = %e, ?shaders, "rectangle geometry stage: not made, the draws fall back")
                }
            }
        }
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            // SAFETY: a borrowed pointer the description never releases.
            pRootSignature: unsafe { std::mem::transmute_copy(&root) },
            VS: code(0),
            PS: code(1),
            GS: rect_gs
                .as_ref().or(bary_gs.as_ref())
                .map_or(D3D12_SHADER_BYTECODE::default(), |gs| {
                    D3D12_SHADER_BYTECODE {
                        pShaderBytecode: gs.as_ptr().cast(),
                        BytecodeLength: gs.len(),
                    }
                }),
            BlendState: host_blend(&g.blend, &g.targets),
            SampleMask: sample_mask,
            RasterizerState: raster,
            Flags: flags,
            DepthStencilState: g.depth,
            InputLayout: D3D12_INPUT_LAYOUT_DESC {
                pInputElementDescs: g.inputs.as_ptr(),
                NumElements: g.inputs.len() as u32,
            },
            IBStripCutValue: g.strip_cut,
            // The console's rectangle and quad types draw as triangles on
            // the host (see `draw`).
            PrimitiveTopologyType: match g.topology.0 {
                RECTANGLES | QUADS => D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                _ => g.topology,
            },
            NumRenderTargets: g.targets.NumRenderTargets,
            RTVFormats: g.targets.RTFormats,
            DSVFormat: g.depth_format,
            SampleDesc: g.samples,
            ..Default::default()
        };
        let corona = find("pixel").is_some_and(|ps| crate::corona::enable(&ps.hash, &mut desc));
        if corona {
            // The original ONE/ONE pipeline cannot consume a live blend factor.
            state.push_str(" corona blend factor");
        }
        // A pipeline with the geometry stage has a name of its own on
        // disk; the others keep theirs.
        let name = |gs: Option<&Vec<u8>>| match gs {
            Some(gs) => super::blobs::name(
                if bary_gs.is_some() { "graphics barycentrics" } else { "graphics rectangles" },
                &root_blob,
                &[&code_bytes(&code(0)), &code_bytes(&code(1)), &gs[..]],
                &state,
            ),
            None => super::blobs::name(
                "graphics",
                &root_blob,
                &[&code_bytes(&code(0)), &code_bytes(&code(1))],
                &state,
            ),
        };
        let make = |desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC, name: &str| {
            shadow_pipeline(name, depth_bias.is_some(), || {
                if depth_bounds {
                    return graphics_depth_bounds_pipeline(
                        &host.device,
                        &root,
                        desc,
                        g.depth1(),
                        name,
                    );
                }
                super::blobs::pipeline(
                    name,
                    "graphics",
                    // SAFETY: the description points at live data; the cached
                    // blob outlives the call.
                    |cached| unsafe {
                        host.device.CreateGraphicsPipelineState(&*with_cached(
                            desc,
                            cached,
                            |d, c| d.CachedPSO = c,
                        ))
                    },
                )
            })
        };
        // Before the host compiles it: a crash in the driver's compiler
        // leaves this line without the "made" line after it.
        tracing::trace!(?shaders, "host pipeline: creating");
        let mut made = make(&desc, &name(rect_gs.as_ref().or(bary_gs.as_ref())));
        if made.is_err() && super::blobs::passed_over() {
            // Its blob is on disk: not made now (`super::blobs::unless_on_disk`).
            return None;
        }
        if rect_gs.is_some() && made.as_ref().is_err_and(|e| !super::blobs::fatal_error(e.code())) {
            // The host refused the geometry stage: once more without it.
            tracing::warn!(
                ?shaders,
                "host pipeline: refused with the rectangle geometry stage, made again without it"
            );
            host.log_messages();
            desc.GS = D3D12_SHADER_BYTECODE::default();
            rect_gs = None;
            made = make(&desc, &name(None));
        }
        let (pso, shared) = match made {
            Ok(pso) => pso,
            Err(e) => {
                tracing::warn!(error = %e, ?shaders, "host pipeline: refused");
                host.log_messages();
                return None;
            }
        };
        tracing::trace!(?shaders, "host pipeline: made");
        crate::host::name(&pso, || format!("{shaders:?}"));
        tracing::trace!(
            ?shaders,
            depth = ?g.depth,
            depth_bounds,
            dsv = g.depth_format.0,
            targets = ?&g.targets.RTFormats[..g.targets.NumRenderTargets.min(8) as usize],
            blend = ?g.blend.RenderTarget[0],
            cull = g.rasterizer.CullMode.0,
            "host pipeline: graphics state"
        );
        // Build optional inspection variants with the original borrowed
        // bytecode and input layout still alive. Never store these in the disk cache.
        let wire = if crate::frame_work::wire_available()
            && !depth_bounds
            && g.depth.DepthEnable.as_bool()
            && g.targets.NumRenderTargets > 0
            && desc.PrimitiveTopologyType == D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE
            && !quad
            && rect_gs.is_none()
        {
            desc.RasterizerState.FillMode = D3D12_FILL_MODE_WIREFRAME;
            desc.CachedPSO = Default::default();
            // SAFETY: same lifetime as the normal pipeline creation above.
            super::blobs::inspection(|| unsafe { host.device.CreateGraphicsPipelineState(&desc) })
        } else {
            None
        };
        Some(HostPipeline {
            mesh_emu: None,
            wire,
            corona,
            depth_bias,
            _shared_shadow: shared,
            compute: false,
            lighting: false,
            contact_light: false,
            reduced_volume: false,
            mesh: false,
            mesh_order: MeshOrder::Off,
            pso,
            root,
            stages: bound,
            name: format!("{shaders:?}"),
            slots: g.slots(),
            inputs: g.elements(),
            rects: rect_gs.is_some(),
            coarse_geometry: !quad
                && rect_gs.is_none()
                && g.samples.Count <= 1
                && g.depth.DepthEnable.as_bool()
                && g.depth.DepthWriteMask == D3D12_DEPTH_WRITE_MASK_ALL
                && !g.blend.AlphaToCoverageEnable.as_bool()
                && g.targets.NumRenderTargets >= 2
                && g.blend.RenderTarget.iter().all(|rt| !rt.BlendEnable.as_bool() && !rt.LogicOpEnable.as_bool())
                && find("pixel").is_some()
                && shaders.iter().all(|shader| translation(shader, false).is_some_and(|t|
                    !t.stores && !t.stores_images && !t.replaced)),
            samples: g.samples.Count.max(1),
            sample_mask: g.sample_mask,
            quad_stage: quad_stage.is_some(),
            card_name: std::sync::OnceLock::new(),
            state: {
                let (d, r, b) = (&g.depth, &g.rasterizer, &g.blend.RenderTarget[0]);
                let face = |f: &D3D12_DEPTH_STENCILOP_DESC| {
                    format!(
                        "fail {} depth-fail {} pass {} func {}",
                        f.StencilFailOp.0,
                        f.StencilDepthFailOp.0,
                        f.StencilPassOp.0,
                        f.StencilFunc.0
                    )
                };
                let bounds = if depth_bounds { " bounds true" } else { "" };
                format!(
                    "depth {} write {} func {}{bounds}; stencil {} read {:#x} write {:#x} front [{}] back [{}]; cull {} front-ccw {}; blend {} src {} dst {} op {} mask {:#x}",
                    d.DepthEnable.as_bool(),
                    d.DepthWriteMask.0,
                    d.DepthFunc.0,
                    d.StencilEnable.as_bool(),
                    d.StencilReadMask,
                    d.StencilWriteMask,
                    face(&d.FrontFace),
                    face(&d.BackFace),
                    r.CullMode.0,
                    r.FrontCounterClockwise.as_bool(),
                    b.BlendEnable.as_bool(),
                    b.SrcBlend.0,
                    b.DestBlend.0,
                    b.BlendOp.0,
                    b.RenderTargetWriteMask
                )
            },
        })
    }
}

/// The host's cached pipeline in `cached` (none: an empty one), as a
/// description or a stream gives it at creation (`pipeline::blobs`).
fn cached_pso(cached: Option<&[u8]>) -> D3D12_CACHED_PIPELINE_STATE {
    cached.map_or(D3D12_CACHED_PIPELINE_STATE::default(), |bytes| {
        D3D12_CACHED_PIPELINE_STATE {
            pCachedBlob: bytes.as_ptr().cast(),
            CachedBlobSizeInBytes: bytes.len(),
        }
    })
}

/// A copy of `desc` with `cached` set in it by `set` (`pipeline::blobs`).
/// Bit for bit, and never dropped: the description's root signature is a
/// borrowed pointer that neither copy releases.
fn with_cached<D>(
    desc: &D,
    cached: Option<&[u8]>,
    set: impl FnOnce(&mut D, D3D12_CACHED_PIPELINE_STATE),
) -> std::mem::ManuallyDrop<D> {
    // SAFETY: a plain description; the copy is never dropped (above).
    let mut copy = std::mem::ManuallyDrop::new(unsafe { std::ptr::read(desc) });
    set(&mut copy, cached_pso(cached));
    copy
}

/// A stream subobject: its type, then its description, pointer-aligned.
#[repr(C, align(8))]
struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);

fn stream_pipeline<S>(
    device: &ID3D12Device,
    stream: &mut S,
    name: &str,
    kind: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    /// The stream with a cached pipeline after its subobjects
    /// (`pipeline::blobs`).
    #[repr(C)]
    struct Cached<S> {
        stream: std::mem::ManuallyDrop<S>,
        cached: Sub<D3D12_CACHED_PIPELINE_STATE>,
    }
    let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
        SizeInBytes: size_of::<S>(),
        pPipelineStateSubobjectStream: std::ptr::from_mut(stream).cast(),
    };
    let device = device.cast::<ID3D12Device2>()?;
    super::blobs::pipeline(name, kind, |cached| match cached {
        // SAFETY: the stream holds whole subobjects pointing at live data.
        None => unsafe { device.CreatePipelineState(&desc) },
        Some(_) => {
            let mut with = Cached {
                // SAFETY: subobjects of plain data and borrowed
                // pointers, copied bit for bit and never dropped.
                stream: std::mem::ManuallyDrop::new(unsafe { std::ptr::read(&*stream) }),
                cached: Sub(
                    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_CACHED_PSO,
                    cached_pso(cached),
                ),
            };
            let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
                SizeInBytes: size_of::<Cached<S>>(),
                pPipelineStateSubobjectStream: std::ptr::from_mut(&mut with).cast(),
            };
            // SAFETY: as above; the cached blob outlives the call.
            unsafe { device.CreatePipelineState(&desc) }
        }
    })
}

/// A graphics pipeline enabling the depth bounds test: `D3D12_GRAPHICS_PIPELINE_STATE_DESC`
/// has no field for `DepthBoundsTestEnable`, so it is created and loaded as a
/// pipeline-state stream with `DEPTH_STENCIL1`.
fn graphics_depth_bounds_pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    d: &D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    depth: D3D12_DEPTH_STENCIL_DESC1,
    name: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    #[repr(C)]
    struct Stream {
        flags: Sub<D3D12_PIPELINE_STATE_FLAGS>,
        root: Sub<*mut std::ffi::c_void>,
        vs: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        blend: Sub<D3D12_BLEND_DESC>,
        mask: Sub<u32>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D3D12_DEPTH_STENCIL_DESC1>,
        input: Sub<D3D12_INPUT_LAYOUT_DESC>,
        strip_cut: Sub<D3D12_INDEX_BUFFER_STRIP_CUT_VALUE>,
        topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
        targets: Sub<D3D12_RT_FORMAT_ARRAY>,
        dsv: Sub<DXGI_FORMAT>,
        samples: Sub<DXGI_SAMPLE_DESC>,
    }
    #[repr(C)]
    struct StreamGs {
        base: Stream,
        gs: Sub<D3D12_SHADER_BYTECODE>,
    }
    let targets = D3D12_RT_FORMAT_ARRAY {
        RTFormats: d.RTVFormats,
        NumRenderTargets: d.NumRenderTargets,
    };
    let base = Stream {
        flags: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS, d.Flags),
        root: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
            root.as_raw(),
        ),
        vs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, d.VS),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, d.PS),
        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, d.BlendState),
        mask: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK,
            d.SampleMask,
        ),
        raster: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
            d.RasterizerState,
        ),
        depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, depth),
        input: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_INPUT_LAYOUT,
            d.InputLayout,
        ),
        strip_cut: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_IB_STRIP_CUT_VALUE,
            d.IBStripCutValue,
        ),
        topology: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
            d.PrimitiveTopologyType,
        ),
        targets: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
            targets,
        ),
        dsv: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
            d.DSVFormat,
        ),
        samples: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC,
            d.SampleDesc,
        ),
    };
    if d.GS.pShaderBytecode.is_null() {
        let mut stream = base;
        stream_pipeline(device, &mut stream, name, "graphics")
    } else {
        let mut stream = StreamGs {
            base,
            gs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_GS, d.GS),
        };
        stream_pipeline(device, &mut stream, name, "graphics")
    }
}

/// A mesh pipeline from the title's graphics state: the pipeline-state
/// stream form (no input layout).
///
/// The stream names a triangle topology, which D3D12 does not need for a
/// mesh shader but the debug layer wants to agree with the shader (1323).
/// The translation makes triangle mesh shaders only (`mesh_prologue`
/// refuses others).
#[allow(clippy::too_many_arguments)]
fn mesh_pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    ms: D3D12_SHADER_BYTECODE,
    ps: D3D12_SHADER_BYTECODE,
    g: &GraphicsState,
    raster: D3D12_RASTERIZER_DESC,
    flags: D3D12_PIPELINE_STATE_FLAGS,
    sample_mask: u32,
    depth_bounds: bool,
    name: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    #[repr(C)]
    struct Stream<D> {
        flags: Sub<D3D12_PIPELINE_STATE_FLAGS>,
        root: Sub<*mut std::ffi::c_void>,
        ms: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        blend: Sub<D3D12_BLEND_DESC>,
        mask: Sub<u32>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D>,
        targets: Sub<D3D12_RT_FORMAT_ARRAY>,
        dsv: Sub<DXGI_FORMAT>,
        samples: Sub<DXGI_SAMPLE_DESC>,
        topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
    }
    let build = |depth: Sub<_>| {
        let mut stream = Stream {
            flags: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS, flags),
            root: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
                root.as_raw(),
            ),
            ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, ms),
            ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps),
            blend: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND,
                host_blend(&g.blend, &g.targets),
            ),
            mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, sample_mask),
            raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, raster),
            depth,
            targets: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
                g.targets,
            ),
            dsv: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
                g.depth_format,
            ),
            samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, g.samples),
            topology: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            ),
        };
        stream_pipeline(device, &mut stream, name, "mesh")
    };
    if depth_bounds {
        let mut stream = Stream {
            flags: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS, flags),
            root: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
                root.as_raw(),
            ),
            ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, ms),
            ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps),
            blend: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND,
                host_blend(&g.blend, &g.targets),
            ),
            mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, sample_mask),
            raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, raster),
            depth: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1,
                g.depth1(),
            ),
            targets: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
                g.targets,
            ),
            dsv: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
                g.depth_format,
            ),
            samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, g.samples),
            topology: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            ),
        };
        stream_pipeline(device, &mut stream, name, "mesh")
    } else {
        build(Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL,
            g.depth,
        ))
    }
}

/// The bytes of shader code (none for an absent stage).
fn code_bytes(code: &D3D12_SHADER_BYTECODE) -> Vec<u8> {
    if code.pShaderBytecode.is_null() {
        return Vec::new();
    }
    // SAFETY: a translation's own bytes, alive while its shader is.
    unsafe { std::slice::from_raw_parts(code.pShaderBytecode.cast::<u8>(), code.BytecodeLength) }
        .to_vec()
}

/// A DXGI device error alone cannot identify its cause.
fn root_failure(code: windows::core::HRESULT) {
    if super::blobs::fatal_error(code) {
        super::blobs::COMPILER_FAILURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        tracing::error!(
            error = ?code,
            "fatal driver or memory error building a root signature. Check the removal reason and DRED. For failures during shader builds try fewer workers (JAXE_PRELOAD_THREADS=4)"
        );
    }
}

fn root_signature(
    device: &ID3D12Device,
    params: &[D3D12_ROOT_PARAMETER1],
    samplers: &[D3D12_STATIC_SAMPLER_DESC],
    compute: bool,
) -> windows::core::Result<(ID3D12RootSignature, Vec<u8>)> {
    let input = if compute {
        D3D12_ROOT_SIGNATURE_FLAG_NONE
    } else {
        D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT
    };
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: windows::Win32::Graphics::Direct3D12::D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: samplers.len() as u32,
                pStaticSamplers: samplers.as_ptr(),
                Flags: input
                    | D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
                    | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED,
            },
        },
    };
    // SAFETY: the description points at live arrays; the blob is read in
    // full before it is released.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        let mut error: Option<ID3DBlob> = None;
        if let Err(e) = D3D12SerializeVersionedRootSignature(&desc, &mut blob, Some(&mut error)) {
            if let Some(error) = error {
                let text = std::slice::from_raw_parts(
                    error.GetBufferPointer().cast::<u8>(),
                    error.GetBufferSize(),
                );
                tracing::warn!(
                    "host root signature: not serialized: {}",
                    String::from_utf8_lossy(text)
                );
            }
            return Err(e);
        }
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        let _permit = super::compile::driver();
        Ok((device.CreateRootSignature(0, bytes)?, bytes.to_vec()))
    }
}

#[test]
#[ignore = "isolated process, D3D12 and JAXE_TEST_SHADER_CACHE"]
fn polaris_pipeline_creates_compute_unpack_and_indirect_signatures() {
    crate::shader_replace::open().unwrap();
    let h = host().unwrap();
    crate::barriers::legacy::enable(&h.device);
    jaxe_shader::emit::set_polaris();
    check_compat_pipelines();
}

#[test]
#[ignore = "isolated process, D3D12 and JAXE_TEST_SHADER_CACHE"]
fn rx5000_enhanced_barriers_use_emulation_and_ray_misses() {
    crate::shader_replace::open().unwrap();
    let _h = host().unwrap();
    assert!(!crate::barriers::legacy::enabled());
    jaxe_shader::emit::set_rdna1(false, true, true, false);
    crate::mesh_emu::set_rdna1(8192, true);
    check_compat_pipelines();
}

#[test]
#[ignore = "isolated process, D3D12 and JAXE_TEST_SHADER_CACHE"]
fn rx5000_legacy_barriers_keep_low_memory_serial_mesh() {
    crate::shader_replace::open().unwrap();
    let h = host().unwrap();
    crate::barriers::legacy::enable(&h.device);
    jaxe_shader::emit::set_rdna1(false, true, true, false);
    crate::mesh_emu::set_rdna1(4096, true);
    assert_eq!(crate::mesh_emu::pairs::mode(), crate::mesh_emu::pairs::Mode::Off);
    check_compat_pipelines();
}

#[test]
#[ignore = "isolated D3D12 process with JAXE_TEST_SHADER_CACHE and matching pipeline catalog"]
fn shop_mesh_replays_with_simulated_gre() {
    crate::shader_replace::open().unwrap();
    host().unwrap();
    let name = "AMD Radeon RX 7900 GRE";
    jaxe_shader::emit::set_host_rdna3(0x744c, name);
    let trials = MeshTrials::for_adapter(Some((0x1002, 0x744c)), name, false, false);
    assert!(MESH_TRIALS.set(trials).is_ok());
    let enabled = match std::env::var("JAXE_RDNA3_SHOP_BARRIER").as_deref() {
        Err(_) | Ok("auto" | "1") => true,
        Ok("0") => false,
        _ => panic!("run with the default, auto, 1 or 0"),
    };
    check_shop_mesh(enabled);
}

#[test]
#[ignore = "isolated RX 9070 XT process with JAXE_TEST_SHADER_CACHE and matching pipeline catalog"]
fn shop_mesh_replays_on_native_rdna4_without_ordering() {
    crate::shader_replace::open().unwrap();
    assert_eq!(host().unwrap().adapter_ids(), Some((0x1002, 0x7550)));
    check_shop_mesh(false);
}

#[cfg(test)]
fn check_shop_mesh(enabled: bool) {
    use super::{blobs, created};
    use crate::barriers::MeshCall;
    use std::sync::atomic::Ordering::Relaxed;
    jaxe_core::logging::init();
    let host = host().unwrap();
    // Point successive isolated runs at the same disposable folder to test
    // toggling the barrier with exactly the same driver blobs.
    if let Some(cache) = std::env::var_os("JAXE_TEST_SHOP_CACHE") {
        blobs::use_pipeline_cache(cache.into());
    }
    let path = std::path::PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap());
    let data = std::fs::read(&path).unwrap();
    let mut shaders = created::ListedShaders::new(&data);
    let catalog = std::fs::read(path.with_file_name("created-pipelines.bin")).unwrap();
    let (records, _) = created::parse(&catalog);
    let list = host.new_list().unwrap();
    for (mesh, pixel, target) in [
        ("04b9be3756e8f41c", "1af4a50c7fb40c97", true),
        ("a03ded4df6fa7f8e", "1af4a50c7fb40c97", false),
        ("ba8d52f4ea1a1bac", "b37565055f2f7d3b", false),
    ] {
        let pair = [
            shaders.resolve("mesh", mesh).unwrap(),
            shaders.resolve("pixel", pixel).unwrap(),
        ];
        let mut checked = 0;
        let loaded = blobs::LOADED.load(Relaxed);
        for recipe in records.iter().filter(|r| {
            r.shaders.len() == 2 && pair.iter().all(|s| {
                r.shaders.iter().any(|(stage, hash)| *stage == s.stage && *hash == s.hash)
            })
        }) {
            let g = recipe.graphics().unwrap();
            for quad in [false, true] {
                let p = HostPipeline::new(&pair, Some(&g), quad).unwrap();
                assert!(p.mesh && p.mesh_emu.is_none());
                let expected = enabled && target;
                let order = if expected { MeshOrder::ShopDirect } else { MeshOrder::Off };
                assert_eq!(p.mesh_order, order, "{}", p.name);
                for _ in 0..2 {
                    assert_eq!(p.mesh_order.record(&list, MeshCall::Direct, &p.name), expected);
                }
                assert!(!p.mesh_order.record(&list, MeshCall::indirect(12, 1, false), &p.name));
                checked += 1;
            }
        }
        assert!(checked > 0, "missing recipes for {mesh} / {pixel}");
        let hits = blobs::LOADED.load(Relaxed) - loaded;
        eprintln!("{mesh} / {pixel} checked {checked} pipelines, {hits} cached, ordered={}", enabled && target);
    }
    // The catalog has no live descriptor heaps. Submit only the barriers.
    list.close();
    host.execute(&[&list]);
    assert_eq!(host.log_messages(), None);
    // SAFETY: the device is live and the submission has finished.
    unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
    blobs::finish_precompile().unwrap();
}

#[test]
#[ignore = "isolated AMD D3D12 process with default or auto and JAXE_TEST_SHADER_CACHE"]
fn auto_mesh_replays_with_simulated_rdna3_and_native_controls() {
    crate::shader_replace::open().unwrap();
    host().unwrap();
    assert!(matches!(std::env::var("JAXE_RDNA3_WAXMAN").as_deref(), Err(_) | Ok("auto")));
    assert!(std::env::var_os("JAXE_MESH_COMPUTE").is_none());
    jaxe_shader::emit::set_host_rdna3(0x744c, "AMD Radeon RX 7900 XT");
    check_reported_mesh();
}

#[test]
#[ignore = "isolated process, RDNA3, JAXE_MESH_COMPUTE=reported and JAXE_TEST_SHADER_CACHE"]
fn reported_mesh_builds_as_compute_beside_native_mesh_pipelines() {
    crate::shader_replace::open().unwrap();
    host().unwrap();
    check_reported_mesh();
}

#[cfg(test)]
fn check_reported_mesh() {
    assert!(jaxe_shader::emit::mesh_compute_enabled());
    assert!(!jaxe_shader::emit::emulate_mesh());
    let data = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = data.strip_prefix(b"VICPSHD1").unwrap();
    let mut samples = HashMap::new();
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, tail) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = tail;
        samples.insert(blake3::hash(input).to_hex()[..16].to_owned(), input);
    }
    let mut state = GraphicsState::default();
    state.depth_format = DXGI_FORMAT_D32_FLOAT;
    state.targets.NumRenderTargets = 1;
    state.targets.RTFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    state.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    let build = |mesh: &str, pixel: &str| {
        let stages = [super::shader("mesh", samples[mesh]), super::shader("pixel", samples[pixel])];
        HostPipeline::new(&stages, Some(&state), false)
            .unwrap_or_else(|| panic!("refused {mesh} / {pixel}"))
    };
    let made = build("4e12d1e7c112dfc2", "a5650efaef2741c6");
    let emu = made.mesh_emu.as_ref().expect("the reported mesh as compute");
    assert!(emu.cs_base_param.is_some() && !emu.indexed && !emu.pair_safe);
    for (mesh, pixel) in [
        ("38ad582f523fd7cf", "d42a2d8a9d2c954a"),
        ("b09233175cb86373", "7fcfaebb1382fdc9"),
    ] {
        assert!(build(mesh, pixel).mesh_emu.is_none(), "{mesh}");
    }
    // Every group of the largest dispatch is drawn, in as many passes as it takes.
    let scratch = crate::mesh_emu::Scratch::get().expect("mesh scratch");
    let cap = scratch.draw_capacity(emu.info.group_bytes(), false);
    let passes = scratch.passes(cap);
    eprintln!("bytes a group {} groups a pass {cap} passes {passes}", emu.info.group_bytes());
    assert!((cap & !3) * passes >= 65_535);
}

#[cfg(test)]
fn check_legacy_device(card: crate::legacy_gpu::Card, bary: bool) {
    crate::shader_replace::open().unwrap();
    let _h = host().unwrap();
    assert!(!crate::barriers::legacy::enabled());
    crate::host::simulate_legacy_gpu(card, bary, false);
    assert!(jaxe_shader::emit::legacy_gpu() && jaxe_shader::emit::ray_misses());
    assert_eq!(jaxe_shader::emit::triangle_weights(), !bary);
    assert_eq!(jaxe_shader::emit::polaris(), card == crate::legacy_gpu::Card::Vega);
    assert_eq!(crate::mesh_emu::pairs::mode(), crate::mesh_emu::pairs::Mode::Off);
    check_compat_pipelines();
}

#[test]
#[ignore = "isolated non-Intel D3D12 process, replacement pack and JAXE_TEST_SHADER_CACHE"]
fn intel_missing_barycentrics_creates_mesh_and_pixel_pipelines() {
    crate::shader_replace::open().unwrap();
    crate::host::intel::simulate(0x56a0, false, false, false);
    assert!(!crate::barriers::legacy::enabled());
    assert!(jaxe_shader::emit::emulate_mesh() && jaxe_shader::emit::triangle_weights());
    assert!(!jaxe_shader::emit::polaris());
    check_compat_pipelines();
}

#[test]
#[ignore = "isolated non-Intel mesh-capable D3D12 process, replacement pack and JAXE_TEST_SHADER_CACHE"]
fn intel_battlemage_binds_consecutive_native_mesh_pipelines_and_closes() {
    crate::shader_replace::open().unwrap();
    crate::host::intel::simulate(0xe20b, false, true, true);
    assert!(!jaxe_shader::emit::emulate_mesh());
    let data = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = data.strip_prefix(b"VICPSHD1").unwrap();
    let mut samples = HashMap::new();
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, tail) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = tail;
        samples.insert(blake3::hash(input).to_hex()[..16].to_owned(), input);
    }
    let mut state = GraphicsState::default();
    state.depth_format = DXGI_FORMAT_D32_FLOAT;
    state.targets.NumRenderTargets = 1;
    state.targets.RTFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    state.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    let ms = super::shader("mesh", samples["38ad582f523fd7cf"]);
    let ps = super::shader("pixel", samples["d42a2d8a9d2c954a"]);
    let p = HostPipeline::new(&[ms, ps], Some(&state), false).unwrap();
    assert!(p.mesh && p.mesh_emu.is_none());
    let list = host().unwrap().new_list().unwrap();
    list.keep(&p.pso);
    for _ in 0..2 {
        let pending = crate::host::intel::PendingMesh::new(&p.pso, p.depth_bias).unwrap();
        let _binding = pending.begin(&list);
    }
    list.close();
}

#[test]
#[ignore = "isolated D3D12 process, replacement pack and JAXE_TEST_SHADER_CACHE"]
fn pascal_mesh_and_missing_barycentrics_create_pipelines() {
    check_legacy_device(crate::legacy_gpu::Card::Pascal, false);
}

#[test]
#[ignore = "isolated D3D12 process, replacement pack and JAXE_TEST_SHADER_CACHE"]
fn pascal_mesh_preserves_native_barycentrics() {
    check_legacy_device(crate::legacy_gpu::Card::Pascal, true);
}

#[test]
#[ignore = "isolated D3D12 process, replacement pack and JAXE_TEST_SHADER_CACHE"]
fn vega_uses_wave64_compatible_replacements() {
    check_legacy_device(crate::legacy_gpu::Card::Vega, false);
}

#[test]
#[ignore = "isolated D3D12 process with native mesh, replacement pack and JAXE_TEST_SHADER_CACHE"]
fn turing_gtx_replaces_rays_but_keeps_mesh_native() {
    check_legacy_device(crate::legacy_gpu::Card::TuringGtx, true);
}

#[test]
#[ignore = "isolated D3D12 process, replacement pack and JAXE_TEST_SHADER_CACHE"]
fn polaris_experimental_keeps_legacy_barriers_with_exact_barycentrics() {
    crate::shader_replace::open().unwrap();
    let h = host().unwrap();
    crate::barriers::legacy::enable(&h.device);
    crate::host::simulate_legacy_gpu(crate::legacy_gpu::Card::Polaris, false, true);
    assert!(jaxe_shader::emit::polaris() && jaxe_shader::emit::triangle_weights());
    assert_eq!(crate::mesh_emu::pairs::mode(), crate::mesh_emu::pairs::Mode::Off);
    check_compat_pipelines();
}

#[cfg(test)]
fn check_compat_pipelines() {
    if !jaxe_shader::emit::rdna1() {
        jaxe_shader::emit::set_host_native_16bit(false);
        jaxe_shader::emit::set_host_rdna(false);
    }
    jaxe_shader::emit::set_host_rdna2(false);
    let emulation = jaxe_shader::emit::emulate_mesh();
    if emulation {
        crate::mesh_emu::Scratch::get().expect("indirect preparation and signatures");
    }
    let pairs = [
        ("0a2ea81ca59d6510", "19acd330dacc8f32"),
        ("0a2ea81ca59d6510", "4b3d2c8f7a15e7a1"),
        ("29f7805ffefc2e63", "19acd330dacc8f32"),
        ("29f7805ffefc2e63", "4b3d2c8f7a15e7a1"),
        ("38ad582f523fd7cf", "d42a2d8a9d2c954a"),
        ("3a087a87f2a2ad3c", "89069e131eabee03"),
        ("45f081396c2c59ba", "59b1ba494f18c894"),
        ("7972997d15fd9e69", "9f14b72117e2abec"),
        ("0cbe6b2ee9a43fc6", "8ba01719b71d1d35"),
        ("59874b28fd64363d", "43e24028d4a1faef"),
        ("72da0ba1efaec1e0", "f337b57e3bff37d6"),
        ("2475023fb5517763", "fbea37db116d7554"),
        ("df0816d7d5f1f1a2", "566d495fd1b1fbd6"),
        ("7984977f257b22a1", "f02a614d42acda00"),
        ("ba7d59cbdc728d60", "9a983320ff30370d"),
        ("5fd6ab0653f0f0b7", "2961e769455ec832"),
    ];
    let rays = [
        "0873f80dd84a3c5c", "32ed072b9f845048", "3592426e3e9142d8",
        "36f04a4ed0ad1d9b", "b58eb3ca6ee46427", "f22a76fcb967ee59", "f607780aa8e502d0",
    ];
    let lighting: Vec<_> = crate::shader_replace::POLARIS_MISSES.lines().collect();
    let data = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = data.strip_prefix(b"VICPSHD1").unwrap();
    let mut samples = HashMap::new();
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, tail) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = tail;
        let key = blake3::hash(input).to_hex();
        let id = &key[..16];
        if id == crate::lighting_probe::guard::TEMPORAL || rays.contains(&id) || lighting.contains(&id) || pairs.iter().any(|&(ms, ps)| id == ms || id == ps) {
            samples.insert(id.to_owned(), input);
        }
    }

    if jaxe_shader::emit::rdna1() && std::env::var("JAXE_MOTION_DENOISE").as_deref() == Ok("spatial") {
        let temporal = crate::lighting_probe::guard::TEMPORAL;
        let shader = super::shader("compute", samples[temporal]);
        let t = shader.translated().expect("RX 5000 diffuse temporal pass");
        assert!(t.replaced);
        let p = HostPipeline::new(&[shader], None, false).expect("RX 5000 spatial lighting PSO");
        assert!(!p.stages[0].plan.structures);
    }
    // Test the final choice with the shipping replacement folder open, not
    // just the translator. A replacement can reintroduce acceleration structures.
    for hash in rays.into_iter().chain(lighting.iter().copied()) {
        let shader = super::shader("compute", samples[hash]);
        let t = shader.translated().expect("Polaris ray fallback");
        assert_eq!(t.replaced, lighting.contains(&hash), "{hash}");
        assert!(
            !t.host.root_srvs.iter().copied().any(jaxe_shader::emit::sites::is_rtas_slot),
            "{hash}"
        );
        assert!(!crate::shader_replace::heap_structures(hash));
        let p = HostPipeline::new(&[shader], None, false)
            .unwrap_or_else(|| panic!("refused Polaris compute fallback {hash}"));
        assert!(!p.stages[0].plan.structures, "{hash}");
        assert!(!p.stages[0].plan.memory, "{hash}");
    }

    let mut state = GraphicsState::default();
    state.depth_format = DXGI_FORMAT_D32_FLOAT;
    state.targets.NumRenderTargets = 1;
    state.targets.RTFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    state.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    let mut eligible = 0;
    let mut indexed = 0;
    for (mesh, pixel) in pairs {
        let ms = super::shader("mesh", samples[mesh]);
        let ps = super::shader("pixel", samples[pixel]);
        let pipeline = HostPipeline::new(&[ms, ps], Some(&state), false)
            .unwrap_or_else(|| panic!("refused {mesh} / {pixel}"));
        if !emulation {
            assert!(pipeline.mesh_emu.is_none());
            continue;
        }
        let emu = pipeline.mesh_emu.as_ref().unwrap();
        indexed += usize::from(emu.indexed);
        let safe = emu.pair_safe;
        if safe {
            assert!(crate::mesh_emu::pairs::audited(mesh, pixel));
            eligible += 1;
        }
        assert!(!emu.reuse_bindings || crate::mesh_emu::fast_mesh());
        if !cfg!(feature = "diagnostics") && crate::mesh_emu::fast_mesh() && safe {
            assert!(emu.reuse_bindings, "{mesh}/{pixel}");
        }
        eprintln!("mesh pair {mesh}/{pixel} eligible={safe} indexed={} reuse={} bytes={}",
            emu.indexed, emu.reuse_bindings, emu.info.group_bytes());
    }
    eprintln!("indexed pipelines {indexed}");
    assert_eq!(indexed > 0, crate::mesh_emu::fast_mesh());
    assert_eq!(eligible, if emulation { 8 } else { 0 }, "audited shader pairs changed");
}

#[test]
#[ignore = "isolated Radeon D3D12 process, fixed-parity pack and JAXE_TEST_SHADER_CACHE"]
fn rt_off_indirect_reaches_both_gather_pipelines() {
    // Exercise both the loader and the pipeline consumer. Restart per mode
    // because shader replacement and the RT setting are process globals.
    match std::env::var("JAXE_TEST_SCREEN_TIER").as_deref() {
        Ok("high") => crate::frame_work::select_screen_lighting("high"),
        Ok("medium") => crate::frame_work::select_screen_lighting("medium"),
        Ok("low") => crate::frame_work::select_screen_lighting("low"),
        _ => {}
    }
    crate::shader_replace::open().unwrap();
    let _host = host().unwrap();
    let active = std::env::var("JAXE_TEST_EXPECT_INDIRECT").as_deref() == Ok("1");
    let root = std::path::PathBuf::from(std::env::var_os("JAXE_SHADER_REPLACE").unwrap());
    let pack = if std::env::var("JAXE_RADEON_LIGHTING").as_deref() == Ok("1") {
        root.join("radeon-lighting/finalgather-static")
    } else {
        root.join("fast-cs")
    };
    let mut ids = vec!["2dc364df5d3278b8", "940c2635dc1312f4"];
    let data = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = data.strip_prefix(b"VICPSHD1").unwrap();
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, tail) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = tail;
        let key = blake3::hash(input).to_hex();
        let id = &key[..16];
        let Some(index) = ids.iter().position(|&x| x == id) else { continue };
        let name = format!("{id}.compute.dxil");
        let base = std::fs::read(pack.join(&name)).unwrap();
        let single = jaxe_core::config::driving().radeon;
        let expected = if active || single {
            let hash = blake3::hash(&base).to_hex();
            let folder = if !active {
                "gather-single"
            } else if std::env::var("JAXE_TEST_EXPECT_WORLD").as_deref() == Ok("1") {
                "rt-off-world"
            } else {
                "rt-off-indirect"
            };
            std::fs::read(pack.join(folder).join(&hash[..16]).join(name)).unwrap()
        } else {
            base
        };
        let shader = super::shader("compute", input);
        let pipeline = HostPipeline::new(&[shader], None, false).expect(id);
        let stage = &pipeline.stages[0];
        let t = stage.translated();
        assert!(t.replaced, "{id}");
        assert_eq!(blake3::hash(&t.host.dxil), blake3::hash(&expected), "{id}");
        assert!(!stage.plan.structures && !stage.heap_structures, "{id}");
        println!("gather={id} indirect={active} pipeline=ok");
        ids.swap_remove(index);
        if ids.is_empty() {
            return;
        }
    }
    panic!("missing gather samples {ids:?}");
}

#[test]
#[ignore = "isolated D3D12 process, JAXE_TEST_SHADER_CACHE and matching DXIL validator"]
fn eligible_cached_pixel_shader_validates_and_builds_a_graphics_pipeline() {
    use crate::mip_samples::{OFFSET, requested, selected};
    use jaxe_shader::{Container, FourCC, HwStage};
    use jaxe_shader::emit::{self, host::{Host, stub_vs}, validator::Validator};
    crate::shader_replace::open().unwrap();
    crate::host::host().unwrap();
    crate::descriptor::host::probe_view_limit();
    let adapter = Host::new().unwrap();
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    let data = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = data.strip_prefix(b"VICPSHD1").unwrap();
    let mut matched = std::collections::BTreeSet::new();
    let goal = std::env::var("JAXE_TEST_FEEDBACK_COUNT").ok().and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1).clamp(1, 8);
    if goal > 1 {
        assert!(requested(), "multi-program run requires active feedback");
    }
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, next) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = next;
        let digest = blake3::hash(input).to_hex();
        let hash = &digest[..16];
        if requested() && !selected(hash) { continue; }
        let container = Container::parse(input).unwrap();
        let Some(part) = container.part(FourCC::DXIL) else { continue };
        let Ok(programs) = jaxe_shader::native_programs(part.data) else { continue };
        if !programs.iter().any(|p| p.stage == HwStage::Ps) { continue; }
        let slot = emit::heap_view_slot() + OFFSET;
        let Ok(mut counted) = emit::translate_with_mip_counters(input, slot) else { continue };
        let regular = emit::translate(input).unwrap();
        assert_ne!(counted.dxil, regular.dxil);
        if requested() {
            let shader = super::shader("pixel", input);
            let used = shader.translated().unwrap();
            assert!(!used.replaced);
            assert_eq!(blake3::hash(&used.host.dxil), blake3::hash(&counted.dxil));
        }
        validator.validate(&mut counted.dxil).unwrap();
        adapter.pipeline(&stub_vs(&counted).unwrap(), &counted).unwrap();
        matched.insert(hash.to_owned());
        println!("eligible pixel shader {hash}");
        if matched.len() == goal { return; }
    }
    panic!("no eligible pixel shader");
}

#[test]
#[ignore = "isolated D3D12 process with shader and pipeline records"]
fn replay_rx570_first_refused_pair() {
    use super::created;
    jaxe_core::logging::init();
    crate::shader_replace::open().unwrap();
    let h = host().unwrap();
    if std::env::var_os("JAXE_TEST_POLARIS").is_some() {
        crate::barriers::legacy::enable(&h.device);
        jaxe_shader::emit::set_polaris();
        jaxe_shader::emit::set_host_native_16bit(false);
        jaxe_shader::emit::set_host_rdna(false);
        jaxe_shader::emit::set_host_rdna2(false);
    }
    let path = std::path::PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap());
    let data = std::fs::read(&path).unwrap();
    let mut shaders = created::ListedShaders::new(&data);
    let catalog = std::fs::read(path.with_file_name("created-pipelines.bin")).unwrap();
    let (records, _) = created::parse(&catalog);
    let pair = [
        shaders.resolve("vertex", "dfafaf385b2f94e8").unwrap(),
        shaders.resolve("pixel", "06295fb1d1aefb78").unwrap(),
    ];
    let mut seen = 0;
    let mut failed = 0;
    for r in records.iter().filter(|r| {
        r.shaders.len() == 2
            && pair.iter().all(|s| {
                r.shaders
                    .iter()
                    .any(|(stage, hash)| *stage == s.stage && *hash == s.hash)
            })
    }) {
        let g = r.graphics().unwrap();
        let p = HostPipeline::new(&pair, Some(&g), false);
        seen += 1;
        if p.is_none() {
            failed += 1;
        }
    }
    eprintln!(
        "polaris={} checked={seen} failed={failed}",
        jaxe_shader::emit::polaris()
    );
    assert!(seen > 0);
    assert_eq!(failed, 0);
}
