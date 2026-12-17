//! D3D12 emitter regression using synthetic inputs, based on indirect.rs.
use super::*;

#[test]
#[ignore = "requires a D3D12 device"]
fn phone_emission_on_hardware() {
    use windows::Win32::Graphics::{
        Direct3D::D3D_FEATURE_LEVEL_12_0, Dxgi::Common::DXGI_SAMPLE_DESC,
    };
    use windows::core::Interface;
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: plain device creation on the default adapter.
    unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }
        .expect("D3D12CreateDevice failed");
    let device = device.expect("D3D12 device");

    let pass = build(&device, Role::Emitters).unwrap();
    build(&device, Role::Probes).unwrap();
    build(&device, Role::Room).unwrap();
    // Helper for a mapped shared UAV buffer (CPU write-back + GPU read/write).
    let make_shared = |bytes: u64| -> (ID3D12Resource, *mut u32) {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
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
        let mut buf: Option<ID3D12Resource> = None;
        let mut ptr = std::ptr::null_mut();
        // SAFETY: plain creation and mapping of a CPU-accessible UAV buffer.
        unsafe {
            device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut buf,
                )
                .expect("CreateCommittedResource failed");
            let b = buf.unwrap();
            b.Map(0, None, Some(&mut ptr)).expect("Map failed");
            std::ptr::write_bytes(ptr.cast::<u8>(), 0, bytes as usize);
            (b, ptr.cast::<u32>())
        }
    };

    let (room, r) = make_shared(32);
    let (desc, d) = make_shared(640);
    let (out, o) = make_shared(80);
    // SAFETY: five 128-byte inputs, five float4 outputs and two room float4s.
    unsafe {
        for i in 0..3 {
            *r.add(i) = 40f32.to_bits();
        }
        *r.add(4) = 256f32.to_bits();
        for i in 0..5 {
            *d.add(32 * i + 11) = if i == 4 { 3000f32 } else { 2750f32 }.to_bits();
            *d.add(32 * i + 16) = if i == 1 { 0 } else { 0x320 };
            *d.add(32 * i + 17) = if i == 2 { 1 } else { u32::MAX };
            *o.add(4 * i + 3) = if i == 3 { 300f32 } else { 0.55f32 }.to_bits();
        }
    }
    // SAFETY: plain D3D12 command queue/list execution and fence sync.
    unsafe {
        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
            .expect("CreateCommandQueue");
        let alloc: ID3D12CommandAllocator = device
            .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
            .expect("CreateCommandAllocator");
        let list: ID3D12GraphicsCommandList = device
            .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
            .expect("CreateCommandList");

        let cb = [50.0, 0.36754447, 0.0002, 2.2, 2200.0].map(f32::to_bits);
        list.SetComputeRootSignature(&pass.root);
        list.SetPipelineState(&pass.pso);
        list.SetComputeRoot32BitConstant(0, 5, 0);
        list.SetComputeRoot32BitConstants(0, 5, cb.as_ptr().cast(), 1);
        list.SetComputeRootShaderResourceView(1, room.GetGPUVirtualAddress());
        list.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
        list.SetComputeRootShaderResourceView(3, desc.GetGPUVirtualAddress());
        list.Dispatch(1, 1, 1);
        list.Close().expect("Close");
        crate::paging::execute(&queue, &[Some(list.cast().unwrap())]);
        let fence: ID3D12Fence = device
            .CreateFence(0, D3D12_FENCE_FLAG_NONE)
            .expect("CreateFence");

        queue.Signal(&fence, 1).unwrap();
        let start = std::time::Instant::now();
        while fence.GetCompletedValue() == 0 {
            assert!(start.elapsed().as_secs() < 10);
            std::thread::yield_now();
        }
        assert_eq!(fence.GetCompletedValue(), 1);
        let value = f32::from_bits(*o.add(3));
        assert!((100.0..150.0).contains(&value), "{value}");
        assert_eq!(f32::from_bits(*o.add(7)), 0.55);
        assert_eq!(f32::from_bits(*o.add(11)), 0.55);
        assert_eq!(f32::from_bits(*o.add(15)), 300.);
        assert_eq!(f32::from_bits(*o.add(19)), 0.55);
    }
}
