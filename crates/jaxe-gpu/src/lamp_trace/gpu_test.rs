//! Run this test in its own process with JAXE_LAMP_TRACE_DIR set to a
//! disposable directory. No window, title, upscaler or replacement shader.
use super::*;
use std::time::{Duration, Instant};

fn texture(
    list: &HostList,
    format: DXGI_FORMAT,
    value: u8,
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let h = host().unwrap();
    let uav = state == D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let (width, height) = if uav { (512, 192) } else { (1024, 384) };
    let bytes = width * height * 4;
    let (upload, data) = h.upload_buffer(Pool::Upload, bytes.into()).unwrap();
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: all three textures are single-plane, 32 bits per pixel.
    // Row pitches are multiples of 256. The list retains the upload.
    unsafe {
        data.write_bytes(value, bytes as usize);
        upload.Unmap(0, None);
        h.device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: width.into(),
                    Height: height,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Flags: if uav {
                        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
                    } else {
                        D3D12_RESOURCE_FLAG_NONE
                    },
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut resource,
            )
            .unwrap();
        let texture = resource.unwrap();
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&upload),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: width,
                        Height: height,
                        Depth: 1,
                        RowPitch: 4 * width,
                    },
                },
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        list.keep(&upload);
        list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        list.list.ResourceBarrier(&[crate::host::transition(
            &texture,
            D3D12_RESOURCE_STATE_COPY_DEST,
            state,
        )]);
        texture
    }
}

#[test]
#[ignore = "D3D12 enhanced barriers, isolated process with JAXE_LAMP_TRACE_DIR"]
fn clipboard_request_records_unmodified_scene_glow_and_display() {
    let root = PathBuf::from(std::env::var_os("JAXE_LAMP_TRACE_DIR").expect("test output folder"));
    let h = host().unwrap();
    assert!(!barriers::legacy::enabled());
    let id = crate::frame::current();
    let dir = root.join(format!("lamps-{}-{id}", std::process::id()));
    assert!(!dir.exists());
    crate::screenshot::request_file();
    assert_eq!(crate::screenshot::take(), Some(true));
    assert!(!active());
    crate::screenshot::request();
    assert_eq!(crate::screenshot::take(), Some(false));
    assert!(active());
    assert!(screen().is_none());
    let list = h.new_list().unwrap();
    list.note_gpu_work();
    let src = texture(
        &list,
        DXGI_FORMAT_R9G9B9E5_SHAREDEXP,
        0x83,
        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE | D3D12_RESOURCE_STATE_COPY_SOURCE,
    );
    let glow = texture(
        &list,
        DXGI_FORMAT_R11G11B10_FLOAT,
        0x54,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    );
    let back = texture(
        &list,
        DXGI_FORMAT_R8G8B8A8_UNORM,
        0x27,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
    );
    record(&list, &src, &glow, [37, 14, 1]);
    let image = screen().unwrap().display(&list.list, &back).unwrap();
    assert!(screen().is_none());
    list.close();
    assert_eq!(dir.read_dir().unwrap().count(), 0);
    h.execute(&[&list]);
    image.arm();
    drop(image);
    list.reset();
    let deadline = Instant::now() + Duration::from_secs(8);
    for (stage, bytes, value) in [
        ("source-67-1024x384", WIDTH * HEIGHT * 4, 0x83),
        ("bloom-26-512x192", WIDTH * HEIGHT, 0x54),
        ("screen-28-1024x384", WIDTH * HEIGHT * 4, 0x27),
    ] {
        let path = dir.join(format!("{id:06}-{stage}.bin"));
        while !path.metadata().is_ok_and(|m| m.len() == u64::from(bytes)) {
            assert!(Instant::now() < deadline, "missing {stage}");
            std::thread::sleep(Duration::from_millis(10));
        }
        let pixels = std::fs::read(path).unwrap();
        assert_eq!(pixels.len(), bytes as usize);
        assert!(pixels.iter().all(|&b| b == value), "{stage}");
    }
    assert_eq!(dir.read_dir().unwrap().count(), 3);
}
