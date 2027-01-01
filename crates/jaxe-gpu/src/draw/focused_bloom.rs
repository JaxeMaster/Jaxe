//! Run separately with a matching final shader container and replacement pack.
use super::State;
use crate::{corona, host, hostmem::Pool, shader_replace};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

#[test]
#[ignore = "D3D12, default lens settings, JAXE_SHADER_REPLACE and JAXE_TEST_FINAL_PICTURE"]
fn focused_bloom_tracks_the_slider_and_preserves_the_scene() {
    let input = std::fs::read(std::env::var_os("JAXE_TEST_FINAL_PICTURE").unwrap()).unwrap();
    let hash = "7c649c422f6208e4";
    assert_eq!(&blake3::hash(&input).to_hex()[..16], hash);
    let mut shader = jaxe_shader::emit::translate(&input).unwrap();
    shader_replace::open().unwrap();
    let before = shader.user_data_dwords();
    let path = shader_replace::apply(hash, "pixel", &mut shader).unwrap();
    assert!(path.parent().unwrap().ends_with("focused"));
    assert_eq!(before, 12);
    assert_eq!(shader.user_data_dwords(), before);
    let control = shader.user_data.iter().find(|u| u.index == 10).unwrap();
    let jaxe_shader::RootType::Other(kind) = control.root else {
        panic!("missing bloom control");
    };
    assert_eq!(kind, corona::FOCUS_WORD);
    assert_ne!(kind, crate::sampler::ROAD_WORD);
    let source = concat!(
        include_str!("../../../../shaders/replace/focused_bloom.hlsli"),
        r#"
        cbuffer Test : register(b0) { uint4 ud[3]; };
        RWByteAddressBuffer outputBuffer : register(u0);
        [numthreads(1,1,1)]
        void main() {
            float3 scene = float3(0.03125, 0.125, 0.5);
            float3 lamp = float3(16, 8, 4);
            float3 glow = focusedBloom(lamp, 1, 1, 1, 0.25, ud[2].z);
            float3 invalid = focusedBloom(float3(asfloat(ud[0].y), 8, 4), 1, 1, 1, 1, ud[2].z);
            outputBuffer.Store4(16 * ud[0].x, asuint(float4(scene + glow, dot(invalid, 1.0.xxx))));
        }"#
    );
    let h = host::host().unwrap();
    let code = host::compile(source, s!("main"), s!("cs_5_0")).unwrap();
    let root = host::root_signature_from_params(
        &h.device,
        &[
            host::root_param_constants(0, before),
            host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        ],
    )
    .unwrap();
    let state = State::default();
    let sweep = [100usize, 50, 0, 0, 10, 100];
    let bytes = 16 * sweep.len() as u64;
    let out = h.uav_buffer(Pool::Copies, bytes).unwrap();
    let read = h.read_back_buffer(Pool::ReadBack, bytes).unwrap();
    let list = h.new_list().unwrap();
    list.note_gpu_work();
    // SAFETY: Each dispatch owns a separate float4. Root constants are
    // copied immediately. Keep all resources until the queue drains.
    unsafe {
        let pso: ID3D12PipelineState = h
            .device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            })
            .unwrap();
        list.list.SetComputeRootSignature(&root);
        list.list.SetPipelineState(&pso);
        list.list
            .SetComputeRootUnorderedAccessView(1, out.GetGPUVirtualAddress());
        for (i, pct) in sweep.into_iter().enumerate() {
            corona::set_flare_percent(pct);
            let mut data = [0u32; 12];
            data[0] = i as u32;
            data[1] = [f32::NAN, f32::INFINITY, -1.0][i % 3].to_bits();
            data[control.index as usize] =
                state.host_word(false, kind, control.slot, control.dword, None);
            list.list
                .SetComputeRoot32BitConstants(0, before, data.as_ptr().cast(), 0);
            list.list.Dispatch(1, 1, 1);
        }
        list.list.ResourceBarrier(&[host::transition(
            &out,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.list.CopyBufferRegion(&read, 0, &out, 0, bytes);
        list.close();
        h.execute(&[&list]);
        h.device.GetDeviceRemovedReason().unwrap();
        let mut mapped = std::ptr::null_mut();
        read.Map(0, None, Some(&mut mapped)).unwrap();
        let rows = std::slice::from_raw_parts(mapped.cast::<[f32; 4]>(), sweep.len()).to_vec();
        read.Unmap(0, Some(&D3D12_RANGE::default()));
        for (pct, row) in sweep.into_iter().zip(rows) {
            let glow = 16.0 * 0.14 / 16.14 * 0.5 * pct as f32 / 100.0;
            let expected = [0.03125 + glow, 0.125 + glow / 2.0, 0.5 + glow / 4.0, 0.0];
            for (actual, want) in row.into_iter().zip(expected) {
                assert!((actual - want).abs() < 1e-5, "{pct}% {row:?}");
            }
        }
    }
}
