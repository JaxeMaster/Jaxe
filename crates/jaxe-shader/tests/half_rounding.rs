//! Whether a card's own f32 to half conversion rounds to nearest even for every f32, which the launcher's
//! `JAXE_SHADER_OPT` for NVIDIA relies on (`OPT_NATIVE_F16` without `OPT_F16_RNE`). D3D leaves the rounding to the
//! card. The shader runs all 2^32 inputs through the `fptrunc` the translation emits; it is ported from larp-dilih
//! `crates/larp-shader/src/emit/f16host_prove.hlsl` (GPL-3.0-or-later).
//!
//! `cargo test -p jaxe-shader --features host --test half_rounding -- --ignored --nocapture`
#![cfg(all(windows, feature = "host"))]

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

const GROUPS: u32 = 16_384;

/// 2^30 inputs a dispatch: 64 a thread, 1,024 threads a group.
const SHADER: &str = r#"
RWByteAddressBuffer result : register(u0);
cbuffer Case : register(b0) { uint base; };

uint to_nearest_even(uint x) {
    uint a = x & 0x7FFFFFFF;
    uint rebased = a - 0x38000000;
    uint normal = min((rebased + 0xFFF + ((rebased >> 13) & 1)) >> 13, 0x7C00);
    uint e = a >> 23;
    uint s = min(126 - e, 31);
    uint mant = e == 0 ? 0 : (a & 0x7FFFFF) | 0x800000;
    uint q = mant >> s;
    uint s1 = (s - 1) & 31;
    uint rest = (mant & ((1u << s1) - 1)) != 0 ? 1 : 0;
    uint denormal = q + (((mant >> s1) & 1) & (rest | (q & 1)));
    return (a < 0x38800000 ? denormal : normal) | ((x >> 16) & 0x8000);
}

[RootSignature("RootConstants(num32BitConstants=1, b0), UAV(u0)")]
[numthreads(1024, 1, 1)]
void main(uint3 group : SV_GroupID, uint index : SV_GroupIndex) {
    uint first = base + (group.x * 1024 + index) * 64;
    uint wrong = 0;
    for (uint k = 0; k < 64; k++) {
        uint x = first + k;
        uint host = (uint)asuint16((half)asfloat(x));
        bool nan = (x & 0x7FFFFFFF) > 0x7F800000;
        wrong += nan ? (host & 0x7FFF) <= 0x7C00 : host != to_nearest_even(x);
    }
    if (wrong != 0) result.InterlockedAdd(0, wrong);
    if (index == 0) result.InterlockedAdd(4, 1);
}
"#;

fn compile() -> Vec<u8> {
    let mut kits: Vec<_> = std::fs::read_dir(r"C:\Program Files (x86)\Windows Kits\10\bin")
        .unwrap()
        .map(|e| e.unwrap().path().join(r"x64\dxc.exe"))
        .filter(|p| p.exists())
        .collect();
    kits.sort();
    let dir = std::env::temp_dir().join(format!("jaxe-half-rounding-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("half.hlsl"), SHADER).unwrap();
    let done = std::process::Command::new(kits.pop().expect("the Windows SDK's dxc"))
        .args([
            "-T",
            "cs_6_6",
            "-E",
            "main",
            "-enable-16bit-types",
            "-Fo",
            "half.cso",
            "half.hlsl",
        ])
        .current_dir(&dir)
        .status()
        .unwrap();
    assert!(done.success(), "dxc");
    let bytes = std::fs::read(dir.join("half.cso")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    bytes
}

/// The inputs `adapter` rounds another way, `None` where it has no native 16-bit operations.
fn wrong_on(adapter: &IDXGIAdapter1, shader: &[u8]) -> windows::core::Result<Option<u32>> {
    // SAFETY: plain D3D12 calls with valid descriptions; everything the list uses outlives the wait below.
    unsafe {
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_12_0, &mut device)?;
        let device = device.unwrap();
        let mut native = D3D12_FEATURE_DATA_D3D12_OPTIONS4::default();
        let size = size_of_val(&native) as u32;
        device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS4, (&raw mut native).cast(), size)?;
        if !native.Native16BitShaderOpsSupported.as_bool() {
            return Ok(None);
        }
        let root: ID3D12RootSignature = device.CreateRootSignature(0, shader)?;
        let pipeline: ID3D12PipelineState =
            device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: shader.as_ptr().cast(),
                    BytecodeLength: shader.len(),
                },
                ..Default::default()
            })?;
        // Memory both sides reach: no copy back.
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        let buffer = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 256,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut result: Option<ID3D12Resource> = None;
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &buffer,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            None,
            &mut result,
        )?;
        let result = result.unwrap();
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
        let allocator: ID3D12CommandAllocator =
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, &pipeline)?;
        list.SetComputeRootSignature(&root);
        list.SetComputeRootUnorderedAccessView(1, result.GetGPUVirtualAddress());
        for quarter in 0..4u32 {
            list.SetComputeRoot32BitConstant(0, quarter << 30, 0);
            list.Dispatch(GROUPS, 1, 1);
        }
        list.Close()?;
        queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list)?)]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        queue.Signal(&fence, 1)?;
        fence.SetEventOnCompletion(1, HANDLE::default())?;
        device.GetDeviceRemovedReason()?;
        let mut at = std::ptr::null_mut();
        result.Map(0, None, Some(&mut at))?;
        let [wrong, groups] = *at.cast::<[u32; 2]>();
        assert_eq!(groups, 4 * GROUPS, "not every thread group ran");
        Ok(Some(wrong))
    }
}

#[test]
#[ignore = "runs every f32 on each graphics card; needs the Windows SDK's dxc"]
fn nvidia_rounds_a_half_to_nearest_even() {
    let shader = compile();
    let mut asked = false;
    // SAFETY: plain DXGI calls.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
    for index in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        let desc = unsafe { adapter.GetDesc1() }.unwrap();
        let name = String::from_utf16_lossy(&desc.Description).replace('\0', "");
        let wrong = wrong_on(&adapter, &shader);
        println!("{name}: inputs not rounded to nearest even: {wrong:?}");
        if desc.VendorId == 0x10DE {
            asked = true;
            assert_eq!(
                wrong.unwrap(),
                Some(0),
                "{name} needs JAXE_SHADER_OPT bit 131072"
            );
        }
    }
    assert!(asked, "no NVIDIA card");
}
