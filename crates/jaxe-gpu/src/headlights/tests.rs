use crate::{
    host::{host, transition},
    hostmem::Pool,
};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const W: u32 = 384;
const H: u32 = 128;
const PITCH: u32 = (W * 4).next_multiple_of(256);
const BYTES: u64 = (PITCH * H) as u64;
const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R11G11B10_FLOAT;

#[test]
fn daylight_and_missing_or_invalid_clocks_skip_the_filter() {
    assert!(!super::night(None));
    assert!(!super::recent(u64::MAX, 0));
    assert!(!super::recent(10, 0));
    assert!(super::recent(10, 18));
    assert!(!super::recent(10, 19));
    for hour in -1..=24 {
        assert_eq!(
            super::night(Some(hour)),
            (0..6).contains(&hour) || (20..24).contains(&hour)
        );
    }
}

#[test]
fn staggered_recording_keeps_history_but_stale_or_reversed_frames_reset() {
    // The FSR worker can arrive after this frame's bloom was recorded.
    let samples = [(11, 40), (12, 41), (12, 42), (14, 43), (15, 44)];
    assert!(
        samples
            .windows(2)
            .all(|pair| super::continuous(pair[0], pair[1]))
    );
    for next in [(14, 45), (16, 43), (18, 45), (16, 47)] {
        assert!(!super::continuous((15, 44), next));
    }
}

const HDR: DXGI_FORMAT = DXGI_FORMAT_R9G9B9E5_SHAREDEXP;
const SOURCE_PITCH: u32 = (W * 2 * 4).next_multiple_of(256);
const SOURCE_BYTES: u64 = (SOURCE_PITCH * H * 2) as u64;

fn location(r: &ID3D12Resource, buffer: bool, format: DXGI_FORMAT) -> D3D12_TEXTURE_COPY_LOCATION {
    let (width, height, pitch) = if format == HDR {
        (W * 2, H * 2, SOURCE_PITCH)
    } else {
        (W, H, PITCH)
    };
    // SAFETY: the test holds each resource through execution.
    let p = unsafe { std::mem::transmute_copy(r) };
    if !buffer {
        return D3D12_TEXTURE_COPY_LOCATION {
            pResource: p,
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
    }
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: p,
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: width,
                    Height: height,
                    Depth: 1,
                    RowPitch: pitch,
                },
            },
        },
    }
}

fn upload_texture(
    list: &crate::host::HostList,
    buffer: &ID3D12Resource,
    format: DXGI_FORMAT,
) -> ID3D12Resource {
    let source = format == HDR;
    let scale = if source { 2u32 } else { 1 };
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: each buffer matches its footprint and outlives the copy.
    unsafe {
        host()
            .unwrap()
            .device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: (W * scale).into(),
                    Height: H * scale,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Flags: if source {
                        D3D12_RESOURCE_FLAG_NONE
                    } else {
                        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
                    },
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut texture,
            )
            .unwrap();
        let texture = texture.unwrap();
        list.list.CopyTextureRegion(
            &location(&texture, false, format),
            0,
            0,
            0,
            &location(buffer, true, format),
            None,
        );
        let state = if source {
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
        } else {
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS
        };
        list.list
            .ResourceBarrier(&[transition(&texture, D3D12_RESOURCE_STATE_COPY_DEST, state)]);
        texture
    }
}

fn run(
    pass: Option<&super::Pass>,
    serial: u64,
    hdr: &[u8],
    light: &[u8],
    motion: &[u8],
    fsr4: bool,
) -> Vec<u8> {
    let h = host().unwrap();
    let list = h.new_list().unwrap();
    let upload = |bytes: &[u8]| {
        let (r, p) = h.upload_buffer(Pool::Upload, bytes.len() as u64).unwrap();
        // SAFETY: fresh mapped allocation of this exact byte length.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
            r.Unmap(0, None);
        }
        r
    };
    assert_eq!(hdr.len(), SOURCE_BYTES as usize);
    assert_eq!(light.len(), BYTES as usize);
    assert_eq!(motion.len(), SOURCE_BYTES as usize);
    let source = upload(hdr);
    let data = upload(light);
    let flow = upload(motion);
    let back = h.read_back_buffer(Pool::ReadBack, BYTES).unwrap();
    list.note_gpu_work();
    let scene = upload_texture(&list, &source, HDR);
    let glow = upload_texture(&list, &data, FORMAT);
    let mv = super::Motion {
        scene: scene.clone(),
        data: flow,
        queue: list.kind,
        render: [W * 2, H * 2],
        pitch: SOURCE_PITCH,
        scale: [1., 1.],
        height: 2 * H,
        fsr4,
        recorded: serial,
        serial,
        reset: false,
    };
    // SAFETY: the upload and readback use the same aligned footprint. Hold
    // all backing resources through the synchronous device test.
    unsafe {
        if let Some(pass) = pass {
            assert!(pass.record(&list, &scene, &glow, glow.GetDesc(), &mv));
        } else {
            let mut store = super::SNAPSHOTS.lock().unwrap();
            store.slots.clear();
            store.slots.push(super::Motion {
                recorded: crate::frame::current(),
                ..mv
            });
            drop(store);
            let start = std::time::Instant::now();
            assert!(super::after(&list, &scene, &glow, glow.GetDesc()));
            eprintln!("first night recording took {:?}", start.elapsed());
        }
        list.list.ResourceBarrier(&[transition(
            &glow,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.list.CopyTextureRegion(
            &location(&back, true, FORMAT),
            0,
            0,
            0,
            &location(&glow, false, FORMAT),
            None,
        );
        list.close();
        h.execute(&[&list]);
        let mut p = std::ptr::null_mut();
        back.Map(0, None, Some(&mut p)).unwrap();
        let result = std::slice::from_raw_parts(p.cast::<u8>(), BYTES as usize).to_vec();
        back.Unmap(0, None);
        h.device.GetDeviceRemovedReason().unwrap();
        assert_eq!(h.log_messages(), None);
        result
    }
}

#[test]
#[ignore = "requires D3D12"]
fn alternating_lamps_keep_their_glow_and_leave_road_and_occlusion_intact() {
    let pass = super::Pass::new(&host().unwrap().device).unwrap();
    let mut totals = Vec::new();
    for f in 0..55u32 {
        // RGB9E5 neutral emitter. Background and road include bright pixels
        // but no compact emitter to support an adjustment.
        let mut hdr = vec![0u32; (SOURCE_BYTES / 4) as usize];
        let white = |e: u32| (e << 6) | (e << 17) | (e << 27);
        let mut bloom = vec![white(14); (W * H) as usize];
        let mut flow = vec![0xbc00u32; hdr.len()]; // motion (-1, 0)
        let x = 190 + f as usize;
        let y = 120usize;
        for (i, p) in [x, x + 44].into_iter().enumerate() {
            if f == 26 {
                continue;
            }
            for dx in 0..3 {
                for dy in 0..3 {
                    hdr[(y + dy) * 768 + p + dx] = (31u32 << 27) | (384 << 18) | (384 << 9) | 384;
                }
            }
            bloom[(y / 2) * 384 + p / 2] = white(match f {
                36 if i == 0 => 23,
                27..=42 => [20, 22][i],
                43.. => [22, 20][i],
                _ if (f as usize + i) % 2 == 0 => 20,
                _ => 22,
            });
            if f == 25 {
                for j in 1..=3 {
                    for a in 0..5 {
                        flow[(y + j) * 768 + p + a] = 0x4800;
                    }
                }
            }
        }
        let bytes = |data: &[u32]| {
            data.iter()
                .flat_map(|x| x.to_le_bytes())
                .collect::<Vec<_>>()
        };
        let before = bytes(&bloom);
        let after = run(Some(&pass), f as u64, &bytes(&hdr), &before, &bytes(&flow), true);
        if (25..=27).contains(&f) {
            assert_eq!(
                after, before,
                "occlusion, off and restart must be untouched"
            );
            continue;
        }
        let mut vals = [0f32; 2];
        for (p, v) in after.chunks_exact(4).enumerate() {
            let bits = u32::from_le_bytes(v.try_into().unwrap());
            if let Some(i) = [(y / 2) * 384 + x / 2, (y / 2) * 384 + (x + 44) / 2]
                .iter()
                .position(|&q| q == p)
            {
                vals[i] =
                    2f32.powi(((bits >> 6) & 31) as i32 - 15) * (1. + (bits & 63) as f32 / 64.);
            } else {
                assert_eq!(bits, bloom[p], "unrelated pixel {p}");
            }
        }
        match f {
            12..=24 => totals.push(vals),
            // Preserve a sustained fourfold difference while both lamps
            // move. A brief left flash cannot brighten the right bulb.
            28..=35 => assert_eq!(after, before, "steady pair at frame {f}"),
            36..=42 => {
                assert!(vals[0] < 80., "left flash at frame {f} {vals:?}");
                assert_eq!(vals[1], 128., "right lamp at frame {f}");
            }
            54 => {
                assert!(vals[0] > 100., "turn too dim {vals:?}");
                assert!(vals[1] < 55., "turn too bright {vals:?}");
            }
            _ => {}
        }
    }
    let mean = totals.iter().flatten().sum::<f32>() / (2 * totals.len()) as f32;
    let swing = totals
        .windows(2)
        .map(|p| (p[1][0] - p[0][0]).abs())
        .sum::<f32>()
        / (totals.len() - 1) as f32;
    assert!((70.0..90.0).contains(&mean), "mean {mean}");
    assert!(swing < 40., "swing {swing}, unfiltered 96");
}

#[test]
#[ignore = "requires D3D12"]
fn a_second_signal_color_stops_correction_during_the_switch() {
    let pass = super::Pass::new(&host().unwrap().device).unwrap();
    let mut adjusted = [false; 2];
    let bytes = |values: &[u32]| {
        values
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>()
    };
    for f in 0..18usize {
        let mut hdr = vec![0u32; (SOURCE_BYTES / 4) as usize];
        let mut bloom = vec![0u32; (W * H) as usize];
        let flow = vec![0xbc00u32; hdr.len()];
        // Move two signals one pixel per frame. Green fades as the red
        // lens lights up ten pixels to its left.
        for x in [188 + f, 232 + f] {
            let e: u32 = if f % 2 == 0 { 20 } else { 22 };
            if f < 10 {
                hdr[66 * 768 + x] = (31 << 27) | (150 << 18) | (384 << 9);
                bloom[33 * 384 + x / 2] = (e << 17) | ((e - 1) << 27);
            }
            if f >= 8 {
                hdr[66 * 768 + x - 10] = (31 << 27) | 384;
                bloom[33 * 384 + x / 2 - 5] = e << 6;
            }
        }
        let before = bytes(&bloom);
        let after = run(Some(&pass), f as u64, &bytes(&hdr), &before, &bytes(&flow), true);
        if (8..=10).contains(&f) {
            assert_eq!(after, before, "transition or new red history at {f}");
        } else {
            adjusted[usize::from(f >= 10)] |= before != after;
        }
    }
    assert_eq!(
        adjusted,
        [true, true],
        "both single-color controls must run"
    );
}

#[test]
#[ignore = "requires D3D12"]
fn only_fsr4_recovers_mixed_pairs_and_reliable_edge_lamps() {
    let bytes = |values: &[u32]| {
        values
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>()
    };
    let white = |e: u32| (e << 6) | (e << 17) | (e << 27);
    for fsr4 in [false, true] {
        let pass = super::Pass::new(&host().unwrap().device).unwrap();
        let mut previous = None::<[f32; 3]>;
        let mut largest = 0f32;
        for f in 0..16usize {
            let mut hdr = vec![0u32; (SOURCE_BYTES / 4) as usize];
            let mut bloom = vec![white(14); (W * H) as usize];
            let mut flow = vec![0xc600u32; hdr.len()]; // (-6, 0)
            let mut positions = [0; 4];
            // A lamp entering from the left, a moving pair against a
            // different surface and an unrelated single light in the scene.
            for (i, start) in [26, 240, 288, 480].into_iter().enumerate() {
                let x = start + 6 * f;
                let y = 120usize;
                hdr[y * 768 + x] = (31 << 27) | (384 << 18) | (384 << 9) | 384;
                positions[i] = y / 2 * 384 + x / 2;
                bloom[positions[i]] = white(if (f + i) % 2 == 0 { 20 } else { 22 });
                if matches!(i, 1 | 2) {
                    for dy in 0..3 {
                        for dx in 0..4 {
                            flow[(y + dy) * 768 + x + dx] = 0x4600; // (+6, 0)
                        }
                    }
                }
            }
            let before = bytes(&bloom);
            let after = run(Some(&pass), f as u64, &bytes(&hdr), &before, &bytes(&flow), fsr4);
            if !fsr4 || f == 0 {
                assert_eq!(after, before, "older provider or first frame");
                continue;
            }
            let mut current = [0f32; 3];
            for (i, &p) in positions.iter().enumerate() {
                let bits = u32::from_le_bytes(after[4 * p..4 * p + 4].try_into().unwrap());
                if i == 3 {
                    assert_eq!(bits, bloom[p], "isolated light");
                } else {
                    current[i] =
                        2f32.powi(((bits >> 6) & 31) as i32 - 15) * (1. + (bits & 63) as f32 / 64.);
                }
            }
            if f >= 9 {
                let last = previous.unwrap();
                for i in 0..3 {
                    largest = largest.max((current[i] - last[i]).abs());
                }
            }
            previous = Some(current);
        }
        if fsr4 {
            assert!(largest < 40., "largest step {largest}, unfiltered 96");
        }
    }
}

#[test]
#[ignore = "requires D3D12"]
fn slow_mixed_motion_and_overlapping_peaks_keep_the_bulb_without_refilling_cover() {
    let pass = super::Pass::new(&host().unwrap().device).unwrap();
    let bytes = |data: &[u32]| {
        data.iter()
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>()
    };
    let white = |e: u32| (e << 6) | (e << 17) | (e << 27);
    let core = (31u32 << 27) | (384 << 18) | (384 << 9) | 384;
    for f in 0..6usize {
        let mut scene = vec![0u32; (SOURCE_BYTES / 4) as usize];
        let mut glow = vec![white(14); (W * H) as usize];
        let mut motion = vec![0xc000u32; scene.len()]; // (-2, 0)
        let x = 256 + 2 * f;
        let y = 120;
        let bulb = y / 2 * W as usize + x / 2;
        if f != 3 {
            for p in [x, x + 44] {
                scene[y * 768 + p] = core;
                glow[y / 2 * W as usize + p / 2] = white(21);
            }
        }
        if f == 1 || f == 2 {
            // Only the left motion neighborhood disagrees. Its partner
            // provides a two-pixel motion estimate, never its brightness.
            for j in 0..3 {
                motion[(y + j) * 768 + x..(y + j) * 768 + x + 4].fill(0x4600);
            }
        }
        if f == 5 {
            // A second moving maximum covers the edge of the first window.
            scene[y * 768 + x + 7] = core;
        }
        if f == 1 || f == 5 {
            glow[bulb] = white(24);
        } else if f == 2 {
            glow[bulb] = white(17);
        }
        let raw = bytes(&glow);
        let output = run(Some(&pass), f as u64, &bytes(&scene), &raw, &bytes(&motion), true);
        if f == 1 || f == 5 {
            let at = 4 * bulb;
            let bits = u32::from_le_bytes(output[at..at + 4].try_into().unwrap());
            assert!((white(20)..white(22)).contains(&bits), "flash at {f}");
            assert_eq!(output[..at], raw[..at]);
            assert_eq!(output[at + 4..], raw[at + 4..]);
        } else {
            assert_eq!(output, raw, "first sight, partial cover, gap or restart");
        }
    }
}

#[test]
#[ignore = "run alone with JAXE_FSR_PATH and a D3D12 adapter"]
fn first_night_bloom_uses_the_pass_prepared_by_fsr() {
    use std::time::{Duration, Instant};

    crate::fsr::prepare().unwrap();
    // Nighttime alone must never expose an unprepared pass to bloom recording.
    super::set_headlight_hour(Some(22));
    assert!(!super::enabled());
    super::set_headlight_hour(Some(12));
    let (context, code) = crate::fsr::test_context(640);
    assert_eq!(code, crate::ffx::OK);
    assert!(!super::enabled());
    super::set_headlight_hour(Some(22));
    if std::env::var_os("JAXE_STEADY_HEADLIGHTS").is_some_and(|v| v == "0") {
        assert!(!super::START.is_completed());
        assert!(!super::enabled());
        return;
    }
    let start = Instant::now();
    assert!(super::START.is_completed());
    while super::PASS.get().is_none() {
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(super::enabled());
    eprintln!("time until ready {:?}", start.elapsed());
    let prepared = super::PASS.get().unwrap();
    drop(context);
    let (_reused, code) = crate::fsr::test_context(640);
    assert_eq!(code, crate::ffx::OK);
    assert!(std::ptr::eq(prepared, super::PASS.get().unwrap()));
    let dark = vec![0; SOURCE_BYTES as usize];
    let bloom = vec![0; BYTES as usize];
    assert_eq!(run(None, 1, &dark, &bloom, &dark, true), bloom);
    super::set_headlight_hour(Some(12));
    assert!(!super::enabled());
}
