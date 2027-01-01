use super::*;
use crate::{host::transition, hostmem::Pool};

#[test]
fn default_fog_uses_three_quarters_without_adapter_selection() {
    assert_eq!(default_fog_percent(), 75);
}

#[test]
fn classified_fog_needs_both_lists_at_the_same_table() {
    let mut pair = Pending::default();
    assert!(!pair.follows(LAST, 32));
    assert!(!pair.follows(FULL, 32));
    assert!(!pair.follows(LAST, 64));
    assert!(!pair.follows(FULL, 32));
    assert!(!pair.follows("unrelated", 32));
    assert!(!pair.follows(LAST, 32));
    assert!(!pair.follows(FULL, 32));
    assert!(pair.follows(LAST, 32));
    assert!(!pair.follows(LAST, 32));
    assert!(pair.follows("e1a4af1d3785a7ab", 64));
}

#[test]
fn larger_fog_only_splits_when_a_list_can_overflow() {
    assert!(!needs_split((2560, 1440), 100));
    assert!(!needs_split((3840, 2160), 50));
    assert!(needs_split((3840, 2160), 75));
    assert!(needs_split((3840, 2160), 100));
    assert!(needs_split((3440, 1440), 100));
    assert!(needs_split((u32::MAX, u32::MAX), 100));
}

#[test]
fn filter_compiles_and_only_known_fog_outputs_match() {
    crate::host::compile(
        include_str!("../fog.hlsl"),
        windows::core::s!("main"),
        windows::core::s!("cs_5_1"),
    )
    .unwrap();
    assert_eq!(layout(FULL), layout(LAST));
    assert_eq!(layout(LAST), Some([120, 176, 200]));
    assert_eq!(layout("db967f7b25eba39a"), Some([112, 168, 192]));
    assert_eq!(layout("022eb4531da1421b"), None);
    let valid = [
        DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R32_UINT,
        DXGI_FORMAT_R10G10B10A2_UNORM,
    ]
    .map(desc);
    assert_eq!(size(valid), Some([W, H]));
    for index in 0..3 {
        let mut bad = valid;
        bad[index].Width -= 1;
        assert_eq!(size(bad), None);
        bad = valid;
        bad[index].Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        assert_eq!(size(bad), None);
        bad = valid;
        bad[index].DepthOrArraySize = 2;
        assert_eq!(size(bad), None);
    }
}

const W: u32 = 17;
const H: u32 = 9;
const PITCH: u32 = 256;
const BYTES: u64 = PITCH as u64 * H as u64;

fn desc(format: DXGI_FORMAT) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: W.into(),
        Height: H,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: if format == DXGI_FORMAT_R32_FLOAT {
            D3D12_RESOURCE_FLAG_NONE
        } else {
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        },
        ..Default::default()
    }
}

fn footprint(buffer: &ID3D12Resource, format: DXGI_FORMAT) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: borrowed only for the immediate copy on the live list.
        pResource: unsafe { std::mem::transmute_copy(buffer) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: W,
                    Height: H,
                    Depth: 1,
                    RowPitch: PITCH,
                },
            },
        },
    }
}

fn at(texture: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: borrowed only for the immediate copy on the live list.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    }
}

#[test]
#[ignore = "requires D3D12 with typed UAV loads"]
fn gpu_checkerboard_smooths_without_crossing_depth_or_changing_alpha() {
    let h = host().unwrap();
    eprintln!("Fog test on {}", h.adapter_name());
    let pass = Pass::new(&h.device).unwrap();
    let list = h.new_list().unwrap();
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let copy = D3D12_RESOURCE_STATE_COPY_DEST;
    let formats = [
        DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R32_UINT,
        DXGI_FORMAT_R10G10B10A2_UNORM,
    ];
    let gray = |v: u32| (16 << 27) | v | (v << 9) | (v << 18);
    let blue = (22 << 27) | (256 << 18);
    let edge = 9;
    let mut uploads = Vec::new();
    let mut textures = Vec::new();
    let back = [0, 1].map(|_| h.read_back_buffer(Pool::ReadBack, BYTES).unwrap());
    // SAFETY: all three single-layer textures use matching, aligned footprints.
    // Upload and readback allocations stay live through synchronous execution.
    unsafe {
        for (i, format) in formats.into_iter().enumerate() {
            let mut resource: Option<ID3D12Resource> = None;
            h.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &desc(format),
                    copy,
                    None,
                    &mut resource,
                )
                .unwrap();
            let resource = resource.unwrap();
            let (upload, ptr) = h.upload_buffer(Pool::Upload, BYTES).unwrap();
            for y in 0..H {
                for x in 0..W {
                    let odd = (x + y) % 2 == 1;
                    let pixel = match i {
                        0 => if x < edge { 1f32 } else { 1.04f32 }.to_bits(),
                        1 if x >= edge => gray(384),
                        // Keep this outside both 5x5 checkerboard samples.
                        1 if x == 6 && y == 4 => blue,
                        1 => gray(if odd { 256 } else { 448 }),
                        _ => {
                            ((x % 4) << 30)
                                | if x >= edge {
                                    1000
                                } else if odd {
                                    200
                                } else {
                                    600
                                }
                        }
                    };
                    ptr.add((y * PITCH + x * 4) as usize)
                        .cast::<u32>()
                        .write_unaligned(pixel);
                }
            }
            upload.Unmap(0, None);
            list.list
                .CopyTextureRegion(&at(&resource), 0, 0, 0, &footprint(&upload, format), None);
            let state = if i == 0 {
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
            } else {
                uav
            };
            list.list
                .ResourceBarrier(&[transition(&resource, copy, state)]);
            uploads.push(upload);
            textures.push(resource);
        }
        assert!(!pass.record(&list, [&textures[0], &textures[2], &textures[1]], true));
        assert!(pass.record(&list, [&textures[0], &textures[1], &textures[2]], true));
        for (i, out) in back.iter().enumerate() {
            let src = &textures[1 + i];
            list.list
                .ResourceBarrier(&[transition(src, uav, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.list
                .CopyTextureRegion(&footprint(out, formats[i + 1]), 0, 0, 0, &at(src), None);
        }
        list.close();
        h.execute(&[&list]);
        for (i, out) in back.iter().enumerate() {
            let mut data = std::ptr::null_mut();
            out.Map(0, None, Some(&mut data)).unwrap();
            let pixel = |x: u32, y: u32| {
                data.cast::<u8>()
                    .add((y * PITCH + x * 4) as usize)
                    .cast::<u32>()
                    .read_unaligned()
            };
            for y in 0..H {
                for x in 0..W {
                    let v = pixel(x, y);
                    if i == 1 {
                        assert_eq!(v >> 30, x % 4);
                    }
                    if x >= edge {
                        assert_eq!(
                            v,
                            if i == 0 {
                                gray(384)
                            } else {
                                ((x % 4) << 30) | 1000
                            },
                            "{x} {y}"
                        );
                    }
                }
            }
            if i == 0 {
                assert_eq!(pixel(2, 2), gray(352));
                assert_eq!(pixel(3, 2), gray(352));
                let at_dot = pixel(6, 4);
                // A spike replaces a gray pixel. The center's weight after
                // both passes is 36/256. Its missing red drops 352 to 289.
                assert_eq!(at_dot & 511, 289);
                assert!((at_dot >> 27) <= 16);
                assert!(((at_dot >> 18) & 511) < 400);
            } else {
                assert_eq!(pixel(2, 2) & 1023, 400);
                assert_eq!(pixel(3, 2) & 1023, 400);
            }
            out.Unmap(0, None);
        }
        assert_eq!(h.log_messages(), None);
        h.device.GetDeviceRemovedReason().unwrap();
    }
}
