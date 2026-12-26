//! Isolated timing and byte-for-byte checks of the position-copy shader.
use super::*;
use crate::queues::COMPUTE;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};

#[test]
#[ignore = "requires an isolated D3D12 adapter with timestamp support"]
fn packed_triangle_indices_preserve_vertices_at_word_boundaries() {
    check_positions(16385, 128, false);
    check_positions(65, 2, false);
    check_positions(1, 1, false);
    check_positions(0, 1, true);
    check_positions(129, 2, true);
}

fn check_positions(n: usize, groups: u32, transform: bool) {
    const V: usize = 32768;
    let bytes_written = 12 + n * 36;
    let pitch = bytes_written.next_multiple_of(256);
    const ORDER: [usize; 8] = [0, 1, 1, 0, 0, 1, 1, 0];
    const CASES: [(usize, usize); 5] = [(2, 0), (2, 2), (2, 14), (4, 12), (0, 0)];
    const DISPATCHES: usize = ORDER.len() * CASES.len();
    const REPEATS: u32 = 64;
    let output = pitch * DISPATCHES;
    let h = host().expect("D3D12");
    let passes = [
        crate::rt::triangle_pass(&h.device, false).unwrap(),
        crate::rt::triangle_pass(&h.device, true).unwrap(),
    ];
    let make = |bytes: &[u8]| {
        let (src, ptr) = h.upload_buffer(Pool::Upload, bytes.len() as u64).unwrap();
        // SAFETY: mapped for the full input, before first use.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            src.Unmap(0, None);
        }
        src
    };
    let vertices: Vec<u8> = (0..V * 3)
        .flat_map(|i| (i as f32 - 200.0).to_le_bytes())
        .collect();
    let vb = make(&vertices);
    let matrix: Vec<u8> = [
        1.0_f32, 0.0, 0.0, 5.0, 0.0, 1.0, 0.0, 6.0, 0.0, 0.0, 1.0, 7.0,
    ]
    .into_iter()
    .flat_map(f32::to_le_bytes)
    .collect();
    let tf = make(&matrix);
    let mut expected = Vec::new();
    let mut sources = Vec::new();
    for (width, bias) in CASES {
        let mut bytes = vec![0x5a; bias];
        let mut result: Vec<_> = [1u32, 0, n as u32]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        for k in 0..3 * n {
            let v = if width == 0 {
                k
            } else {
                (k * 307 + k / 7) % 65536
            };
            bytes.extend_from_slice(&(v as u32).to_le_bytes()[..width]);
            let p = 12 * v.min(V - 1);
            if transform {
                for (i, delta) in [5.0, 6.0, 7.0].into_iter().enumerate() {
                    let at = p + i * 4;
                    let x = f32::from_le_bytes(vertices[at..at + 4].try_into().unwrap());
                    result.extend_from_slice(&(x + delta).to_le_bytes());
                }
            } else {
                result.extend_from_slice(&vertices[p..p + 12]);
            }
        }
        bytes.resize(bytes.len().max(4).next_multiple_of(4), 0x5a);
        sources.push(make(&bytes));
        expected.push(result);
    }
    let dst = h.uav_buffer(Pool::Copies, output as u64).unwrap();
    let back = h
        .read_back_buffer(Pool::ReadBack, (output + DISPATCHES * 16) as u64)
        .unwrap();
    let (lease, list) = h
        .small_list_of(crate::queues::allocator_kind(COMPUTE))
        .unwrap();
    let mut submitted = h.submitted.lock().unwrap();
    let mut queries: Option<ID3D12QueryHeap> = None;
    // SAFETY: the list is open. Each dispatch writes an independent slice
    // and all source buffers, passes and query resources outlive its fence.
    let (data, ticks, freq) = unsafe {
        h.device
            .CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: (DISPATCHES * 2) as u32,
                    NodeMask: 0,
                },
                &mut queries,
            )
            .unwrap();
        let heap = queries.as_ref().unwrap();
        for (case, (width, bias)) in CASES.into_iter().enumerate() {
            for (step, variant) in ORDER.into_iter().enumerate() {
                let seq = case * ORDER.len() + step;
                let pass = &passes[variant];
                let constants = [
                    n as u32,
                    0,
                    0,
                    1,
                    6,
                    12,
                    V as u32,
                    0,
                    width as u32,
                    bias as u32,
                    u32::from(transform),
                    0,
                    groups * 64,
                    0,
                    0,
                    0,
                ];
                list.SetComputeRootSignature(&pass.root);
                list.SetPipelineState(&pass.pso);
                list.SetComputeRoot32BitConstants(0, 16, constants.as_ptr().cast(), 0);
                list.SetComputeRootShaderResourceView(1, vb.GetGPUVirtualAddress());
                list.SetComputeRootShaderResourceView(2, sources[case].GetGPUVirtualAddress());
                list.SetComputeRootShaderResourceView(3, tf.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(
                    4,
                    dst.GetGPUVirtualAddress() + (pitch * seq) as u64,
                );
                list.EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * seq as u32);
                // Independent dispatches can overlap and produce coincident
                // timestamps. Measure equal blocks including one UAV wait per
                // write so a later pass cannot overwrite an unfinished one.
                for _ in 0..REPEATS {
                    list.Dispatch(groups, 1, 1);
                    list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                        ..Default::default()
                    }]);
                }
                list.EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * seq as u32 + 1);
            }
        }
        list.ResourceBarrier(&[transition(
            &dst,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.CopyBufferRegion(&back, 0, &dst, 0, output as u64);
        list.ResolveQueryData(
            heap,
            D3D12_QUERY_TYPE_TIMESTAMP,
            0,
            (DISPATCHES * 2) as u32,
            &back,
            output as u64,
        );
        list.Close().unwrap();
        lease.closed();
        let value = h
            .send_lists(&mut submitted, COMPUTE, &[Some(list.cast().unwrap())])
            .unwrap();
        let event = CreateEventW(None, false, false, None).unwrap();
        h.fences[COMPUTE]
            .SetEventOnCompletion(value, event)
            .unwrap();
        assert_eq!(WaitForSingleObject(event, 10000), WAIT_OBJECT_0);
        CloseHandle(event).unwrap();
        h.device.GetDeviceRemovedReason().unwrap();
        let freq = h.queues[COMPUTE].GetTimestampFrequency().unwrap();
        let mut mapped = std::ptr::null_mut();
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let ptr = mapped.cast::<u8>();
        let data = std::slice::from_raw_parts(ptr, output).to_vec();
        let ticks =
            std::slice::from_raw_parts(ptr.add(output).cast::<u64>(), DISPATCHES * 2).to_vec();
        back.Unmap(0, None);
        (data, ticks, freq)
    };
    for (case, (width, bias)) in CASES.into_iter().enumerate() {
        let mut timings = [Vec::new(), Vec::new()];
        for (step, variant) in ORDER.into_iter().enumerate() {
            let seq = case * ORDER.len() + step;
            let out = &data[seq * pitch..seq * pitch + bytes_written];
            if let Some(i) = out.iter().zip(&expected[case]).position(|(a, b)| a != b) {
                panic!(
                    "case {case} step {step} byte {i}: {} vs {}",
                    out[i], expected[case][i]
                );
            }
            let elapsed = ticks[2 * seq + 1] - ticks[2 * seq];
            timings[variant].push(elapsed as f64 * 1e6 / freq as f64 / f64::from(REPEATS));
        }
        eprintln!(
            "{} triangles={n} transform={transform} width={width} bias={bias} GPU us stock / packed {timings:?}",
            h.adapter_name()
        );
    }
}
