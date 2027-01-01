use super::*;
use crate::queues::GRAPHICS;

mod rt_positions;

#[test]
#[ignore = "requires an isolated foreground window and Print Screen available"]
fn print_screen_requests_one_file_only_for_the_focused_game_window() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOD_NOREPEAT, RegisterHotKey, SetFocus, UnregisterHotKey, VK_SNAPSHOT,
    };
    let hwnd = make_window(320, 180).unwrap();
    SHOWN_IN.store(hwnd.0 as usize, Ordering::Release);
    // SAFETY: this test owns the window and dispatches messages on its thread.
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while GetForegroundWindow() != hwnd && std::time::Instant::now() < until {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(GetForegroundWindow(), hwnd, "test window must have focus");
        let send = |msg, id, data| {
            SendMessageW(hwnd, msg, Some(WPARAM(id)), Some(LPARAM(data)));
        };
        send(crate::display_awake::WM_APP_DISPLAY_AWAKE, 0, 0);
        const ID: usize = 0x4a53;
        const PRINT_SCREEN: isize = 0x2c << 16;
        send(WM_HOTKEY, ID + 1, PRINT_SCREEN);
        send(WM_HOTKEY, ID, PRINT_SCREEN | 1); // Alt+Print Screen
        assert_eq!(crate::screenshot::take(), None);
        send(WM_HOTKEY, ID, PRINT_SCREEN);
        assert_eq!(crate::screenshot::take(), Some(true));
        assert_eq!(crate::screenshot::take(), None);
        // A competing hotkey can claim the key once we lose focus. Leave it
        // alone on reactivation and retry on the next focus cycle.
        let _ = SetFocus(None);
        let other = || RegisterHotKey(Some(hwnd), 42, MOD_NOREPEAT, VK_SNAPSHOT.0.into());
        other().unwrap();
        let _ = SetFocus(Some(hwnd));
        send(WM_HOTKEY, ID, PRINT_SCREEN);
        assert_eq!(crate::screenshot::take(), None);
        let _ = SetFocus(None);
        UnregisterHotKey(Some(hwnd), 42).unwrap();
        let _ = SetFocus(Some(hwnd));
        send(WM_HOTKEY, ID, PRINT_SCREEN);
        assert_eq!(crate::screenshot::take(), Some(true));
        let _ = ShowWindow(hwnd, SW_HIDE);
        send(WM_HOTKEY, ID, PRINT_SCREEN);
        assert_eq!(crate::screenshot::take(), None);
        other().unwrap();
        UnregisterHotKey(Some(hwnd), 42).unwrap();
        DestroyWindow(hwnd).unwrap();
    }
}

/// Run in its own process. An isolated copy queue and the global counters
/// let us check the submitted lists as well as their GPU-visible results.
#[test]
#[ignore = "requires a D3D12 host and isolated queue settings"]
fn staged_heap_shares_a_copy_submission_with_independent_buffers() {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    let h = host().expect("D3D12");
    assert!(!h.direct_uploads && !h.uploads_on_graphics());
    let combined = h.stage_together();
    if cfg!(feature = "bench") && !crate::legacy_gpu::batch()
        && std::env::var("JAXE_RX7000_AUTO").as_deref() != Ok("1")
        && std::env::var("JAXE_RX6000_RENDER_AUTO").as_deref() != Ok("1")
    {
        assert_eq!(combined, std::env::var("JAXE_STAGED_UPLOAD_BATCH").as_deref() == Ok("1"));
    }
    const SIZE: u64 = 4096;
    let (src, ptr) = h.upload_buffer(Pool::Upload, SIZE * 2).unwrap();
    let dst = h.uav_buffer(Pool::Copies, SIZE).unwrap();
    let heap = h.uav_buffer(Pool::Copies, SIZE).unwrap();
    let back = h.read_back_buffer(Pool::ReadBack, SIZE * 2).unwrap();
    let expected: Vec<_> = (0..SIZE * 2).map(|i| (i ^ (i >> 7)) as u8).collect();
    // SAFETY: mapped for the entire input before any submission.
    unsafe {
        std::ptr::copy_nonoverlapping(expected.as_ptr(), ptr, expected.len());
        src.Unmap(0, None);
    }
    let mut submitted = h.submitted.lock().unwrap();
    let first = CopyUp {
        class: CopyClass::Taken, to: dst.clone(), from: src.clone(),
        offset: 0, at: 0, len: SIZE,
    };
    let slices: Vec<_> = (0..SIZE / 64)
        .map(|i| (&src, SIZE + i * 64, i * 64, 64))
        .collect();
    // The heap must stay separate for an aliased destination or when
    // overlap resolution was disabled and the spans intersect.
    let before = COPY_STATS[0].load(Ordering::Relaxed);
    let prefix = std::slice::from_ref(&first);
    h.copy_send_heap(1, prefix, &dst, 1, |_| (&src, SIZE, 0, SIZE));
    h.copy_send_heap(1, prefix, &heap, 2, |i| (&src, 0, i as u64 * 64, 128));
    assert_eq!(COPY_STATS[0].load(Ordering::Relaxed) - before, 4);
    // Split the prefix across lists with a partial overlap. The heap
    // goes on the last list and neither part of the prefix can be lost.
    let second = CopyUp {
        class: CopyClass::Object,
        to: dst.clone(),
        from: src.clone(),
        offset: SIZE,
        at: SIZE / 2,
        len: SIZE / 2,
    };
    let before = COPY_STATS[0].load(Ordering::Relaxed);
    h.copy_send_heap(1, &[first, second], &heap, slices.len(), |i| slices[i]);
    let calls = COPY_STATS[0].load(Ordering::Relaxed) - before;
    h.behind_copies(GRAPHICS);
    let (lease, list) = h.small_list().unwrap();
    // SAFETY: all source and destination allocations live through the fence.
    unsafe {
        list.CopyBufferRegion(&back, 0, &dst, 0, SIZE);
        list.CopyBufferRegion(&back, SIZE, &heap, 0, SIZE);
        list.Close().unwrap();
        lease.closed();
        let value = h.send_lists(&mut submitted, GRAPHICS, &[Some(list.cast().unwrap())]).unwrap();
        let event = CreateEventW(None, false, false, None).unwrap();
        h.fences[GRAPHICS].SetEventOnCompletion(value, event).unwrap();
        assert_eq!(WaitForSingleObject(event, 10000), WAIT_OBJECT_0);
        CloseHandle(event).unwrap();
        h.device.GetDeviceRemovedReason().unwrap();
        let mut mapped = std::ptr::null_mut();
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let got = std::slice::from_raw_parts(mapped.cast::<u8>(), expected.len()).to_vec();
        back.Unmap(0, None);
        let mut expected = expected.clone();
        expected.copy_within(SIZE as usize..(SIZE + SIZE / 2) as usize, (SIZE / 2) as usize);
        assert_eq!(got, expected);
    }
    eprintln!("{}: {} bytes verified, {calls} copy submissions", h.adapter_name(), expected.len());
    assert_eq!(calls, if combined { 1 } else { 2 });
}

#[test]
#[ignore = "isolated D3D12 host with the copy queue enabled"]
fn legacy_staging_combines_safe_copies_and_reads_back_both_buffers() {
    let h = host().unwrap();
    assert!(!h.stage_together());
    crate::legacy_gpu::simulate_small_card();
    assert!(h.stage_together());
    staged_heap_shares_a_copy_submission_with_independent_buffers();
}

/// Exercise both the sorted and input-order recorders in isolated processes.
#[test]
#[ignore = "requires an isolated graphics upload queue and D3D12"]
fn graphics_batch_counts_each_retained_range_before_coalescing() {
    overlapping_uploads(true);
}

pub(super) fn overlapping_uploads(graphics: bool) {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    let h = host().expect("D3D12");
    assert!(!h.direct_uploads);
    assert_eq!(h.uploads_on_graphics(), graphics);
    let mut submitted = h.submitted.lock().unwrap();
    let _scope = LayerSendScope::new(true);
    assert!(folding_uploads() && copy_ecl_batch());
    let dst = h.uav_buffer(Pool::Copies, 512).unwrap();
    let back = h.read_back_buffer(Pool::ReadBack, 512).unwrap();
    let make = |seed: u8| {
        let (src, ptr) = h.upload_buffer(Pool::Upload, 512).unwrap();
        let bytes: Vec<u8> = (0..512).map(|i| (i as u8) ^ seed).collect();
        // SAFETY: the upload buffer is mapped and has yet to be submitted.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            src.Unmap(0, None);
        }
        (src, bytes)
    };
    let (a, mut expected) = make(37);
    let (b, other) = make(89);
    let write = |class, src: &ID3D12Resource, at, len| CopyUp {
        class,
        to: dst.clone(),
        from: src.clone(),
        offset: at,
        at,
        len,
    };
    h.copy_send(1, &[
        write(CopyClass::Taken, &b, 0, 64),
        write(CopyClass::Object, &a, 0, 64),
        write(CopyClass::Pieces, &a, 64, 128),
    ]);
    h.copy_send_heap(1, &[], &dst, 2, |i| {
        let at = 192 + i as u64 * 64;
        (&a, at, at, if i == 0 { 64 } else { 128 })
    });
    let pair = COPY_STATS.each_ref().map(|n| n.load(Ordering::Relaxed));
    let classes = COPY_COUNTS.each_ref().map(|n| n.load(Ordering::Relaxed));
    // Out-of-order writes with touching destinations and different sources.
    h.copy_send(1, &[
        write(CopyClass::Taken, &b, 448, 64),
        write(CopyClass::Taken, &a, 384, 64),
    ]);
    expected[448..].copy_from_slice(&other[448..]);
    h.copy_send(1, &[write(CopyClass::Object, &b, 400, 16)]);
    expected[400..416].copy_from_slice(&other[400..416]);
    h.flush_layer_lists();
    h.behind_copies(GRAPHICS);
    let (lease, list) = h.small_list().unwrap();
    // SAFETY: all allocations are kept through graphics completion.
    unsafe {
        list.CopyBufferRegion(&back, 0, &dst, 0, 512);
        list.Close().unwrap();
        lease.closed();
        let value = h.send_lists(&mut submitted, GRAPHICS, &[Some(list.cast().unwrap())]).unwrap();
        let event = CreateEventW(None, false, false, None).unwrap();
        h.fences[GRAPHICS].SetEventOnCompletion(value, event).unwrap();
        assert_eq!(WaitForSingleObject(event, 10000), WAIT_OBJECT_0);
        CloseHandle(event).unwrap();
        h.device.GetDeviceRemovedReason().unwrap();
        let mut mapped = std::ptr::null_mut();
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let got = std::slice::from_raw_parts(mapped.cast::<u8>(), expected.len()).to_vec();
        back.Unmap(0, None);
        assert_eq!(got, expected);
    }
    eprintln!("{} batching={} first two sends {pair:?}, classes {classes:?}", h.adapter_name(), host_batch());
    assert_eq!(pair[8], 384);
    assert_eq!(&pair[..5], &[2, 0, 5, 4, 2]);
    assert_eq!(&classes[..8], &[2, 192, 1, 64, 0, 0, 1, 128]);
    let all = COPY_STATS.each_ref().map(|n| n.load(Ordering::Relaxed));
    assert_eq!(&all[..5], &[4, 1, 7, 7, 4]);
    assert_eq!(all[1] + all[2], 8);
    assert_eq!(all[8], 528);
}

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
#[ignore = "isolated D3D12 host with JAXE_FLICKER_DIR and JAXE_SCREENSHOTS set to temporary directories"]
fn rolling_capture_keeps_the_trigger_and_surrounding_frames() {
    let dir = std::path::PathBuf::from(std::env::var_os("JAXE_FLICKER_DIR").unwrap())
        .join(format!("event-{}-2", std::process::id()));
    assert!(!dir.exists());
    let h = host().unwrap();
    let mut res: Option<ID3D12Resource> = None;
    let desc = D3D12_RESOURCE_DESC {
        Width: 64,
        Height: 64,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ..image()
    };
    // SAFETY: the test submits each frame synchronously on the host's queue.
    unsafe {
        h.device
            .CreateCommittedResource(
                &props(),
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut res,
            )
            .unwrap();
    }
    let tex = res.unwrap();
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut size = 0;
    // SAFETY: one subresource and one output footprint.
    unsafe {
        h.device.GetCopyableFootprints(
            &desc,
            0,
            1,
            0,
            Some(&mut footprint),
            None,
            None,
            Some(&mut size),
        )
    };
    let mut late = Vec::new();
    for frame in 1..=4 {
        let (lease, list) = h.small_list().unwrap();
        let (upload, ptr) = h.upload_buffer(Pool::Upload, size).unwrap();
        let dest = D3D12_RESOURCE_STATE_COPY_DEST;
        let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
        // SAFETY: the whole upload is mapped, and both resources live through submit.
        unsafe {
            ptr.write_bytes(if frame == 2 { 0 } else { 190 }, size as usize);
            upload.Unmap(0, None);
            if frame > 1 {
                list.ResourceBarrier(&[transition(&tex, src, dest)]);
            }
            list.CopyTextureRegion(&sub(&tex, 0), 0, 0, 0, &placed(&upload, footprint), None);
            list.ResourceBarrier(&[transition(&tex, dest, src)]);
        }
        let picture = crate::screenshot::record(true, &h.device, &list, &tex, frame)
            .unwrap()
            .rolling();
        late.push(crate::screenshot::record(true, &h.device, &list, &tex, 100 + frame).unwrap());
        submit(h, &list);
        lease.closed();
        if frame == 3 {
            crate::screenshot::flash_at(2);
        }
        picture.finish();
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let path = |id| dir.join(format!("frame-{id:09}.png"));
    for _ in 0..100 {
        if path(4).exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let files = [1, 2, 3, 4].map(|i| std::fs::read(path(i)).unwrap());
    assert_eq!(&files[0][..8], b"\x89PNG\r\n\x1a\n");
    assert_ne!(files[0], files[1]);
    assert_eq!(files[0], files[2]);
    assert_eq!(files[2], files[3]);
    // Screenshots written long after their frames, the last one first: each
    // name still gives the frame whose picture is in the file.
    for shot in late.into_iter().rev() {
        shot.finish();
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    let shots = std::path::PathBuf::from(std::env::var_os("JAXE_SCREENSHOTS").unwrap());
    let names: Vec<_> = std::fs::read_dir(shots)
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    assert_eq!(names.len(), 4);
    for (i, picture) in files.iter().enumerate() {
        let end = format!("-{}.png", 101 + i);
        let named = names.iter().find(|p| p.to_string_lossy().ends_with(&end));
        let file = named.unwrap_or_else(|| panic!("no screenshot {end} in {names:?}"));
        assert_eq!(&std::fs::read(file).unwrap(), picture, "{end}");
    }
}

#[test]
#[ignore = "isolated D3D12 render target readback"]
fn null_blend_reset_restores_white_after_an_explicit_factor() {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::core::s;
    let h = host().unwrap();
    let list = h.new_list().unwrap();
    let cmd = &list.list;
    let root = root_signature_from_params(&h.device, &[]).unwrap();
    let vs = compile(PLANE_CORNERS, s!("corner"), s!("vs_5_1")).unwrap();
    let ps = compile("float4 white() : SV_Target { return float4(1,1,1,1); }",
        s!("white"), s!("ps_5_1")).unwrap();
    let code = |b: &[u8]| D3D12_SHADER_BYTECODE {
        pShaderBytecode: b.as_ptr().cast(),
        BytecodeLength: b.len(),
    };
    let samples = DXGI_SAMPLE_DESC { Count: 1, Quality: 0 };
    let format = DXGI_FORMAT_R8G8B8A8_UNORM;
    let read = h.read_back_buffer(Pool::ReadBack, 256).unwrap();
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default()
    };
    let texture = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: 2, Height: 1,
        DepthOrArraySize: 1, MipLevels: 1, Format: format, SampleDesc: samples,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, ..Default::default()
    };
    // SAFETY: all descriptors borrow live resources. Submit the direct list
    // and wait for its fence before mapping the two pixels or freeing the PSO.
    unsafe {
        let mut target: Option<ID3D12Resource> = None;
        h.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &texture,
            D3D12_RESOURCE_STATE_RENDER_TARGET, None, &mut target).unwrap();
        let target = target.unwrap();
        let mut p = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            VS: code(&vs), PS: code(&ps), SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(), ..Default::default()
            },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 1, SampleDesc: samples, ..Default::default()
        };
        p.RTVFormats[0] = format;
        p.BlendState.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(), SrcBlend: D3D12_BLEND_BLEND_FACTOR,
            DestBlend: D3D12_BLEND_ZERO, BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE, DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD, RenderTargetWriteMask: 15, ..Default::default()
        };
        let pipeline: ID3D12PipelineState = h.device.CreateGraphicsPipelineState(&p).unwrap();
        let rtv = h.rtv(0, Some(&target), None);
        cmd.OMSetRenderTargets(1, Some(&rtv), false, None);
        cmd.SetGraphicsRootSignature(&root);
        cmd.SetPipelineState(&pipeline);
        cmd.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        cmd.RSSetViewports(&[D3D12_VIEWPORT { Width: 2., Height: 1., MaxDepth: 1., ..Default::default() }]);
        let mut state = crate::draw::State::default();
        for (x, factor) in [(0, Some(&[0., 1., 0., 1.])), (1, None)] {
            cmd.RSSetScissorRects(&[RECT { left: x, right: x + 1, top: 0, bottom: 1 }]);
            state.set_blend_factor(&list, factor);
            cmd.DrawInstanced(3, 1, 0, 0);
        }
        cmd.ResourceBarrier(&[transition(&target, D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        h.device.GetCopyableFootprints(&texture, 0, 1, 0, Some(&mut footprint), None, None, None);
        cmd.CopyTextureRegion(&placed(&read, footprint), 0, 0, 0, &sub(&target, 0), None);
        list.close();
        h.execute(&[&list]);
        h.device.GetDeviceRemovedReason().unwrap();
        let mut ptr = std::ptr::null_mut();
        read.Map(0, None, Some(&mut ptr)).unwrap();
        let pixels = ptr.cast::<[u8; 8]>().read();
        read.Unmap(0, Some(&D3D12_RANGE::default()));
        assert_eq!(pixels, [0, 255, 0, 255, 255, 255, 255, 255]);
    }
    assert_eq!(h.log_messages(), None);
}

#[test]
#[ignore = "isolated D3D12 adapter"]
fn device_sends_two_lists_and_returns_the_last_write() {
    let h = host().unwrap();
    let (src, ptr) = h.upload_buffer(crate::hostmem::Pool::Upload, 8).unwrap();
    let dst = h
        .read_back_buffer(crate::hostmem::Pool::ReadBack, 4)
        .unwrap();
    // SAFETY: two disjoint upload regions and two ordered writes. The
    // synchronous list drains previous host submissions before mapping.
    unsafe {
        ptr.cast::<u32>().write(123);
        ptr.cast::<u32>().add(1).write(456);
        let mut keep = Vec::new();
        for offset in [0, 4] {
            let item = h.new_list().unwrap();
            item.list.CopyBufferRegion(&dst, 0, &src, offset, 4);
            item.close();
            assert_ne!(h.execute_own(&item), 0);
            keep.push(item);
        }
        let wait = h.new_list().unwrap();
        wait.close();
        h.execute(&[&wait]);
        let mut p = std::ptr::null_mut();
        dst.Map(0, None, Some(&mut p)).unwrap();
        assert_eq!(p.cast::<u32>().read(), 456);
        dst.Unmap(0, Some(&D3D12_RANGE::default()));
        src.Unmap(0, None);
    }
}
