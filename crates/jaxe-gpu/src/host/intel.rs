//! Native Windows only. Host creation is the one writer, after device selection
//! and before shader preparation. Enumerating an adapter cannot opt it in.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Family {
    Alchemist,
    Battlemage,
    Integrated,
}

fn family(desc: &DXGI_ADAPTER_DESC1, luid: (u32, i32), uma: Option<bool>, wine: bool) -> Option<Family> {
    if wine
        || desc.VendorId != 0x8086
        || (desc.AdapterLuid.LowPart, desc.AdapterLuid.HighPart) != luid
        || software_adapter(desc)
        || desc.Flags & DXGI_ADAPTER_FLAG_REMOTE.0 as u32 != 0
    {
        return None;
    }
    // PCI IDs from the Intel DRM device tables. Confirm the architecture
    // independently. Never infer UMA from a name or the size of the carve-out.
    match (desc.DeviceId, uma?) {
        (0x5690..=0x5697 | 0x56a0..=0x56a6 | 0x56b0..=0x56b3 | 0x56ba..=0x56bf, false) => {
            Some(Family::Alchemist)
        }
        (0xe202 | 0xe209 | 0xe20b..=0xe20d | 0xe210..=0xe212 | 0xe216 | 0xe220..=0xe223, false) => {
            Some(Family::Battlemage)
        }
        (
            0x7d40
            | 0x7d41
            | 0x7d45
            | 0x7d51
            | 0x7d55
            | 0x7d60
            | 0x7d67
            | 0x7dd1
            | 0x7dd5
            | 0xb640
            | 0x6420
            | 0x64a0
            | 0x64b0
            | 0xb080..=0xb087
            | 0xb08f
            | 0xb090
            | 0xb0a0
            | 0xb0a1
            | 0xb0b0,
            true,
        ) => Some(Family::Integrated),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
struct Features {
    sm66: bool,
    waves: (u32, u32),
    mesh: bool,
    bary: bool,
    dxr11: bool,
}

fn features(device: &ID3D12Device) -> Option<Features> {
    macro_rules! read {
        ($feature:ident, $ty:ident $(, $field:ident = $value:expr)?) => {{
            let mut data = $ty { $($field: $value,)? ..Default::default() };
            // SAFETY: each call pairs its feature with the corresponding data type.
            unsafe {
                device.CheckFeatureSupport($feature, (&raw mut data).cast(), size_of_val(&data) as u32)
            }.ok()?;
            data
        }};
    }
    let sm = read!(
        D3D12_FEATURE_SHADER_MODEL,
        D3D12_FEATURE_DATA_SHADER_MODEL,
        HighestShaderModel = D3D_SHADER_MODEL_6_6
    );
    let wave = read!(D3D12_FEATURE_D3D12_OPTIONS1, D3D12_FEATURE_DATA_D3D12_OPTIONS1);
    let bary = read!(D3D12_FEATURE_D3D12_OPTIONS3, D3D12_FEATURE_DATA_D3D12_OPTIONS3);
    let rt = read!(D3D12_FEATURE_D3D12_OPTIONS5, D3D12_FEATURE_DATA_D3D12_OPTIONS5);
    let mesh = read!(D3D12_FEATURE_D3D12_OPTIONS7, D3D12_FEATURE_DATA_D3D12_OPTIONS7);
    Some(Features {
        sm66: sm.HighestShaderModel.0 >= D3D_SHADER_MODEL_6_6.0 && wave.WaveOps.as_bool(),
        waves: (wave.WaveLaneCountMin, wave.WaveLaneCountMax),
        bary: bary.BarycentricsSupported.as_bool(),
        dxr11: rt.RaytracingTier.0 >= D3D12_RAYTRACING_TIER_1_1.0,
        mesh: mesh.MeshShaderTier != D3D12_MESH_SHADER_TIER_NOT_SUPPORTED,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Policy {
    family: Family,
    emulate: bool,
    private_lists: bool,
    mesh_rest: bool,
    serial_rt: bool,
}

fn choose(
    family: Family,
    features: Features,
    mode: Option<&str>,
    setting: impl Fn(&str) -> Option<String>,
) -> Option<Policy> {
    // Keep strict as an alias for existing profiles. Hardware and feature
    // support decide which safeguards apply, including on an unset mode.
    if !matches!(
        mode.unwrap_or("auto").trim().to_ascii_lowercase().as_str(),
        "auto" | "1" | "on" | "strict"
    ) {
        return None;
    }
    let (min, max) = features.waves;
    if !features.sm66 || !(1..=32).contains(&min) || max < 32 {
        return None;
    }
    let enabled = |name| setting(name).is_none_or(|v| v.trim() == "1");
    let emulate = (!features.mesh || !features.bary) && enabled("JAXE_INTEL_MESH_FALLBACK");
    let b = family == Family::Battlemage;
    Some(Policy {
        family,
        emulate,
        private_lists: b && enabled("JAXE_INTEL_PRIVATE_LISTS"),
        mesh_rest: b && !emulate && features.mesh && enabled("JAXE_INTEL_MESH_REST"),
        serial_rt: b && features.dxr11,
    })
}

struct Active {
    policy: Policy,
    rest: Option<ID3D12PipelineState>,
}

static ACTIVE: OnceLock<Active> = OnceLock::new();

pub(super) fn init(device: &ID3D12Device, desc: &DXGI_ADAPTER_DESC1, uma: Option<bool>) {
    // SAFETY: read the identity of the selected, live device.
    let luid = unsafe { device.GetAdapterLuid() };
    let id = desc.DeviceId;
    let Some(family) = family(desc, (luid.LowPart, luid.HighPart), uma, on_wine()) else {
        tracing::info!(id, ?uma, "Intel GPU outside native Windows profiles");
        return;
    };
    let Some(features) = features(device) else {
        tracing::warn!(id, "Intel GPU feature query failed, using standard renderer");
        return;
    };
    let mode = std::env::var("JAXE_INTEL_COMPAT").ok();
    let policy = choose(family, features, mode.as_deref(), |key| std::env::var(key).ok());
    tracing::info!(id, ?uma, ?features, ?policy, "Intel GPU compatibility");
    let Some(policy) = policy else { return };
    activate(device, desc, features, policy);
}

fn activate(device: &ID3D12Device, desc: &DXGI_ADAPTER_DESC1, features: Features, policy: Policy) {
    if policy.emulate {
        crate::barriers::legacy::probe_raster(device);
        apply_mesh(features, (desc.DedicatedVideoMemory >> 20) as u64);
    }
    let rest = if policy.mesh_rest {
        match vertex_pipeline(device) {
            Ok(pso) => Some(pso),
            Err(error) => {
                tracing::warn!(%error, "Intel mesh state reset unavailable");
                None
            }
        }
    } else {
        None
    };
    assert!(
        ACTIVE.set(Active { policy, rest }).is_ok(),
        "one D3D12 host per process"
    );
}

// The existing triangle-weight path inserts a GS after a vertex stage. A
// native mesh stage cannot feed a GS. Use compute + vertex for that case too.
// set_legacy_gpu includes both choices and ray support in the shader cache key.
fn apply_mesh(features: Features, mb: u64) {
    let rt = features.dxr11
        && !crate::frame_work::ray_setting().is_some_and(|v| v.trim().eq_ignore_ascii_case("off"));
    jaxe_shader::emit::set_legacy_gpu(true, features.bary, false, rt);
    crate::mesh_emu::set_legacy(mb);
}

pub(super) fn background_off(setting: Option<&str>) -> bool {
    setting.map_or_else(
        || ACTIVE.get().is_some() && std::env::var_os("JAXE_D3D_BG_IDLE").is_none(),
        |v| v.trim() == "0",
    )
}

pub(crate) fn enabled() -> bool {
    ACTIVE.get().is_some()
}
pub(crate) fn shared_memory() -> bool {
    ACTIVE
        .get()
        .is_some_and(|a| a.policy.family == Family::Integrated)
}
pub(crate) fn private_lists() -> bool {
    ACTIVE.get().is_some_and(|a| a.policy.private_lists)
}
pub(crate) fn serial_rt() -> bool {
    ACTIVE.get().is_some_and(|a| a.policy.serial_rt)
}
fn mesh_rest() -> Option<&'static ID3D12PipelineState> {
    ACTIVE.get()?.rest.as_ref()
}

/// Never drawn. Give the list a conventional graphics PSO between mesh
/// dispatches without changing targets, root bindings or resource state.
fn vertex_pipeline(device: &ID3D12Device) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::s;
    let vs = compile(PLANE_CORNERS, s!("corner"), s!("vs_5_1"))?;
    let root = root_signature_from_params(device, &[])?;
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(root)),
        VS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: vs.as_ptr().cast(),
            BytecodeLength: vs.len(),
        },
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    // SAFETY: the root signature and shader bytes outlive this synchronous call.
    let result = unsafe { device.CreateGraphicsPipelineState(&desc) };
    drop(std::mem::ManuallyDrop::into_inner(desc.pRootSignature));
    result
}

/// Bind only around the actual mesh command. A failed prepare drops the pending
/// binding without ever leaving a mesh PSO on the command list.
pub(crate) struct PendingMesh {
    pipeline: ID3D12PipelineState,
    bias: Option<[f32; 3]>,
    rest: &'static ID3D12PipelineState,
}

impl PendingMesh {
    pub(crate) fn new(pipeline: &ID3D12PipelineState, bias: Option<[f32; 3]>) -> Option<Self> {
        let rest = mesh_rest()?;
        Some(Self {
            pipeline: pipeline.clone(),
            bias,
            rest,
        })
    }

    pub(crate) fn begin(self, list: &HostList) -> MeshScope<'_> {
        // SAFETY: the open list retains the mesh pipeline until completion.
        // SetPipelineState resets dynamic depth bias, so it must follow here.
        unsafe {
            list.list.SetPipelineState(&self.pipeline);
            if let (Some(bias), Some(list9)) = (self.bias, &list.list9) {
                list9.RSSetDepthBias(bias[0], bias[1], bias[2]);
            }
        }
        MeshScope {
            list: &list.list,
            rest: self.rest,
        }
    }
}

pub(crate) struct MeshScope<'a> {
    list: &'a ID3D12GraphicsCommandList,
    rest: &'static ID3D12PipelineState,
}

impl Drop for MeshScope<'_> {
    fn drop(&mut self) {
        // SAFETY: the list is still recording and the host owns this PSO for life.
        unsafe { self.list.SetPipelineState(self.rest) };
    }
}

#[cfg(test)]
const NATIVE: Features = Features {
    sm66: true,
    waves: (16, 32),
    mesh: true,
    bary: true,
    dxr11: true,
};

#[cfg(test)]
fn adapter(id: u32) -> DXGI_ADAPTER_DESC1 {
    let mut desc = DXGI_ADAPTER_DESC1 {
        VendorId: 0x8086,
        DeviceId: id,
        DedicatedVideoMemory: 8 << 30,
        ..Default::default()
    };
    desc.AdapterLuid.LowPart = 17;
    desc
}

// Used only after creating the real control host, in isolated test processes.
// No runtime switch can substitute a vendor, a device or its feature results.
#[cfg(test)]
pub(crate) fn simulate(id: u32, uma: bool, bary: bool, dxr11: bool) {
    let h = host().unwrap();
    assert!(!enabled());
    let mut desc = adapter(id);
    if uma {
        desc.DedicatedVideoMemory = 128 << 20;
    }
    let family = family(&desc, (17, 0), Some(uma), false).unwrap();
    let features = Features {
        bary,
        dxr11,
        ..NATIVE
    };
    let policy = choose(family, features, None, |_| None).unwrap();
    activate(&h.device, &desc, features, policy);
}

#[test]
fn intel_profile_requires_matching_selected_hardware_and_architecture() {
    let mut d = adapter(0xe20b);
    let select = |d: &DXGI_ADAPTER_DESC1| family(d, (17, 0), Some(false), false);
    assert_eq!(select(&d), Some(Family::Battlemage));
    assert_eq!(select(&adapter(0x56a0)), Some(Family::Alchemist));
    assert_eq!(family(&d, (18, 0), Some(false), false), None);
    assert_eq!(family(&d, (17, 1), Some(false), false), None);
    assert_eq!(family(&d, (17, 0), None, false), None);
    assert_eq!(family(&d, (17, 0), Some(true), false), None);
    assert_eq!(family(&d, (17, 0), Some(false), true), None);
    for id in [0x7d55, 0x7d51, 0x64a0, 0xb080, 0xb0a0] {
        assert_eq!(
            family(&adapter(id), (17, 0), Some(true), false),
            Some(Family::Integrated)
        );
        assert_eq!(select(&adapter(id)), None);
    }
    for id in [0, 0xffff, 0x9a49, 0x56ff, 0xe2ff] {
        assert_eq!(select(&adapter(id)), None);
    }
    for flags in [DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ADAPTER_FLAG_REMOTE] {
        d.Flags = flags.0 as u32;
        assert_eq!(select(&d), None);
    }
    d.Flags = 0;
    for vendor in [0x1002, 0x10de, 0x1414, 0] {
        d.VendorId = vendor;
        assert_eq!(select(&d), None);
    }
}

#[test]
fn intel_missing_barycentrics_or_mesh_uses_fallback_only_with_required_features() {
    let pick = |f| choose(Family::Alchemist, f, None, |_| None);
    assert!(!pick(NATIVE).unwrap().emulate);
    let missing = Features {
        bary: false,
        ..NATIVE
    };
    assert!(pick(missing).unwrap().emulate);
    assert!(
        pick(Features {
            mesh: false,
            ..NATIVE
        })
        .unwrap()
        .emulate
    );
    assert!(
        pick(Features {
            waves: (8, 16),
            ..missing
        })
        .is_none()
    );
    assert!(
        pick(Features {
            sm66: false,
            ..missing
        })
        .is_none()
    );
    assert!(
        !choose(Family::Alchemist, missing, None, |_| Some("0".into()))
            .unwrap()
            .emulate
    );
}

#[test]
fn intel_automatic_guards_are_battlemage_only_and_independently_reversible() {
    for mode in ["0", "off", "unknown"] {
        assert!(choose(Family::Battlemage, NATIVE, Some(mode), |_| Some("1".into())).is_none());
    }
    for f in [Family::Alchemist, Family::Integrated, Family::Battlemage] {
        let b = f == Family::Battlemage;
        for mode in [None, Some("auto"), Some("1"), Some("on"), Some("strict")] {
            let p = choose(f, NATIVE, mode, |_| None).unwrap();
            assert_eq!((p.private_lists, p.mesh_rest, p.serial_rt), (b, b, b));
        }
        let opt_out = |name| {
            choose(f, NATIVE, None, |key| (key == name).then(|| "0".into())).unwrap()
        };
        let p = opt_out("JAXE_INTEL_PRIVATE_LISTS");
        assert_eq!((p.private_lists, p.mesh_rest, p.serial_rt), (false, b, b));
        let p = opt_out("JAXE_INTEL_MESH_REST");
        assert_eq!((p.private_lists, p.mesh_rest, p.serial_rt), (b, false, b));
    }
    let no_rt = Features {
        bary: false,
        dxr11: false,
        ..NATIVE
    };
    let p = choose(Family::Battlemage, no_rt, None, |_| None).unwrap();
    assert!(p.emulate && p.private_lists && !p.mesh_rest && !p.serial_rt);
}

#[test]
#[ignore = "isolated native D3D12 process on a non-Intel adapter, JAXE_INTEL_COMPAT=strict"]
fn intel_strict_on_control_has_no_effect() {
    let h = host().unwrap();
    // SAFETY: query the selected adapter, not an installed GPU by name.
    let d = unsafe { h.adapter.as_ref().unwrap().GetDesc1().unwrap() };
    assert_ne!(d.VendorId, 0x8086);
    assert!(!enabled() && !shared_memory() && !private_lists() && !serial_rt());
    assert!(mesh_rest().is_none());
    assert!(!background_off(None) && background_off(Some("0")));
    assert!(!jaxe_shader::emit::emulate_mesh());
}
