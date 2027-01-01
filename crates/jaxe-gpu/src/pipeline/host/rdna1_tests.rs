//! Exercise both ways of delivering emulated barycentrics. A full-screen
//! triangle has analytically known weights at each pixel center.
use super::*;
use crate::{host::transition, hostmem::Pool, mesh_emu::Scratch};
use jaxe_shader::emit::{self, MeshEmu, MeshOutput};
use windows::core::Interface;

fn test_pixel() -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("jaxe-triangle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("test.hlsl");
    let out = dir.join("test.dxil");
    std::fs::write(
        &src,
        r#"
        RWByteAddressBuffer pixels : register(u0);
        void main(float4 p : SV_Position, float3 w : JAXEBARY) {
            pixels.Store3(12 * (uint(p.y) * 4 + uint(p.x)), asuint(w));
        }"#,
    )
    .unwrap();
    let status = std::process::Command::new("dxc")
        .args(["-T", "ps_6_6", "-E", "main", "-Fo"])
        .arg(&out)
        .arg(&src)
        .status()
        .unwrap();
    assert!(status.success());
    let bytes = std::fs::read(&out).unwrap();
    std::fs::remove_file(out).unwrap();
    std::fs::remove_file(src).unwrap();
    std::fs::remove_dir(dir).unwrap();
    bytes
}

#[test]
#[ignore = "isolated D3D12 device and dxc on PATH"]
fn rx5000_triangle_weights_match_at_pixel_centers() {
    host().unwrap();
    emit::set_rdna1(false, true, true, false);
    crate::mesh_emu::set_rdna1(6144, true);
    let s = Scratch::get().unwrap();
    assert_eq!(s.compact_commands, std::env::var("JAXE_RDNA1_MESH_COMMANDS").as_deref() == Ok("1"));
    assert!(s.indexed.is_some());
    check_triangle_weights(s);
}

#[test]
#[ignore = "isolated non-Intel D3D12 device, ray queries enabled and dxc on PATH"]
fn intel_triangle_weights_match_at_pixel_centers_with_native_rays() {
    crate::host::intel::simulate(0x56a0, false, false, true);
    assert!(emit::emulate_mesh() && emit::triangle_weights() && !emit::ray_misses());
    let s = Scratch::get().unwrap();
    assert!(s.indexed.is_none());
    check_triangle_weights(s);
}

#[test]
#[ignore = "isolated D3D12 device, default scratch settings and dxc on PATH"]
fn mesh_draw_recovers_after_output_and_indirect_allocation_failures() {
    crate::mesh_emu::check_scratch_recovery(check_triangle_weights);
}

fn check_triangle_weights(s: &Scratch) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
    let h = host().unwrap();
    let idx = s.indexed.as_ref();
    let info = MeshEmu {
        threads: 64,
        max_vertices: 3,
        max_primitives: 1,
        vertex_dwords: 4,
        prim_dwords: 0,
        reads_group_id: false,
        prim_outputs: vec![],
        vertex_outputs: vec![MeshOutput {
            name: "SV_Position".into(),
            index: 0,
            kind: 3,
            comp: 9,
            interp: 4,
            row: Some(0),
            col: 0,
            cols: 4,
            dword_offset: 0,
        }],
    };
    let ps = test_pixel();
    assert!(emit::needs_barycentrics_gs(&ps));
    assert!(emit::indexed_vertex_shader(&info, Some(&ps)).is_none());
    let serial = emit::unpack_vertex_shader(&info, Some(&ps)).unwrap();
    let indexed = emit::indexed_vertex_shader(&info, None).unwrap();
    let gs = emit::barycentrics_gs(&indexed, &ps).unwrap();
    let device = &h.device;
    let param = |kind, space, visibility| D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        ShaderVisibility: visibility,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                RegisterSpace: space,
                ..Default::default()
            },
        },
    };
    let (root, _) = root_signature(
        device,
        &[
            param(
                D3D12_ROOT_PARAMETER_TYPE_SRV,
                emit::MESH_EMU_SPACE,
                D3D12_SHADER_VISIBILITY_VERTEX,
            ),
            param(
                D3D12_ROOT_PARAMETER_TYPE_UAV,
                0,
                D3D12_SHADER_VISIBILITY_PIXEL,
            ),
        ],
        &[],
        false,
    )
    .unwrap();
    let code = |b: &[u8]| D3D12_SHADER_BYTECODE {
        pShaderBytecode: b.as_ptr().cast(),
        BytecodeLength: b.len(),
    };
    let state = GraphicsState::default();
    let (upload, ptr) = h.upload_buffer(Pool::Bind, 256).unwrap();
    let result = h.uav_buffer(Pool::Bind, 768).unwrap();
    let back = h.read_back_buffer(Pool::Bind, 768).unwrap();
    let common = D3D12_RESOURCE_STATE_COMMON;
    let srv = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let copy = D3D12_RESOURCE_STATE_COPY_DEST;
    // SAFETY: resources, PSOs, allocator and list remain alive through the fence.
    unsafe {
        let vertices = [
            [-1.0f32, 1., 0.5, 1.],
            [3., 1., 0.5, 1.],
            [-1., -3., 0.5, 1.],
        ];
        ptr.cast::<u32>().write((1 << 10) | (2 << 20));
        ptr.add(64).cast::<u32>().write(1);
        ptr.add(84).cast::<u32>().write(1);
        std::ptr::copy_nonoverlapping(vertices.as_ptr().cast::<u8>(), ptr.add(4), 48);
        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())
            .unwrap();
        let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, kind, &alloc, None).unwrap();
        list.ResourceBarrier(&[transition(&s.output, common, copy)]);
        list.CopyBufferRegion(&s.output, 0, &upload, 0, 52);
        list.ResourceBarrier(&[
            transition(&s.output, copy, srv),
            transition(&result, common, uav),
        ]);
        // Two independent records each use one active and one empty slot.
        // Consume them in order using the real index conversion and count gate.
        let input = srv | D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT;
        list.ResourceBarrier(&[transition(&s.indirect, common, uav)]);
        list.SetComputeRootSignature(&s.prep.0);
        list.SetPipelineState(&s.prep.1);
        let args = [1u32, 12, 1, 0x80000001, 0, 4, crate::mesh_emu::PAIR_ARGS, 1];
        list.SetComputeRoot32BitConstants(0, 8, args.as_ptr().cast(), 0);
        list.SetComputeRootShaderResourceView(1, upload.GetGPUVirtualAddress() + 64);
        list.SetComputeRootShaderResourceView(2, upload.GetGPUVirtualAddress() + 80);
        list.SetComputeRootUnorderedAccessView(3, s.indirect.GetGPUVirtualAddress());
        list.Dispatch(1, 1, 1);
        list.ResourceBarrier(&[transition(&s.indirect, uav, input)]);
        list.RSSetViewports(&[D3D12_VIEWPORT {
            Width: 4.,
            Height: 4.,
            MaxDepth: 1.,
            ..Default::default()
        }]);
        list.RSSetScissorRects(&[RECT {
            right: 4,
            bottom: 4,
            ..Default::default()
        }]);
        list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        let mut psos = Vec::new();
        for first in [true, false] {
            let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: code(if first { &serial } else { &indexed }),
                PS: code(&ps),
                GS: if first {
                    D3D12_SHADER_BYTECODE::default()
                } else {
                    code(&gs)
                },
                RasterizerState: state.host_raster(false).0,
                BlendState: host_blend(&state.blend, &state.targets),
                SampleMask: u32::MAX,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                ..Default::default()
            };
            desc.RasterizerState.CullMode = D3D12_CULL_MODE_NONE;
            let pso: ID3D12PipelineState = device.CreateGraphicsPipelineState(&desc).unwrap();
            let mut index_state = common;
            // The serial compatibility path uses ordinary vertex IDs 0, 1, 2
            // for the GS control. The indexed path also checks empty slots.
            for slot in 0..if first || idx.is_none() { 1 } else { 4 } {
                let at = slot * crate::mesh_emu::ARG_BYTES;
                if !first && let Some(idx) = idx {
                    list.ResourceBarrier(&[transition(&idx.buffer, index_state, uav)]);
                    idx.record(&list, s, &info, 1, Some(at), !s.compact_commands || slot == 0);
                    index_state = D3D12_RESOURCE_STATE_INDEX_BUFFER;
                }
                // Index conversion only changes the compute root. Keep the
                // graphics SRV across empty and active slots as in replay.
                if slot == 0 {
                    list.SetGraphicsRootSignature(&root);
                    list.SetGraphicsRootShaderResourceView(0, s.output.GetGPUVirtualAddress());
                }
                let dest = if first { 0 } else { 256 + (slot / 2) * 256 };
                list.SetGraphicsRootUnorderedAccessView(1, result.GetGPUVirtualAddress() + dest);
                list.SetPipelineState(&pso);
                if !first && let Some(idx) = idx {
                    s.execute(&list, &idx.draw, at + 12);
                    if !s.compact_commands || slot == 3 {
                        list.IASetIndexBuffer(None);
                    }
                } else {
                    list.DrawInstanced(3, 1, 0, 0);
                }
            }
            if !first && let Some(idx) = idx {
                list.ResourceBarrier(&[transition(&idx.buffer, index_state, common)]);
            }
            psos.push(pso);
        }
        list.ResourceBarrier(&[
            transition(&s.output, srv, common),
            transition(&s.indirect, input, common),
            transition(&result, uav, D3D12_RESOURCE_STATE_COPY_SOURCE),
        ]);
        list.CopyBufferRegion(&back, 0, &result, 0, 768);
        list.Close().unwrap();
        let cmd: ID3D12CommandList = list.cast().unwrap();
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.ExecuteCommandLists(&[Some(cmd)]);
        queue.Signal(&fence, 1).unwrap();
        let start = std::time::Instant::now();
        while fence.GetCompletedValue() < 1 {
            device.GetDeviceRemovedReason().unwrap();
            assert!(start.elapsed().as_secs() < 15);
            std::thread::yield_now();
        }
        device.GetDeviceRemovedReason().unwrap();
        let mut mapped = std::ptr::null_mut();
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let values = std::slice::from_raw_parts(mapped.cast::<f32>(), 192);
        for offset in [0, 64, 128].into_iter().take(if idx.is_some() { 3 } else { 2 }) {
            for i in 0..16 {
                let x = ((i % 4) as f32 + 0.5) / 8.;
                let y = ((i / 4) as f32 + 0.5) / 8.;
                for (j, expected) in [1. - x - y, x, y].into_iter().enumerate() {
                    let actual = values[offset + i * 3 + j];
                    assert!(
                        (actual - expected).abs() < 1e-5,
                        "{offset} pixel {i}[{j}] {actual} vs {expected}"
                    );
                }
            }
        }
        back.Unmap(0, None);
    }
}

#[test]
#[ignore = "isolated D3D12 process with JAXE_TEST_SHADER_CACHE"]
fn rx5000_cached_mesh_retains_layout_and_separates_compatibility_modes() {
    use crate::shader_cache::{counts, host_shader, use_shader_cache};
    let data = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = data.strip_prefix(b"VICPSHD1").unwrap();
    let input = loop {
        let (size, rest) = records.split_first_chunk::<4>().expect("mesh sample");
        let (input, tail) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = tail;
        if &blake3::hash(input).to_hex()[..16] == "0a2ea81ca59d6510" {
            break input;
        }
    };
    crate::descriptor::host::probe_view_limit();
    let dir = std::env::temp_dir().join(format!("jaxe-rdna1-cache-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    use_shader_cache(dir.clone());
    emit::set_rdna1(false, true, true, false);
    let first = host_shader(input).unwrap();
    assert_eq!(counts(), (0, 1));
    let bytes = first.mesh_emu.as_ref().unwrap().group_bytes();
    let warm = host_shader(input).unwrap();
    assert_eq!(counts(), (1, 1));
    assert_eq!(first.dxil, warm.dxil);
    assert_eq!(warm.mesh_emu.unwrap().group_bytes(), bytes);
    emit::set_rdna1(false, false, true, false);
    assert!(host_shader(input).unwrap().mesh_emu.is_some());
    assert_eq!(counts(), (1, 2));
    emit::set_polaris();
    assert!(host_shader(input).unwrap().mesh_emu.is_some());
    assert_eq!(counts(), (1, 3));
    emit::set_rdna1(false, true, true, false);
    assert_eq!(host_shader(input).unwrap().dxil, first.dxil);
    assert_eq!(counts(), (2, 3));
    // Keep shader input and host width unchanged so the compatibility
    // bits alone must separate the maps, including the high bit.
    for (i, (mesh, native_bary, wave64)) in [
        (true, false, false), (true, true, false), (true, false, true), (false, true, false),
    ].into_iter().enumerate() {
        emit::set_legacy_gpu(mesh, native_bary, wave64, false);
        let cold = host_shader(input).unwrap();
        assert_eq!(cold.mesh_emu.is_some(), mesh);
        assert_eq!(counts(), (2 + i as u64, 4 + i as u64));
        assert_eq!(host_shader(input).unwrap().dxil, cold.dxil);
        assert_eq!(counts(), (3 + i as u64, 4 + i as u64));
    }
    emit::set_rdna1(false, true, true, false);
    assert_eq!(host_shader(input).unwrap().dxil, first.dxil);
    assert_eq!(counts(), (7, 7));
    crate::shader_cache::audit_result().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
