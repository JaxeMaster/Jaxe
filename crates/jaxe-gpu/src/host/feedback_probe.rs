//! Hardware experiment adapted from the MinMip idea in ReVIctory PR #473
//! (GPL-3.0-or-later, import 6f224ed, SovietBearz0r). Uses our actual BC7
//! allocator and transfer timeline. Never discards a mip seen by gameplay.
use super::*;
use crate::queues::GRAPHICS;

pub(super) fn sub(resource: &ID3D12Resource, index: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: the location borrows the resource until CopyTextureRegion returns.
        pResource: unsafe { std::mem::transmute_copy(resource) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    }
}
pub(super) fn placed(
    resource: &ID3D12Resource,
    f: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: borrowed as in sub.
        pResource: unsafe { std::mem::transmute_copy(resource) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f },
    }
}

pub(super) fn submit(h: &Host, list: &ID3D12GraphicsCommandList) {
    // SAFETY: test resources and allocator are kept through this fence.
    unsafe {
        list.Close().unwrap();
        let n = h
            .send_lists(
                &mut h.submitted.lock().unwrap(),
                GRAPHICS,
                &[Some(list.cast().unwrap())],
            )
            .unwrap();
        let event = Latency(CreateEventW(None, false, false, None).unwrap());
        h.fences[GRAPHICS].SetEventOnCompletion(n, event.0).unwrap();
        assert_eq!(
            WaitForSingleObject(event.0, 10000),
            windows::Win32::Foundation::WAIT_OBJECT_0
        );
        h.device.GetDeviceRemovedReason().unwrap();
    }
}

pub(super) fn image() -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 1024,
        Height: 1024,
        DepthOrArraySize: 1,
        MipLevels: 11,
        Format: DXGI_FORMAT_BC7_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    }
}
fn props() -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    }
}

#[test]
#[ignore = "requires an isolated D3D12 host with default settings"]
fn copy_queue_and_packed_mips_roundtrip() {
    let h = host().unwrap();
    assert!(stream_copy::enabled());
    let desc = image();
    let (reserved, tiles) = mip_tiles::reserve(h, desc, 9).unwrap();
    let bytes = tiles.bytes();
    assert!(bytes > 0 && bytes < 1024 * 1024);
    let mut regular: Option<ID3D12Resource> = None;
    let (lease, list) = h.small_list().unwrap();
    tiles.activate(h, &reserved, &list);
    tiles.activate(h, &reserved, &list);
    let mut batch = stream_copy::Batch::new();
    // SAFETY: copy from two distinct 16-byte BC7 blocks, using the device's
    // footprints. All resources are owned until the dependent fence retires.
    unsafe {
        h.device
            .CreateCommittedResource(
                &props(),
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut regular,
            )
            .unwrap();
        let regular = regular.unwrap();
        let mut footprints = [D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 2];
        let mut size = 0;
        h.device.GetCopyableFootprints(
            &desc,
            9,
            2,
            0,
            Some(footprints.as_mut_ptr()),
            None,
            None,
            Some(&mut size),
        );
        let (upload, ptr) = h.upload_buffer(Pool::Upload, size).unwrap();
        let outputs = [0, 1].map(|_| h.read_back_buffer(Pool::ReadBack, size).unwrap());
        for (i, f) in footprints.iter().enumerate() {
            ptr.add(f.Offset as usize).write_bytes(0x51 + i as u8, 16);
        }
        upload.Unmap(0, None);
        for (i, f) in footprints.iter().enumerate() {
            let src = placed(&upload, *f);
            list.CopyTextureRegion(&sub(&reserved, 9 + i as u32), 0, 0, 0, &src, None);
            batch
                .list(h, 1)
                .CopyTextureRegion(&sub(&regular, 9 + i as u32), 0, 0, 0, &src, None);
        }
        let _owned = batch.finish(h, size, false).unwrap();
        list.ResourceBarrier(&[
            transition(
                &reserved,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            ),
            transition(
                &regular,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            ),
        ]);
        for (source, out) in [&reserved, &regular].into_iter().zip(&outputs) {
            for (i, f) in footprints.iter().enumerate() {
                list.CopyTextureRegion(&placed(out, *f), 0, 0, 0, &sub(source, 9 + i as u32), None);
            }
        }
        submit(h, &list);
        lease.closed();
        for output in outputs {
            let mut mapped = std::ptr::null_mut();
            output.Map(0, None, Some(&mut mapped)).unwrap();
            for (i, f) in footprints.iter().enumerate() {
                assert_eq!(
                    std::slice::from_raw_parts(mapped.cast::<u8>().add(f.Offset as usize), 16),
                    &[0x51 + i as u8; 16]
                );
            }
            output.Unmap(0, None);
        }
        eprintln!(
            "{} verified both queues, two packed BC7 subresources in {bytes} bytes",
            h.adapter_name()
        );
    }
}

#[test]
#[ignore = "requires sampler feedback tier 0.9 and DXC"]
fn sampler_feedback_maps_only_the_requested_bc7_mip() {
    let h = host().unwrap();
    let device = &h.device;
    let desc = image();
    let (res, tiles) = mip_tiles::reserve(h, desc, 9).unwrap();
    let before = tiles.bytes();
    let (lease, list) = h.small_list().unwrap();
    tiles.activate(h, &res, &list);
    let shader = std::env::temp_dir().join(format!("jaxe-feedback-{}.dxil", std::process::id()));
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/host/feedback_probe.hlsl");
    assert!(
        std::process::Command::new("dxc")
            .args(["-T", "cs_6_5", "-E", "main", "-Fo"])
            .arg(&shader)
            .arg(path)
            .status()
            .unwrap()
            .success()
    );
    let code = std::fs::read(&shader).unwrap();
    std::fs::remove_file(shader).unwrap();
    let counts = crate::mip_samples::Counters::new(2).unwrap();
    let sampled = std::sync::Arc::<std::sync::atomic::AtomicU64>::default();
    let unused = std::sync::Arc::<std::sync::atomic::AtomicU64>::default();
    counts.bind(0, sampled.clone());
    counts.bind(1, unused.clone());
    // SAFETY: private descriptor pair, retained counter UAV, tier-2 null tile reads and a readback fence.
    unsafe {
        let d8: ID3D12Device8 = device.cast().unwrap();
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
        device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS7,
                (&raw mut options).cast(),
                size_of_val(&options) as u32,
            )
            .unwrap();
        assert!(options.SamplerFeedbackTier.0 >= 90);
        let mut feedback: Option<ID3D12Resource> = None;
        d8.CreateCommittedResource2(
            &props(),
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC1 {
                Dimension: desc.Dimension,
                Width: desc.Width,
                Height: desc.Height,
                DepthOrArraySize: 1,
                MipLevels: desc.MipLevels,
                Format: DXGI_FORMAT_SAMPLER_FEEDBACK_MIN_MIP_OPAQUE,
                SampleDesc: desc.SampleDesc,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                SamplerFeedbackMipRegion: D3D12_MIP_REGION {
                    Width: 32,
                    Height: 32,
                    Depth: 1,
                },
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            None,
            None,
            &mut feedback,
        )
        .unwrap();
        let feedback = feedback.unwrap();
        let grid = D3D12_RESOURCE_DESC {
            Width: 32,
            Height: 32,
            Format: DXGI_FORMAT_R8_UINT,
            MipLevels: 1,
            ..desc
        };
        let mut decoded: Option<ID3D12Resource> = None;
        device
            .CreateCommittedResource(
                &props(),
                D3D12_HEAP_FLAG_NONE,
                &grid,
                D3D12_RESOURCE_STATE_RESOLVE_DEST,
                None,
                &mut decoded,
            )
            .unwrap();
        let decoded = decoded.unwrap();
        let heap = |flags| -> ID3D12DescriptorHeap {
            device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 2,
                    Flags: flags,
                    NodeMask: 0,
                })
                .unwrap()
        };
        let cpu = heap(D3D12_DESCRIPTOR_HEAP_FLAG_NONE);
        let gpu = heap(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE);
        let start = gpu.GetCPUDescriptorHandleForHeapStart();
        let table = gpu.GetGPUDescriptorHandleForHeapStart();
        let stride =
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        let clear = cpu.GetCPUDescriptorHandleForHeapStart();
        device.CreateShaderResourceView(&res, None, start);
        d8.CreateSamplerFeedbackUnorderedAccessView(&res, &feedback, clear);
        d8.CreateSamplerFeedbackUnorderedAccessView(
            &res,
            &feedback,
            D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: start.ptr + stride as usize,
            },
        );
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &code).unwrap();
        let pso: ID3D12PipelineState = device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            })
            .unwrap();
        let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let resolve = D3D12_RESOURCE_STATE_RESOLVE_SOURCE;
        list.SetDescriptorHeaps(&[Some(gpu.clone())]);
        list.ClearUnorderedAccessViewUint(
            D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: table.ptr + u64::from(stride),
            },
            clear,
            &feedback,
            &[0; 4],
            &[],
        );
        list.ResourceBarrier(&[
            transition(&feedback, uav, resolve),
            transition(
                &res,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            ),
        ]);
        list.ResourceBarrier(&[transition(&feedback, resolve, uav)]);
        list.SetPipelineState(&pso);
        list.SetComputeRootSignature(&root);
        list.SetComputeRootDescriptorTable(0, table);
        list.SetComputeRootUnorderedAccessView(1, counts.gpu_address());
        list.Dispatch(1, 1, 1);
        list.ResourceBarrier(&[transition(&feedback, uav, resolve)]);
        list.cast::<ID3D12GraphicsCommandList1>()
            .unwrap()
            .ResolveSubresourceRegion(
                &decoded,
                0,
                0,
                0,
                &feedback,
                u32::MAX,
                None,
                DXGI_FORMAT_R8_UINT,
                D3D12_RESOLVE_MODE_DECODE_SAMPLER_FEEDBACK,
            );
        list.ResourceBarrier(&[transition(
            &decoded,
            D3D12_RESOURCE_STATE_RESOLVE_DEST,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        let mut f = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut bytes = 0;
        device.GetCopyableFootprints(&grid, 0, 1, 0, Some(&mut f), None, None, Some(&mut bytes));
        let out = h.read_back_buffer(Pool::ReadBack, bytes).unwrap();
        list.CopyTextureRegion(&placed(&out, f), 0, 0, 0, &sub(&decoded, 0), None);
        submit(h, &list);
        lease.closed();
        let mut mapped = std::ptr::null_mut();
        out.Map(0, None, Some(&mut mapped)).unwrap();
        let mut wants = Vec::new();
        for y in 0..32 {
            for x in 0..32 {
                let level = *mapped
                    .cast::<u8>()
                    .add(y * f.Footprint.RowPitch as usize + x);
                if level != 255 {
                    wants.push((x, y, u32::from(level)));
                }
            }
        }
        out.Unmap(0, None);
        assert_eq!(counts.sample(123), 1);
        assert_eq!(counts.sample(124), 0);
        assert_eq!(sampled.load(std::sync::atomic::Ordering::Relaxed), 123);
        assert_eq!(unused.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert_eq!(wants, vec![(2, 2, 1), (22, 4, 9)]);
        // The bound view spans all eleven mips. Only two cells were touched.
        let first = wants.iter().map(|&(_, _, level)| level).min().unwrap();
        let (replacement, extra) = mip_tiles::reserve(h, desc, first).unwrap();
        assert_eq!(extra.first(), 1);
        assert!(extra.bytes() >= before);
        let (wait, empty) = h.small_list().unwrap();
        extra.activate(h, &replacement, &empty);
        submit(h, &empty);
        wait.closed();
    }
}

#[test]
#[ignore = "requires an isolated D3D12 host with default settings"]
fn scratch_miss_refills_two_reusable_chunks() {
    let h = host().unwrap();
    let first = take_chunk(h, SCRATCH_CHUNK).unwrap();
    let count = || {
        SPARE
            .lock()
            .unwrap()
            .kept
            .iter()
            .filter(|(_, size)| *size == SCRATCH_CHUNK)
            .count()
    };
    for _ in 0..100 {
        if count() == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(count(), 2);
    let next = take_chunk(h, SCRATCH_CHUNK).unwrap();
    assert_eq!(count(), 1);
    assert_ne!(first.gpu, next.gpu);
    give_chunks(vec![(first, SCRATCH_CHUNK), (next, SCRATCH_CHUNK)]);
}
