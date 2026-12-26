use super::*;
use crate::queues::GRAPHICS;

mod rt_positions;

/// Run in its own process. An isolated copy queue and the global counters
/// let us check the submitted lists as well as their GPU-visible results.
#[test]
#[ignore = "requires a D3D12 host and isolated queue settings"]
fn staged_heap_shares_a_copy_submission_with_independent_buffers() {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    let h = host().expect("D3D12");
    assert!(!h.direct_uploads && !h.uploads_on_graphics());
    let combined = crate::cardmem::radeon::options().staged_batch;
    if cfg!(feature = "bench")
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

/// Exercise both the sorted and input-order recorders in isolated processes.
#[test]
#[ignore = "requires an isolated graphics upload queue and D3D12"]
fn graphics_batch_counts_each_retained_range_before_coalescing() {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    let h = host().expect("D3D12");
    assert!(!h.direct_uploads && h.uploads_on_graphics());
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
#[ignore = "isolated D3D12 host with JAXE_FLICKER_DIR set to a temporary directory"]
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
        let picture = crate::screenshot::record(true, &h.device, &list, &tex)
            .unwrap()
            .rolling(frame);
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
}
