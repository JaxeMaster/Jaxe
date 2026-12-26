//! Run with `cargo run --release -p jaxe-formats --example texture_layout_bench`.
//! Compare with `JAXE_FAST_DETILE=0` vs `JAXE_FAST_DETILE=1`.

use std::hint::black_box;
use std::time::Instant;

use jaxe_formats::texture::{Dimension, Swizzle, Texture, TextureDesc};

// Include the tile index in the data so permuting entire 256-byte tiles
// changes the output hash as well as permuting bytes inside a tile.
fn tiled_data(size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| ((i as u32).wrapping_mul(0x9e37_79b9) >> 24) as u8)
        .collect()
}

fn main() {
    const CALLS: u64 = 50_000;
    let base = TextureDesc {
        dimension: Dimension::Tex2d,
        width: 512,
        height: 512,
        depth_or_array: 1,
        mips: 0,
        format: 98, // BC7
        samples: 1,
        swizzle: Swizzle::SW_64KB_D,
    };
    let cases = [
        ("BC7 64KB_D", base),
        (
            "BC1 64KB_S",
            TextureDesc {
                format: 71,
                swizzle: Swizzle::SW_64KB_S,
                ..base
            },
        ),
        (
            "RGBA8 4KB_D",
            TextureDesc {
                format: 28,
                swizzle: Swizzle::SW_4KB_D,
                ..base
            },
        ),
        (
            "R8 64KB_S",
            TextureDesc {
                format: 61,
                swizzle: Swizzle::SW_64KB_S,
                ..base
            },
        ),
        (
            "RGBA8 volume 64KB_S",
            TextureDesc {
                dimension: Dimension::Tex3d,
                width: 128,
                height: 128,
                depth_or_array: 64,
                format: 28,
                swizzle: Swizzle::SW_64KB_S,
                ..base
            },
        ),
        (
            "RGBA8 linear",
            TextureDesc {
                format: 28,
                swizzle: Swizzle::LINEAR,
                ..base
            },
        ),
    ];

    for (name, desc) in cases {
        let mut samples = [0.0; 7];
        black_box(Texture::new(black_box(&desc)).unwrap());
        let mut checksum = 0u64;
        for sample in &mut samples {
            let start = Instant::now();
            for i in 0..CALLS {
                let desc = TextureDesc {
                    width: desc.width + (i % 32) as u32,
                    ..desc
                };
                let texture = black_box(Texture::new(black_box(&desc)).unwrap());
                let layout = &texture.planes[0].layout;
                checksum =
                    checksum.wrapping_add(texture.size + layout.offset(0, 7, 11, 0).unwrap());
            }
            *sample = start.elapsed().as_secs_f64() * 1e9 / CALLS as f64;
        }
        samples.sort_by(f64::total_cmp);
        println!("{name:22} {:8.1} ns/layout  {checksum}", samples[3]);
    }

    println!();
    let detile_cases = [
        ("BC7 2048x2048 64KB_S", 2048u32, 2048u32, 98u32, Swizzle::SW_64KB_S),
        ("BC7 2048x2048 64KB_D", 2048, 2048, 98, Swizzle::SW_64KB_D),
        ("BC1 2048x2048 64KB_S", 2048, 2048, 71, Swizzle::SW_64KB_S),
        ("BC1 2048x2048 64KB_D", 2048, 2048, 71, Swizzle::SW_64KB_D),
        ("RGBA8 1024x1024 64KB_S", 1024, 1024, 28, Swizzle::SW_64KB_S),
        ("RGBA8 1024x1024 64KB_D", 1024, 1024, 28, Swizzle::SW_64KB_D),
    ];
    for (name, w, h, format, swizzle) in detile_cases {
        let tex = Texture::new(&TextureDesc {
            dimension: Dimension::Tex2d,
            width: w,
            height: h,
            depth_or_array: 1,
            mips: 1,
            format,
            samples: 1,
            swizzle,
        })
        .unwrap();
        let layout = &tex.planes[0].layout;
        let m = layout.mips[0];
        let row_bytes = m.width as usize * layout.desc.element_bytes as usize;
        let pitch = row_bytes.next_multiple_of(256);
        let dst_len = pitch * m.height as usize;
        let tiled = tiled_data(layout.size as usize);
        let mut linear = vec![0u8; dst_len];
        let iters = 64u32;
        layout
            .detile(black_box(&tiled), 0, 0, black_box(&mut linear), pitch, dst_len)
            .unwrap();
        let mut samples = [0.0; 7];
        let active_bytes = row_bytes as f64 * m.height as f64;
        for sample in &mut samples {
            let start = Instant::now();
            for _ in 0..iters {
                layout
                    .detile(black_box(&tiled), 0, 0, black_box(&mut linear), pitch, dst_len)
                    .unwrap();
            }
            let secs = start.elapsed().as_secs_f64();
            *sample = active_bytes * f64::from(iters) / secs / 1e9;
        }
        samples.sort_by(f64::total_cmp);
        println!("{name:24} {:7.2} GB/s  ({} B)", samples[3], linear[0]);
    }

    println!();
    let partial_cases = [
        ("RGBA8 63x27 64KB_D", 63u32, 27u32, 28u32, Swizzle::SW_64KB_D, 65_536u32),
        ("RGBA8 63x32 64KB_D", 63, 32, 28, Swizzle::SW_64KB_D, 65_536),
        ("RGBA8 127x63 64KB_D", 127, 63, 28, Swizzle::SW_64KB_D, 16_384),
        ("RGBA8 64x32 64KB_D", 64, 32, 28, Swizzle::SW_64KB_D, 65_536),
        ("RGBA8 128x64 64KB_D", 128, 64, 28, Swizzle::SW_64KB_D, 16_384),
        ("RGBA8 64x32 LINEAR", 64, 32, 28, Swizzle::LINEAR, 65_536),
        ("BC7 2039x1979 64KB_S", 2039, 1979, 98, Swizzle::SW_64KB_S, 64),
        ("BC7 2039x1979 64KB_D", 2039, 1979, 98, Swizzle::SW_64KB_D, 64),
    ];
    for (name, w, h, format, swizzle, calls) in partial_cases {
        let tex = Texture::new(&TextureDesc {
            dimension: Dimension::Tex2d,
            width: w,
            height: h,
            depth_or_array: 1,
            mips: 1,
            format,
            samples: 1,
            swizzle,
        })
        .unwrap();
        let layout = &tex.planes[0].layout;
        let m = layout.mips[0];
        let row_bytes = m.width as usize * layout.desc.element_bytes as usize;
        let pitch = row_bytes.next_multiple_of(256);
        let dst_len = pitch * m.height as usize;
        let tiled: Vec<u8> = tiled_data(layout.size as usize);
        let mut linear = vec![0xccu8; dst_len];
        let start = Instant::now();
        for _ in 0..calls {
            layout
                .detile(black_box(&tiled), 0, 0, black_box(&mut linear), pitch, dst_len)
                .unwrap();
        }
        let mean_ns = start.elapsed().as_secs_f64() * 1e9 / f64::from(calls);
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for &b in &linear {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        println!("{name:24} {:8.1} ns/call  ({calls} calls, fnv={hash:016x})", mean_ns);
    }
}
