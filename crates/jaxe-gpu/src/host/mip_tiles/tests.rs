use super::*;
use crate::host::diagnostic_tests::{image, placed, sub, submit};
use crate::mips::Op;
use crate::texevents::{Hosted, Maker, bc7_handle_shape, legacy_bc7_tail};

#[test]
fn new_reservations_cannot_accumulate_credit_across_idle_frames() {
    let next = AtomicU64::new(0);
    assert!(take_turn(&next, 0));
    for frame in 0..4 {
        assert!(!take_turn(&next, frame));
    }
    assert!(take_turn(&next, 4));
    assert!(take_turn(&next, 200));
    assert!(!take_turn(&next, 200));
    assert!(!take_turn(&next, 199));
}

#[test]
fn preflight_counts_bc_blocks_and_one_packed_tail_without_driver_padding() {
    let mut d = image();
    d.Width = 2048;
    d.Height = 2048;
    d.MipLevels = 12;
    assert_eq!(minimum_tiles(&d, 1), Some(22));
    assert_eq!(minimum_tiles(&d, 10), Some(1));
    d.Format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_BC1_UNORM;
    assert_eq!(minimum_tiles(&d, 1), Some(11));
    assert_eq!(minimum_tiles(&d, 12), None);
}

#[test]
fn arrays_multisampling_small_and_complete_textures_are_ineligible() {
    let d = image();
    assert!(eligible(&d, 1));
    assert!(!eligible(&d, 0));
    assert!(!eligible(&d, 11));
    assert!(!eligible(
        &D3D12_RESOURCE_DESC {
            DepthOrArraySize: 2,
            ..d
        },
        1
    ));
    assert!(!eligible(
        &D3D12_RESOURCE_DESC {
            Width: 512,
            Height: 512,
            ..d
        },
        1
    ));
    assert!(!eligible(
        &D3D12_RESOURCE_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ..d
        },
        1
    ));
    assert!(!eligible(
        &D3D12_RESOURCE_DESC {
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 2,
                Quality: 0
            },
            ..d
        },
        1
    ));
}

#[test]
#[ignore = "isolated D3D12 process with JAXE_MIP_TILES=0"]
fn disabled_keeps_partial_handles_placed() {
    assert!(!enabled());
    let t = Hosted::for_handle(&legacy_bc7_tail()).unwrap();
    t.texture(Maker::Slot).unwrap();
    assert!(!t.test_tiled());
    assert_eq!(t.first_backed(), 0);
    assert_eq!(arena::stats().0, 0);
}

#[test]
#[ignore = "isolated D3D12 process with JAXE_MIP_TILES=1"]
fn exhaustion_falls_back_before_publishing_a_texture() {
    crate::native_trials::start();
    let h = host().unwrap();
    assert!(enabled());
    let mut held = Vec::new();
    while let Some(range) = arena::acquire(h, arena::MAX_RUN) {
        held.push(range);
        assert!(held.len() <= 16);
    }
    assert_eq!(arena::stats().0, 64 << 20);
    let shape = legacy_bc7_tail();
    let t = Hosted::for_handle(&shape).unwrap();
    t.texture(Maker::Drain).unwrap();
    assert!(!t.test_tiled());
    assert_eq!(t.first_backed(), 0);
    assert!(t.bytes().unwrap() > TILE);
    assert_eq!(FALLBACK.load(Relaxed), 1);
    drop(held);
    assert_eq!(arena::stats().0, 0);
    assert!(t.texture(Maker::Slot).is_some());
    assert!(!t.test_tiled());
    let next = Hosted::for_handle(&shape).unwrap();
    next.texture(Maker::Thread).unwrap();
    assert!(next.test_tiled());
    assert_eq!(next.bytes(), Some(TILE));
    assert_eq!(next.first_backed(), 10);
}

// Each call is a whole graphics submission in this isolated test. The
// preceding texture sends and this readback share the graphics timeline.
fn read_mips(h: &Host, items: &[(&Hosted, u32, u8)]) {
    let blocks: Vec<_> = items.iter().map(|&(t, level, byte)| (t, level, [byte; 16])).collect();
    read_bc7_blocks(h, &blocks);
}

fn read_bc7_blocks(h: &Host, items: &[(&Hosted, u32, [u8; 16])]) {
    let (lease, list) = h.small_list().unwrap();
    let mut outputs = Vec::new();
    // SAFETY: all resources are held through the synchronous submission.
    unsafe {
        for &(t, level, _) in items {
            assert!(t.ready());
            let res = t.made().unwrap();
            let mut size = 0;
            let mut f = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            h.device.GetCopyableFootprints(
                t.desc(),
                level,
                1,
                0,
                Some(&mut f),
                None,
                None,
                Some(&mut size),
            );
            let out = h.read_back_buffer(Pool::ReadBack, size).unwrap();
            list.ResourceBarrier(&[transition(res, t.rest(), D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyTextureRegion(&placed(&out, f), 0, 0, 0, &sub(res, level), None);
            list.ResourceBarrier(&[transition(res, D3D12_RESOURCE_STATE_COPY_SOURCE, t.rest())]);
            outputs.push((out, size));
        }
        submit(h, &list);
        lease.closed();
        for ((out, size), &(_, level, expected)) in outputs.iter().zip(items) {
            let mut address = std::ptr::null_mut();
            out.Map(0, None, Some(&mut address)).unwrap();
            let block = std::slice::from_raw_parts(address.cast::<u8>(), 16);
            assert_eq!(block, &expected, "BC7 level {level}");
            let end = std::slice::from_raw_parts(address.cast::<u8>().add(*size as usize - 16), 16);
            assert_eq!(end, &expected, "BC7 last block at level {level}");
            out.Unmap(0, None);
        }
    }
}

fn upload(h: &Host, into: &std::sync::Arc<Hosted>, level: u32, byte: u8) -> Op {
    let mut f = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut size = 0;
    // SAFETY: one valid subresource and the entire mapped upload buffer.
    unsafe {
        h.device.GetCopyableFootprints(
            into.desc(),
            level,
            1,
            0,
            Some(&mut f),
            None,
            None,
            Some(&mut size),
        );
        let (buffer, data) = h.upload_buffer(Pool::Upload, size).unwrap();
        data.write_bytes(byte, size as usize);
        buffer.Unmap(0, None);
        Op::Upload {
            into: into.clone(),
            buffer,
            copies: vec![(level, f)],
        }
    }
}

// With frame work enabled, bury queues completed resources for another
// thread. Observe the actual lease returns before checking reuse or contents.
fn finish_and_wait_for_tiles(number: u64, expected_live: u64) {
    FINISHED.store(number, Ordering::Release);
    bury(number);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while arena::stats().1 > expected_live && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
#[ignore = "isolated D3D12 host with JAXE_MIP_TILES=1, no other submissions"]
fn queued_writes_copy_and_retirement_isolate_recycled_tiles() {
    crate::native_trials::start();
    assert!(enabled());
    let h = host().unwrap();
    let shape = legacy_bc7_tail();
    let a = Hosted::for_handle(&shape).unwrap();
    let b = Hosted::for_handle(&shape).unwrap();
    let copy = Hosted::for_handle(&shape).unwrap();
    let n = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    crate::mips::test_queue([
        upload(h, &a, 10, 0x1a),
        upload(h, &a, 11, 0x1b),
        upload(h, &b, 10, 0xb0),
        Op::Copy {
            from: a.clone(),
            into: copy.clone(),
            subresources: vec![(10, 10), (11, 11)],
        },
    ]);
    h.texture_send(n, None);
    assert_eq!(MAPS.load(Relaxed), 3);
    assert_eq!(arena::stats(), (16 * TILE, 3 * TILE, 1, 0));
    read_mips(
        h,
        &[
            (&a, 10, 0x1a),
            (&b, 10, 0xb0),
            (&copy, 11, 0x1b),
            (&copy, 10, 0x1a),
        ],
    );
    // Keep the frame logically in flight even though the readback has
    // finished. An allocator that released at Hosted::drop would fail here.
    drop(a);
    bury(n - 1);
    let c = Hosted::for_handle(&shape).unwrap();
    c.texture(Maker::Slot).unwrap();
    assert_eq!(arena::stats(), (16 * TILE, 4 * TILE, 1, 0));
    finish_and_wait_for_tiles(n, 3 * TILE);
    assert_eq!(arena::stats().1, 3 * TILE);
    let next = Hosted::for_handle(&shape).unwrap();
    let second = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    crate::mips::test_queue([upload(h, &next, 10, 0xee), upload(h, &b, 11, 0xb1)]);
    h.texture_send(second, None);
    // Recycled level 11 must not expose the old 0x1b texels.
    read_mips(
        h,
        &[
            (&next, 10, 0xee),
            (&next, 11, 0),
            (&b, 10, 0xb0),
            (&b, 11, 0xb1),
        ],
    );
    assert_eq!(MAPS.load(Relaxed), 4);
    assert_eq!(arena::stats(), (16 * TILE, 4 * TILE, 1, 1));
    if crate::native_trials::options().tiles {
        assert!(crate::native_trials::FIT.load(Relaxed) >= 4);
    }
    drop((b, c, copy, next));
    finish_and_wait_for_tiles(second, 0);
    assert_eq!(arena::stats(), (16 * TILE, 0, 1, 1));
    eprintln!(
        "{} verified shared, retained, copied and recycled BC7 mip data",
        h.adapter_name()
    );
}

// Log total preparation and mapping for a fixed-size batch, then drain
// the queue before dropping the resources.
#[test]
#[ignore = "manual timing on an isolated D3D12 host"]
fn time_mip_handle_setup() {
    use crate::texevents::{Hosted, Maker, bc7_handle_shape};
    use std::time::Instant;
    let h = crate::host::host().unwrap();
    eprintln!("MIP HOST {}", h.adapter_name());
    let shapes = [(1, 1), (0, 0), (0, 1), (0, 10)].map(|(base, held)| bc7_handle_shape(base, held));
    for pass in 0..8 {
        for j in 0..4 {
            let k = if pass % 2 == 0 { j } else { 3 - j };
            let shape = &shapes[k];
            let mut active = Vec::with_capacity(64);
            let mut used = 0;
            let mut tiled = 0;
            let mut mapping = 0;
            let (lease, list) = h.small_list().unwrap();
            let at = Instant::now();
            for _ in 0..64 {
                let t = Hosted::for_handle(shape).unwrap();
                t.texture(Maker::Thread).unwrap();
                let now = Instant::now();
                t.activate_tiles(h, &list);
                mapping += now.elapsed().as_nanos();
                used += t.bytes().unwrap();
                tiled += usize::from(t.test_tiled());
                active.push(t);
            }
            let setup = at.elapsed().as_nanos();
            submit(h, &list);
            lease.closed();
            let at = Instant::now();
            drop(active);
            let release = at.elapsed().as_nanos();
            eprintln!("HYBRID,{pass},{k},{tiled},{used},{setup},{mapping},{release}");
        }
    }
}

#[test]
#[ignore = "isolated D3D12 host with JAXE_MIP_TILES=1"]
fn growing_to_full_and_shrinking_preserves_standard_and_packed_levels() {
    assert!(enabled());
    let h = host().unwrap();
    let partial = bc7_handle_shape(0, 2);
    let old = Hosted::for_handle(&partial).unwrap();
    let full = Hosted::for_handle(&bc7_handle_shape(0, 0)).unwrap();
    let shrunk = Hosted::for_handle(&partial).unwrap();
    let n = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    crate::mips::test_queue([
        upload(h, &old, 2, 0x22),
        upload(h, &old, 11, 0x11),
        upload(h, &full, 0, 0x44),
        Op::Copy {
            from: old.clone(),
            into: full.clone(),
            subresources: vec![(2, 2), (11, 11)],
        },
        Op::Copy {
            from: full.clone(),
            into: shrunk.clone(),
            subresources: vec![(2, 2), (11, 11)],
        },
    ]);
    h.texture_send(n, None);
    read_mips(
        h,
        &[
            (&old, 2, 0x22),
            (&full, 0, 0x44),
            (&full, 2, 0x22),
            (&full, 11, 0x11),
            (&shrunk, 2, 0x22),
            (&shrunk, 11, 0x11),
        ],
    );
    assert!(old.test_tiled() && shrunk.test_tiled() && !full.test_tiled());
    assert_eq!(old.first_backed(), 2);
    assert_eq!(shrunk.bytes(), old.bytes());
    assert!(old.bytes().unwrap() < full.bytes().unwrap() / 2);
    assert_eq!(MAPS.load(Relaxed), 2);
    assert_eq!(arena::stats().1, 2 * old.bytes().unwrap());
    eprintln!(
        "pooled bytes={} full bytes={} arena={:?}",
        old.bytes().unwrap(),
        full.bytes().unwrap(),
        arena::stats()
    );
    drop((old, full, shrunk));
    finish_and_wait_for_tiles(n, 0);
    assert_eq!(arena::stats().1, 0);
}

#[test]
#[ignore = "isolated D3D12 host with JAXE_MIP_TILES=1"]
fn packed_tail_churn_reuses_one_heap_across_four_submissions() {
    assert!(enabled());
    let h = host().unwrap();
    let tail = legacy_bc7_tail();
    let loaded = Hosted::for_loaded(&tail).unwrap();
    loaded.texture(Maker::Thread).unwrap();
    assert!(!loaded.test_tiled());
    for pass in 0..4u8 {
        let n = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
        let handles: Vec<_> = (0..16)
            .map(|_| Hosted::for_handle(&tail).unwrap())
            .collect();
        let byte = |i: usize| pass * 16 + i as u8 + 1;
        crate::mips::test_queue(
            handles
                .iter()
                .enumerate()
                .map(|(i, t)| upload(h, t, 10, byte(i))),
        );
        h.texture_send(n, None);
        let backup = handles[0].twin();
        backup.texture(Maker::Thread).unwrap();
        assert!(!backup.test_tiled());
        let expected: Vec<_> = handles
            .iter()
            .enumerate()
            .map(|(i, t)| (t.as_ref(), 10, byte(i)))
            .collect();
        read_mips(h, &expected);
        assert!(handles.iter().all(|t| t.test_tiled()));
        let reused = u64::from(pass) * 16;
        assert_eq!(arena::stats(), (16 * TILE, 16 * TILE, 1, reused));
        assert_eq!(MAPS.load(Relaxed), reused + 16);
        drop((backup, handles));
        assert_eq!(arena::stats().1, 16 * TILE);
        finish_and_wait_for_tiles(n, 0);
        assert_eq!(arena::stats(), (16 * TILE, 0, 1, reused));
    }
    assert_eq!(PLACED.load(Relaxed), 1); // The aligned control.
    assert_eq!(FALLBACK.load(Relaxed), 0);
    eprintln!("verified 64 packed tails, 1 heap, 48 recycled ranges and 0 live tiles");
}

#[test]
#[ignore = "isolated D3D12 host with JAXE_MIP_TILES=1"]
fn nonaligned_standard_level_survives_roundtrip_with_its_packed_tail() {
    assert!(enabled());
    let h = host().unwrap();
    // Force only the lack of unaligned BC support. At mip 2 the requested
    // top level is 513 x 512, so the real layout retains the 2052-wide base.
    let _tail = legacy_bc7_tail();
    let key = [3, 0, 0, 0, 2052, 0, 2048, 1 | (12 << 16), 98, 1, 0, 0, 0, 0];
    let shape = crate::texevents::handle_shape(&key, 2).unwrap();
    assert_eq!(shape.levels(), (0, 2));
    let t = Hosted::for_handle(&shape).unwrap();
    assert_eq!(t.desc().Width, 2052);
    let n = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    crate::mips::test_queue([upload(h, &t, 2, 0x7f), upload(h, &t, 11, 0x35)]);
    h.texture_send(n, None);
    assert!(t.test_tiled());
    assert_eq!(t.first_backed(), 2);
    assert_eq!(MAPS.load(Relaxed), 1);
    read_mips(h, &[(&t, 2, 0x7f), (&t, 11, 0x35)]);
    eprintln!(
        "verified 513 x 512 level and packed tail in {} bytes",
        t.bytes().unwrap()
    );
    drop(t);
    finish_and_wait_for_tiles(n, 0);
    assert_eq!(arena::stats().1, 0);
}

#[test]
#[ignore = "isolated D3D12 host, JAXE_STREAM_WORK=1"]
fn unrelated_submission_leaves_copy_pending_until_a_reader() {
    let h = host().unwrap();
    assert!(crate::stream_work::copy_waits() && super::super::stream_copy::enabled());
    let image = crate::texevents::queued_bc7_fixture(0x71);
    let graphics_calls = || crate::host::HOST_ECL_CALLS.load(Ordering::Relaxed);
    let initial = graphics_calls();
    let next = || STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    h.texture_send(next(), Some(&[]));
    assert!(!image.ready());
    let other = crate::texevents::queued_bc7_fixture(0x33);
    h.texture_send(next(), Some(&[]));
    assert!(!image.ready() && !other.ready());
    assert_eq!(
        graphics_calls(),
        initial,
        "unrelated uploads sent a graphics list"
    );
    let first = image.made().unwrap().as_raw() as usize;
    h.texture_send(next(), Some(&[first]));
    assert!(image.ready() && !other.ready());
    assert!(graphics_calls() > initial);
    // Unknown bindless coverage must publish the second pending image.
    h.texture_send(next(), None);
    assert!(other.ready());
    read_mips(h, &[(&image, 0, 0x71), (&image, 11, 0x71), (&other, 0, 0x33)]);
    // Oversized batches must still reach a reader via the graphics queue.
    super::super::stream_copy::exhaust_budget();
    let fallback = crate::texevents::queued_bc7_fixture(0x55);
    let sent = next();
    h.texture_send(sent, Some(&[]));
    assert!(fallback.ready());
    read_mips(h, &[(&fallback, 0, 0x55), (&fallback, 11, 0x55)]);
    FINISHED.store(sent, Ordering::Release);
    bury(sent);
}

// Use a fresh process for each case. The host, counters and budget are global.
fn shared_copy_boundary(extra: u64) {
    use crate::host::{diagnostic_tests, stream_copy};
    let h = host().unwrap();
    assert!(crate::stream_work::copy_waits() && stream_copy::enabled());
    assert!(stream_copy::shared_budget());
    let graphics = std::env::var("JAXE_COPY_ON_GRAPHICS").as_deref() == Ok("1");
    diagnostic_tests::overlapping_uploads(graphics);
    // 592 bytes supplied, 64 fully overwritten. Includes a single write
    // and an ordered heap batch. Both recorders must charge exactly 528.
    let (image, bytes) = crate::texevents::queued_bc7_with_size(0x71);
    stream_copy::account(|| stream_copy::FRAME_BYTES - 528 - bytes + extra);
    let next = || STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    h.texture_send(next(), Some(&[]));
    let fell_back = image.ready();
    let sent = next();
    h.texture_send(sent, None);
    assert!(image.ready());
    read_mips(h, &[(&image, 0, 0x71), (&image, 11, 0x71)]);
    FINISHED.store(sent, Ordering::Release);
    bury(sent);
    assert_eq!(fell_back, extra > 0, "graphics uploads={graphics}, excess={extra}");
}

#[test]
#[ignore = "isolated D3D12 host with shared COPY budget and texture queue"]
fn retained_uploads_allow_an_exact_fit_on_copy() {
    shared_copy_boundary(0);
}

#[test]
#[ignore = "isolated D3D12 host with shared COPY budget and texture queue"]
fn one_byte_over_the_shared_budget_falls_back_to_graphics() {
    shared_copy_boundary(1);
}

#[test]
#[ignore = "isolated D3D12 host with JAXE_MIP_TILES=1"]
fn adds_a_physical_level_on_the_same_resource_and_preserves_tail() {
    let h = host().unwrap();
    let key = crate::texevents::BC7_HANDLE_KEY;
    // The suffix of a 4096-square BC7 image from level 1 exceeds the
    // maximum single lease. It must keep its original compact layout.
    let mut large = key;
    large[4] = 4096;
    large[6] = 4096;
    large[7] = 1 | (13 << 16);
    let mut compact = crate::texevents::handle_shape(&large, 1).unwrap();
    assert!(Hosted::promote(&large, &mut compact).is_none());
    assert_eq!(super::NO_ROOM.load(Relaxed), 1);
    assert_eq!(super::FALLBACK.load(Relaxed), 0);
    let fallback = Hosted::for_handle(&compact).unwrap();
    assert_eq!(compact.levels(), (1, 1));
    assert_eq!(fallback.desc().Width, 2048);
    assert!(!fallback.test_tiled());

    let mut shape = crate::texevents::handle_shape(&key, 2).unwrap();
    assert_eq!(shape.levels(), (2, 2));
    let t = Hosted::promote(&key, &mut shape).unwrap();
    assert!(t.test_tiled());
    assert_eq!(shape.levels(), (0, 2));
    let n = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    crate::mips::test_queue([upload(h, &t, 2, 0x22), upload(h, &t, 11, 0x11)]);
    h.texture_send(n, None);
    read_mips(h, &[(&t, 2, 0x22), (&t, 11, 0x11)]);
    let resource = t.made().unwrap().clone();
    let before = t.bytes().unwrap();
    t.grow(2, 1).unwrap();
    assert!(t.grow(2, 1).is_none());
    assert!(t.bytes().unwrap() > before);
    let n = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    crate::mips::test_queue([upload(h, &t, 1, 0x44)]);
    h.texture_send(n, None);
    assert_eq!(t.made().unwrap(), &resource);
    read_mips(h, &[(&t, 1, 0x44), (&t, 2, 0x22), (&t, 11, 0x11)]);
}

#[test]
#[ignore = "isolated D3D12 process with JAXE_MIP_TILES=1"]
fn override_clear_preserves_streamed_detail_after_growth() {
    check_override_restore(true, true);
}

#[test]
#[ignore = "isolated D3D12 process with JAXE_MIP_TILES=1"]
fn override_clear_preserves_the_unchanged_suffix() {
    check_override_restore(false, true);
}

#[test]
#[ignore = "isolated D3D12 process with JAXE_MIP_TILES=1"]
fn override_waits_until_in_place_growth_has_published() {
    check_override_restore(true, false);
}

fn check_override_restore(grow: bool, painted: bool) {
    use crate::mips;
    let h = host().unwrap();
    let content = mips::Content { path: 3, index: 7 };
    let handle = mips::hand_out(&mips::Range {
        kind: mips::Kind::InPlace,
        texinfo: 0,
        class: 0,
        desc: crate::texevents::BC7_HANDLE_KEY,
        first: 2,
        size: 1 << 20,
        cpu_read: false,
        shifted: false,
        content: Some(content),
    });
    let send = || {
        let n = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
        h.texture_send(n, None);
    };
    let (t, base) = mips::publish_test_levels(handle, |t, a, b| {
        assert_eq!(a, 2);
        mips::test_queue((a..b).map(|s| upload(h, t, s, 0x22)));
    });
    send();
    assert_eq!(base, 0);
    assert!(t.test_tiled());
    read_mips(h, &[(&t, 2, 0x22), (&t, 11, 0x22)]);
    let (paint, green) = crate::texture_override::solid_green_bc7();
    let paints = [(content, paint)];
    if painted {
        assert_eq!(mips::repaint_many(&paints), 1);
        send();
        read_bc7_blocks(h, &[(&t, 2, green)]);
        let backup = mips::source_of(&t);
        read_mips(h, &[(&backup, 2, 0x22), (&backup, 11, 0x22)]);
    }
    let (active, base) = if grow {
        mips::set_levels(handle, 1);
        if !painted {
            assert_eq!(mips::repaint_new(&paints), 0);
        }
        let (after, base) = mips::publish_test_levels(handle, |t, a, b| {
            assert_eq!(b, a + 1);
            mips::test_queue([upload(h, t, a, 0x44)]);
        });
        send();
        read_mips(h, &[(&after, 1 - base, 0x44)]);
        assert_eq!(mips::repaint_new(&paints), 1);
        send();
        read_bc7_blocks(h, &[(&after, 1 - base, green), (&after, 2 - base, green)]);
        (after, base)
    } else {
        (t.clone(), base)
    };
    assert!(mips::restore_many(&[content]) > 0);
    send();
    read_mips(h, &[(&active, 2 - base, 0x22), (&active, 11 - base, 0x22)]);
    if grow {
        read_mips(h, &[(&active, 1 - base, 0x44)]);
        assert_eq!(std::sync::Arc::ptr_eq(&t, &active), !painted);
    }
    mips::release(handle);
}

#[test]
#[ignore = "isolated D3D12 device with mip tiles and native uploads"]
fn consecutive_uploads_keep_the_last_mip_and_preserve_intervening_copies() {
    crate::native_trials::start();
    let h = host().unwrap();
    let shape = legacy_bc7_tail();
    let a = Hosted::for_handle(&shape).unwrap();
    let b = Hosted::for_handle(&shape).unwrap();
    let n = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    crate::mips::test_queue([
        upload(h, &a, 10, 0x11),
        upload(h, &a, 10, 0x22),
        Op::Copy { from: a.clone(), into: b.clone(), subresources: vec![(10, 10)] },
        upload(h, &a, 10, 0x33),
        upload(h, &a, 11, 0x44),
        upload(h, &b, 11, 0x55),
    ]);
    h.texture_send(n, None);
    read_mips(h, &[(&a, 10, 0x33), (&a, 11, 0x44), (&b, 10, 0x22), (&b, 11, 0x55)]);
    assert_eq!(crate::native_trials::OVERWRITTEN.load(Relaxed),
               u64::from(crate::native_trials::options().uploads));
    if crate::native_trials::options().uploads && crate::native_trials::profile() {
        assert_eq!(crate::native_trials::UPLOAD_OPS.get(), 5);
        assert_eq!(crate::native_trials::SAME_TARGET.get(), 2);
    }
    drop((a, b));
    finish_and_wait_for_tiles(n, 0);
}
