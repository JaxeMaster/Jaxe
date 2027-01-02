use super::*;

#[test]
#[ignore = "isolated RDNA4 debug device with at least 12 GiB free and direct geometry"]
fn geometry_growth_uses_prepared_blocks_then_copies() {
    check_geometry_growth(4);
}

#[test]
#[ignore = "isolated RDNA4 debug device with at least 12 GiB free and direct geometry"]
fn geometry_trim_preserves_live_mapping_and_never_replenishes() {
    check_geometry_growth(1);
}

#[test]
#[ignore = "isolated RDNA4 debug device with direct geometry disabled"]
fn geometry_growth_without_direct_uses_only_copies() {
    check_geometry_growth(0);
}

thread_local! {
    static GEOMETRY_LIMIT: std::cell::Cell<u64> = const { std::cell::Cell::new(u64::MAX) };
}

pub(super) fn refuse_geometry(pool: Pool, bytes: u64) -> bool {
    pool == Pool::Geometry && bytes > GEOMETRY_LIMIT.get()
}

#[test]
#[ignore = "isolated RDNA4 debug device with direct geometry disabled"]
fn legacy_geometry_uploads_survive_large_buffer_oom() {
    jaxe_core::logging::init();
    let gpu = host().unwrap();
    crate::barriers::legacy::enable(&gpu.device);
    GEOMETRY_LIMIT.set(64 << 20);
    check_geometry_growth(0);
}

fn check_geometry_growth(direct_blocks: usize) {
    use crate::queues::GRAPHICS;
    const SIZE: u64 = 256;
    let gpu = host().unwrap();
    assert!(gpu.messages.is_some() && gpu.is_rdna4());
    let resources = crate::pieces::test_geometry_growth(direct_blocks);
    for resource in &resources {
        // SAFETY: each resource lives through the final readback.
        let bytes = unsafe { resource.GetDesc() }.Width;
        assert_eq!(bytes, crate::pieces::LARGE.min(GEOMETRY_LIMIT.get()));
    }
    let copies = crate::pieces::take();
    assert_eq!(copies.len(), resources.len() - direct_blocks);
    let bytes = SIZE * resources.len() as u64;
    let result = gpu.read_back_buffer(Pool::ReadBack, bytes).unwrap();
    let mut submitted = gpu.submitted.lock().unwrap();
    let number = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    gpu.send_piece_copies(number, &copies);
    gpu.flush_layer_lists();
    gpu.behind_copies(GRAPHICS);
    let (lease, list) = gpu.small_list_of(crate::allocators::DIRECT).unwrap();
    // SAFETY: all five source spans and the result outlive the fence.
    unsafe {
        for (i, source) in resources.iter().enumerate() {
            list.CopyBufferRegion(&result, SIZE * i as u64, source, 0, SIZE);
        }
        list.Close().unwrap();
    }
    lease.closed();
    let done = gpu.send_lists(&mut submitted, GRAPHICS, &[Some(list.cast().unwrap())]).unwrap();
    // SAFETY: a null event blocks until completion. Only read the copied range.
    unsafe {
        gpu.fences[GRAPHICS].SetEventOnCompletion(done, HANDLE::default()).unwrap();
        gpu.device.GetDeviceRemovedReason().unwrap();
        let mut ptr = std::ptr::null_mut();
        result.Map(0, None, Some(&mut ptr)).unwrap();
        let got = std::slice::from_raw_parts(ptr.cast::<u8>(), bytes as usize).to_vec();
        result.Unmap(0, None);
        for (i, chunk) in got.chunks_exact(SIZE as usize).enumerate() {
            assert!(chunk.iter().all(|&b| b == (i + 1) as u8), "block {i}");
        }
    }
    FINISHED.store(number, Ordering::Release);
    bury(number);
    assert_eq!(gpu.log_messages(), None);
    assert_eq!(*gpu.first_validation_error.lock().unwrap(), None);
}

/// Reproduce #739 on two real 64 KiB tiles. The debug layer tracks the whole
/// resource, not just the destination range of the upload. Only room is mocked.
#[test]
#[ignore = "isolated RDNA4 device with JAXE_D3D12_DEBUG=1 and separate copy queue"]
fn idle_unmap_orders_later_upload_to_live_geometry() {
    exercise_idle_geometry(1, 1, true);
}

#[test]
#[ignore = "isolated RDNA4 device with the debug layer and folded uploads"]
fn geometry_batches_survive_repeated_idle_unmaps() {
    exercise_idle_geometry(4, 32, true);
}

#[test]
#[ignore = "isolated RDNA4 device with the debug layer and separate copy queue"]
fn ample_room_keeps_geometry_mapped_without_extra_signals() {
    exercise_idle_geometry(1, 32, false);
}

fn exercise_idle_geometry(rounds: usize, batch: u64, pressure: bool) {
    use crate::queues::{COMPUTE, GRAPHICS};
    use crate::sparse::{self, Class, Sparse};
    use std::time::{Duration, Instant};
    const TILE: u64 = 65536;

    let gpu = host().unwrap();
    assert!(gpu.is_rdna4() && gpu.messages.is_some() && !gpu.direct_uploads);
    let mut timeline = gpu.submitted.lock().unwrap();
    assert_eq!(started(), finished());
    let number = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    let geo = Sparse::new(2 * TILE, TILE, D3D12_RESOURCE_STATE_COMMON, Class::Geometry).unwrap();
    let retired = geo.span(0, TILE).unwrap();
    let live = geo.span(TILE, TILE).unwrap();
    let phases = rounds * 4;
    let width = TILE / phases as u64;
    let expected: Vec<u8> = (0..TILE).map(|i| (1 + i / width) as u8).collect();
    let (upload, bytes) = gpu.upload_buffer(Pool::Upload, TILE).unwrap();
    let result = gpu.read_back_buffer(Pool::ReadBack, TILE).unwrap();
    // SAFETY: CPU owns the mapped upload until the first copy.
    unsafe {
        std::ptr::copy_nonoverlapping(expected.as_ptr(), bytes, expected.len());
        upload.Unmap(0, None);
    }
    sparse::send(gpu);
    gpu.signal(&mut timeline, COMPUTE).unwrap();
    assert!(!gpu.uploads_on_graphics());
    let copy_before = gpu.copy_sent.load(Ordering::Acquire);
    let mut restored = retired;
    // Give each phase a distinct slice and pattern so later uploads cannot
    // cover for a missed write. Each phase can also be split into a batch.
    let unit = width / batch;
    let send = |phase: usize| {
        let writes: Vec<_> = (0..batch)
            .map(|i| {
                let offset = phase as u64 * width + i * unit;
                CopyUp {
                    class: CopyClass::Pieces,
                    to: geo.resource().clone(),
                    from: upload.clone(),
                    offset,
                    at: TILE + offset,
                    len: unit,
                }
            })
            .collect();
        gpu.send_piece_copies(number, &writes);
    };
    let batches = COPY_STATS[0].load(Ordering::Relaxed);
    let _scope = LayerSendScope::new(rounds > 1 && coalesce_layer());
    let initial = gpu.tiles_sent.load(Ordering::Relaxed);
    let mut signals = Vec::new();
    for round in 0..rounds {
        let phase = 4 * round;
        send(phase);
        #[cfg(not(feature = "diagnostics"))]
        let changes = sparse::totals(Class::Geometry).0[5];
        #[cfg(feature = "diagnostics")]
        let _ = sparse::counts(Class::Geometry);
        drop(restored);
        std::thread::sleep(Duration::from_millis(2100));
        crate::cardmem::set_room(Some(if pressure { 0 } else { 4 << 30 }));
        send(phase + 1);
        #[cfg(not(feature = "diagnostics"))]
        assert_eq!(
            sparse::totals(Class::Geometry).0[5],
            changes + u64::from(pressure)
        );
        #[cfg(feature = "diagnostics")]
        assert_eq!(sparse::counts(Class::Geometry).unmaps, u64::from(pressure));
        send(phase + 2);
        restored = geo.span(0, TILE).unwrap();
        send(phase + 3);
        signals.push(gpu.tiles_sent.load(Ordering::Relaxed));
    }
    assert_eq!(
        COPY_STATS[0].load(Ordering::Relaxed) - batches,
        phases as u64
    );
    gpu.flush_layer_lists();
    gpu.behind_copies(GRAPHICS);
    let copy_after = gpu.copy_sent.load(Ordering::Acquire);
    // Non-geometry uploads still use the independent copy queue after compute.
    let other = gpu.uav_buffer(Pool::Copies, TILE).unwrap();
    gpu.copy_send_same(number, CopyClass::Object, &other, &[(&upload, 0, 0, TILE)]);
    gpu.behind_copies(GRAPHICS);
    assert!(gpu.copy_sent.load(Ordering::Acquire) > copy_after);
    let (lease, commands) = gpu.small_list_of(crate::allocators::DIRECT).unwrap();
    // SAFETY: live span held and copy completed before this readback runs.
    unsafe {
        commands.CopyBufferRegion(&result, 0, geo.resource(), TILE, TILE);
        commands.Close().unwrap();
    }
    lease.closed();
    let target = gpu
        .send_lists(&mut timeline, GRAPHICS, &[Some(commands.cast().unwrap())])
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    // SAFETY: all resources outlive completion. Map only after checking device health.
    unsafe {
        while gpu.fences[GRAPHICS].GetCompletedValue() < target {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        gpu.device.GetDeviceRemovedReason().unwrap();
        let mut ptr = std::ptr::null_mut();
        result.Map(0, None, Some(&mut ptr)).unwrap();
        let matched =
            std::slice::from_raw_parts(ptr.cast::<u8>(), TILE as usize) == expected.as_slice();
        result.Unmap(0, None);
        assert!(matched);
    }
    FINISHED.store(number, Ordering::Release);
    bury(number);
    eprintln!(
        "{}: geometry copy fence {copy_before} -> {copy_after}, readback OK",
        gpu.adapter_name()
    );
    let error = gpu.log_messages();
    assert_eq!(gpu.first_validation_error.lock().unwrap().clone(), None);
    assert_eq!(error, None);
    assert!(
        copy_after > copy_before,
        "geometry stopped using the copy queue"
    );
    assert_eq!(initial, 0, "mapping new pages should not wait for graphics");
    for (i, value) in signals.into_iter().enumerate() {
        assert_eq!(value, if pressure { i as u64 + 1 } else { 0 });
    }
    let expected_signals = if pressure { rounds as u64 } else { 0 };
    assert_eq!(gpu.tiles_sent.load(Ordering::Relaxed), expected_signals);
    assert_eq!(gpu.tiles_waited.load(Ordering::Relaxed), expected_signals);
    drop((live, restored));
}

/// The second sparse send in submit() may have no piece upload to carry
/// the copy fence. Both consumers must still observe the mapping.
#[test]
#[ignore = "isolated RDNA4 debug device with JAXE_COPY_ON_GRAPHICS=1"]
fn geometry_mapping_without_upload_orders_both_consumers() {
    use crate::queues::{COMPUTE, GRAPHICS};
    use crate::sparse::{self, Class, Sparse};
    let gpu = host().unwrap();
    assert!(gpu.is_rdna4() && gpu.messages.is_some() && !gpu.direct_uploads);
    assert!(gpu.uploads_on_graphics());
    let _guard = gpu.submitted.lock().unwrap();
    let geo = Sparse::new(65536, 65536, D3D12_RESOURCE_STATE_COMMON, Class::Geometry).unwrap();
    let _live = geo.span(0, 65536).unwrap();
    let before = gpu.copy_sent.load(Ordering::Acquire);
    sparse::send(gpu);
    gpu.behind_copies(COMPUTE);
    gpu.behind_copies(GRAPHICS);
    let sent = gpu.copy_sent.load(Ordering::Acquire);
    assert_eq!(sent, before + 1);
    let waited = gpu.copy_waited.lock().unwrap();
    assert_eq!(waited[GRAPHICS], sent);
    assert_eq!(waited[COMPUTE], sent);
    drop(waited);
    // SAFETY: wait for the queue to finish using the test buffer before drop.
    unsafe {
        gpu.copy_fence
            .SetEventOnCompletion(sent, HANDLE::default())
            .unwrap();
        gpu.device.GetDeviceRemovedReason().unwrap();
    }
    assert_eq!(gpu.log_messages(), None);
    assert_eq!(gpu.first_validation_error.lock().unwrap().clone(), None);
}
