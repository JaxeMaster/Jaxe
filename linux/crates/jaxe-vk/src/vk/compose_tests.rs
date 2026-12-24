use super::super::harness::{Runner, SAMPLED};
use super::super::image::NativeImageDesc;
use super::super::retile::{GpuRetiler, RetileParams, cmd_transition_image};
use super::*;

const W: u32 = 128;
const H: u32 = 72;
const HUD_W: u32 = W * 3 / 2;
const HUD_H: u32 = H * 3 / 2;

fn upload(
    ctx: &'static VkContext,
    runner: &Runner,
    desc: NativeImageDesc,
    data: &[u8],
) -> NativeImage {
    let image = runner.texture(desc, data).unwrap();
    ctx.submit_one_shot(ctx.graphics_queue(), |cmd| {
        cmd_transition_image(
            ctx,
            cmd,
            image.image,
            VK_IMAGE_ASPECT_COLOR_BIT,
            SAMPLED,
            VK_IMAGE_LAYOUT_GENERAL,
            VK_PIPELINE_STAGE_2_ALL_GRAPHICS_BIT,
            VK_ACCESS_2_SHADER_SAMPLED_READ_BIT,
            VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT,
            VK_ACCESS_2_SHADER_SAMPLED_READ_BIT,
        );
        Ok(())
    })
    .unwrap();
    image
}

const READ: VkImageLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;

fn render(
    runner: &Runner,
    composer: &Composer,
    planes: &[Plane],
    mode: Composition,
    dxgi: u32,
) -> Vec<u8> {
    runner.canvas(&[dxgi], None, W, H).unwrap().capture(|cmd, image, view, extent| {
        composer.record_into(cmd, planes, image, view, extent, READ, mode, None, Overlays::default());
    })
}

fn layer(plane: PerfHud<'_>) -> Overlays<'_> {
    Overlays { layered: Some(plane), ..Default::default() }
}

fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
    let at = ((y * W + x) * 4) as usize;
    bytes[at..at + 4].try_into().unwrap()
}

fn hud() -> Vec<u8> {
    (0..HUD_H)
        .flat_map(|y| {
            (0..HUD_W).flat_map(move |x| {
                if (HUD_W / 2..HUD_W * 7 / 8).contains(&x)
                    && (HUD_H / 4..HUD_H * 3 / 4).contains(&y)
                {
                    if x == HUD_W / 2 {
                        [48, 16, 0, 64]
                    } else if (HUD_W * 3 / 4..HUD_W * 3 / 4 + 3).contains(&x) {
                        [255, 255, 255, 255]
                    } else {
                        [96, 32, 0, 128]
                    }
                } else {
                    [0, 0, 0, 0]
                }
            })
        })
        .collect()
}

#[test]
fn the_colour_filter_corrects_only_the_scene_on_direct_and_scaled_outputs() {
    use std::sync::atomic::AtomicBool;

    static ENABLED: AtomicBool = AtomicBool::new(false);
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let mut composer = Composer::new(ctx, VK_FORMAT_R8G8B8A8_UNORM, Output::Sdr).unwrap();
    composer.colour_filter = &ENABLED;
    let grade = Grade::new(grade::Asked::DEFAULT).unwrap();
    let swatch = |width, height, rgba: [u8; 4]| {
        upload(ctx, &runner, NativeImageDesc::tex2d(28, width, height, 1), &rgba.repeat((width * height) as usize))
    };
    let hud = swatch(W, H, [112, 88, 52, 255]);
    for rgb in [[132u8, 112, 88], [236, 226, 206], [190, 200, 214], [0; 3], [255; 3]] {
        let scene = swatch(W * 2, H * 2, [rgb[0], rgb[1], rgb[2], 255]);
        let planes = [
            Plane { image: &scene, space: Space::Srgb, source: None, placement: None, key: None },
            Plane { image: &hud, space: Space::Srgb, source: None, placement: Some([0.5, 0.0, 1.0, 1.0]), key: None },
        ];
        let want = grade.apply(rgb.map(|c| f32::from(c) / 255.0)).map(|v| (v * 255.0).round() as u8);
        for (enabled, expected) in [(true, want), (false, rgb)] {
            ENABLED.store(enabled, std::sync::atomic::Ordering::SeqCst);
            for mode in [Composition::Scene, Composition::Legacy] {
                let frame = render(&runner, &composer, &planes, mode, 28);
                let scene = pixel(&frame, W / 4, H / 2);
                assert!(
                    scene[..3].iter().zip(expected).all(|(&seen, want)| seen.abs_diff(want) <= 1),
                    "filter={enabled}, scene {rgb:?} became {scene:?}, expected {expected:?}"
                );
                assert_eq!(pixel(&frame, 3 * W / 4, H / 2), [112, 88, 52, 255]);
            }
        }
    }
}

#[test]
fn present_direct_keeps_native_sdr_pixels_with_a_visible_hud() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_B8G8R8A8_UNORM, Output::Sdr).unwrap();
    let scene_bytes: Vec<_> = (0..H)
        .flat_map(|_| {
            (0..W).flat_map(|x| {
                if x < W / 2 && x % 2 == 0 {
                    [224, 176, 120, 255]
                } else {
                    [40, 80, 120, 255]
                }
            })
        })
        .collect();
    let scene = upload(
        ctx,
        &runner,
        NativeImageDesc::tex2d(28, W, H, 1),
        &scene_bytes,
    );
    let hud = upload(
        ctx,
        &runner,
        NativeImageDesc::tex2d(28, HUD_W, HUD_H, 1),
        &hud(),
    );
    for placement in [None, Some([0.25 + 0.5 / W as f32, 0.125, 0.95, 0.875])] {
        let planes = [
            Plane {
                image: &scene,
                space: Space::Srgb,
                source: None,
                placement: None,
                key: None,
            },
            Plane {
                image: &hud,
                space: Space::Srgb,
                source: None,
                placement,
                key: None,
            },
        ];
        let before = render(&runner, &composer, &planes, Composition::Legacy, 87);
        let after = render(&runner, &composer, &planes, Composition::PreserveNativeSdr, 87);
        let mut mislabeled = planes;
        mislabeled[1].space = Space::Pq;
        assert_eq!(
            render(&runner, &composer, &mislabeled, Composition::Legacy, 87),
            render(&runner, &composer,
                &mislabeled,
                Composition::PreserveNativeSdr,
                87
            ),
            "even an RGBA8 source of a PQ plane must stay on the grid"
        );
        let mut changed = 0;
        for y in 0..H {
            for x in 0..W / 4 {
                let [r, g, b, a] = pixel(&scene_bytes, x, y);
                assert_eq!(pixel(&after, x, y), [b, g, r, a], "uncovered scene {x},{y}");
                changed += usize::from(pixel(&before, x, y) != [b, g, r, a]);
            }
        }
        assert!(
            changed > 0,
            "the legacy grid must exercise the scene resampling"
        );
        let got = pixel(&after, W * 5 / 8 + 3, H / 2);
        let want = [60u8, 72, 116, 255];
        assert!(
            got.into_iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1),
            "HUD blend: {got:?}"
        );
    }
}

#[test]
fn present_mixed_sdr_pq_keeps_the_existing_grid_path() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let hud = upload(
        ctx,
        &runner,
        NativeImageDesc::tex2d(28, HUD_W, HUD_H, 1),
        &hud(),
    );
    let pq = (0..H * 3 / 4)
        .flat_map(|y| {
            (0..W * 3 / 4).flat_map(move |x| {
                let code = if (x + y) % 2 == 0 { 520u32 } else { 768 };
                let alpha = if x > W / 2 && y < H / 2 { 1 } else { 3 };
                (code | (code << 10) | (code << 20) | (alpha << 30)).to_le_bytes()
            })
        })
        .collect::<Vec<_>>();
    let scene = upload(
        ctx,
        &runner,
        NativeImageDesc::tex2d(24, W * 3 / 4, H * 3 / 4, 1),
        &pq,
    );
    let planes = [
        Plane {
            image: &hud,
            space: Space::Srgb,
            source: None,
            placement: None,
            key: None,
        },
        Plane {
            image: &scene,
            space: Space::Pq,
            source: None,
            placement: None,
            key: None,
        },
    ];
    for (vk_format, dxgi) in [
        (VK_FORMAT_B8G8R8A8_UNORM, 87),
        (VK_FORMAT_A2B10G10R10_UNORM_PACK32, 24),
    ] {
        let composer = Composer::new(ctx, vk_format, Output::Sdr).unwrap();
        let before = render(&runner, &composer, &planes, Composition::Legacy, dxgi);
        let after = render(&runner, &composer,
            &planes,
            Composition::PreserveNativeSdr,
            dxgi,
        );
        assert_eq!(before, after, "mixed SDR/PQ stays on the existing path");
        let forced = render(&runner, &composer, &planes, Composition::Scene, dxgi);
        let changes = before
            .as_chunks::<4>().0.iter()
            .zip(forced.as_chunks::<4>().0)
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            changes > 0,
            "the test must distinguish forced direct from the grid"
        );
    }
}

#[test]
fn moving_hud_uses_the_presented_pair_and_leaves_no_copy_at_the_real_position() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_R8G8B8A8_UNORM, Output::Sdr).unwrap();
    let extent = VkExtent2D { width: W, height: H };
    let texture = |data: &[u8]| upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), data);
    let scene = texture(&[0, 0, 0, 255].repeat((W * H) as usize));
    let layer = |positions: &[u32]| {
        let mut pixels = vec![0; (W * H * 4) as usize];
        for &x in positions {
            let start = ((36 * W + x) * 4) as usize;
            pixels[start..start + 4].fill(128);
        }
        texture(&pixels)
    };
    let hud = layer(&[57, 63, 68, 91, 109]);
    let before = layer(&[91]);
    let marker = layer(&[57, 63, 68]);
    let after = layer(&[109]);
    let [widget, fixed] = [&marker, &after].map(|image| Plane {
        image, space: Space::Srgb, source: None, placement: None, key: None,
    });
    let placed = place(&[widget.shape()], extent)[0].unwrap();
    let phases = floating::Motion::allocate(ctx, &hud, 2).unwrap();
    ctx.submit_one_shot(ctx.graphics_queue(), |cmd| {
        phases.start(ctx, cmd, before.image);
        let general = (VK_IMAGE_LAYOUT_GENERAL, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT,
            VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT);
        let drawn = (VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
            VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT);
        for (view, remaining) in phases.targets() {
            let image = phases.at(remaining).unwrap();
            assert_ne!(view, image.default_view, "the default view only supports sampling");
            let mut shifted = placed;
            shifted.viewport.x -= remaining * 24.0;
            composer.barrier(cmd, None, &[transition(image.image, general, drawn)]);
            composer.begin(cmd, view, extent, VK_ATTACHMENT_LOAD_OP_LOAD);
            composer.draw_plane(cmd, 0, true, &widget, &shifted);
            composer.draw_plane(cmd, 0, true, &fixed, &placed);
            unsafe { (ctx.dev.cmd_end_rendering)(cmd) };
            composer.barrier(cmd, None, &[transition(image.image, drawn, general)]);
        }
        Ok(())
    }).unwrap();
    let planes = [&scene, &hud].map(|image| Plane { image, space: Space::Srgb, source: None, placement: None, key: None });
    let mut over = composer.split(&planes, extent, true).unwrap();
    composer.cache_layer(&mut over, extent, false).unwrap();
    floating::publish(&hud, 502, 2);
    over.track_hud(502, planes.len());

    let draw = |remaining| runner.canvas(&[28], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        composer.record_layer(cmd, extent, &over, Overlays::default(), remaining);
        composer.combine_layer(cmd, (scene.default_view, VK_IMAGE_LAYOUT_GENERAL),
            (output, view, READ), extent, &over);
    });
    for (remaining, expected) in [(2.0/3.0, 41), (1.0/3.0, 49), (0.0, 57)] {
        let shown = draw(remaining);
        let lit: Vec<_> = (0..W).filter(|&x| pixel(&shown, x, 36)[0] > 0).collect();
        assert_eq!(lit, [expected, expected + 6, expected + 11, 91, 109], "remaining {remaining}");
        assert_eq!(pixel(&shown, expected + 6, 36), pixel(&shown, expected, 36), "draw the overlap once");
    }
    assert_eq!(draw(0.5), draw(0.0), "unavailable phase keeps the real UI");
    over.track_hud(508, planes.len());
    assert!(!over.moving(), "a reused history slot cannot carry motion into a later frame");
}

#[test]
fn a_frame_shown_after_generation_holds_what_the_composer_draws_whole() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_B8G8R8A8_UNORM, Output::Sdr).unwrap();
    let scene_bytes: Vec<_> = (0..H)
        .flat_map(|y| (0..W).flat_map(move |x| [(x * 2) as u8, (y * 3) as u8, ((x + y) % 251) as u8, 255]))
        .collect();
    let scene = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &scene_bytes);
    let hud = upload(ctx, &runner, NativeImageDesc::tex2d(28, HUD_W, HUD_H, 1), &hud());
    let extent = VkExtent2D { width: W, height: H };
    for placement in [None, Some([0.25 + 0.5 / W as f32, 0.125, 0.95, 0.875])] {
        let planes = [
            Plane { image: &scene, space: Space::Srgb, source: None, placement: None, key: None },
            Plane { image: &hud, space: Space::Srgb, source: None, placement, key: None },
        ];
        let whole = render(&runner, &composer, &planes, Composition::PreserveNativeSdr, 87);
        let over = composer.split(&planes, extent, true).expect("two SDR planes over a whole-screen scene split");
        let canvas = runner.canvas(&[87], None, W, H).unwrap();
        let (frame, frame_view) = canvas.colour();
        let shown = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
            composer.record_scene(cmd, &planes, frame, frame_view, extent, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
            composer.record_shown(
                cmd,
                (frame, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL),
                (output, view, READ),
                extent,
                &over,
                None,
                None,
                None,
                &[],
                false,
            );
        });
        assert_eq!(shown, whole, "placement {placement:?}");
        let mut pq = planes;
        pq[1].space = Space::Pq;
        assert!(composer.split(&pq, extent, true).is_none(), "a PQ plane is composed whole, before generation");
        assert!(composer.split(&planes, extent, false).is_none(), "an HDR10 output is composed whole, before generation");
    }
}

#[test]
fn a_frame_shown_after_generation_carries_the_mods_overlay() {
    // With AMD's frame generation the mods' overlay is a plane drawn over each frame shown (`Shown::mod_overlay`),
    // as a present without generation draws it.
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_B8G8R8A8_UNORM, Output::Sdr).unwrap();
    let scene_bytes: Vec<_> = (0..H)
        .flat_map(|y| (0..W).flat_map(move |x| [(x * 2) as u8, (y * 3) as u8, ((x + y) % 251) as u8, 255]))
        .collect();
    let scene = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &scene_bytes);
    let hud = upload(ctx, &runner, NativeImageDesc::tex2d(28, HUD_W, HUD_H, 1), &hud());
    let (mod_w, mod_h) = (32, 16);
    // Premultiplied: a translucent green panel with an opaque red stripe.
    let mod_bytes: Vec<u8> = (0..mod_h)
        .flat_map(|y| (0..mod_w).flat_map(move |x| if y == 7 { [255, 0, 0, 255] } else { [0, (x * 4) as u8, 0, 128] }))
        .collect();
    let mod_image = upload(ctx, &runner, NativeImageDesc::tex2d(28, mod_w, mod_h, 1), &mod_bytes);
    let extent = VkExtent2D { width: W, height: H };
    let planes = [
        Plane { image: &scene, space: Space::Srgb, source: None, placement: None, key: None },
        Plane { image: &hud, space: Space::Srgb, source: None, placement: Some([0.25, 0.125, 0.95, 0.875]), key: None },
    ];
    let (x, y) = (W / 8, H / 4);
    let placement = [
        x as f32 / W as f32,
        y as f32 / H as f32,
        (x + mod_w) as f32 / W as f32,
        (y + mod_h) as f32 / H as f32,
    ];
    let mod_overlay = Some(PerfHud {
        plane: Plane { image: &mod_image, space: Space::Srgb, source: None, placement: Some(placement), key: None },
        query: None,
    });
    // The controls' feedback: the same panel moved half its width right, over the mods' overlay.
    let shift = (mod_w / 2) as f32 / W as f32;
    let moved = [placement[0] + shift, placement[1], placement[2] + shift, placement[3]];
    let controls = Some(PerfHud {
        plane: Plane { image: &mod_image, space: Space::Srgb, source: None, placement: Some(moved), key: None },
        query: None,
    });
    let whole = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        let overlays = Overlays { mod_overlay, ..Default::default() };
        composer.record_with_overlays(cmd, &planes, (output, view, READ), extent, true, None, overlays);
    });
    let both = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        let overlays = Overlays { mod_overlay, controls, ..Default::default() };
        composer.record_with_overlays(cmd, &planes, (output, view, READ), extent, true, None, overlays);
    });
    let over = composer.split(&planes, extent, true).expect("two SDR planes over a whole-screen scene split");
    // Neural rendering returns the scene in PRESENT layout. An identity pass
    // must preserve the title UI, mod overlay and controls in their usual order.
    let resumed = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        use crate::vk::dlssg::{COLOUR, barrier, image_barrier};
        let present = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
        let overlays = Overlays { mod_overlay, controls, ..Default::default() };
        composer.record_scene(cmd, &planes, output, view, extent, present);
        composer.record_over_scene(cmd, (output, view), extent, &over, overlays);
        barrier(ctx, cmd, &[image_barrier(output, COLOUR, present, READ)]);
    });
    assert_eq!(resumed, both, "composing over the scene must draw every overlay exactly once");
    let shown_with = |mod_overlay, controls| {
        let canvas = runner.canvas(&[87], None, W, H).unwrap();
        let (frame, frame_view) = canvas.colour();
        runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
            composer.record_scene(cmd, &planes, frame, frame_view, extent, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
            composer.record_shown(
                cmd,
                (frame, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL),
                (output, view, READ),
                extent,
                &over,
                mod_overlay,
                controls,
                None,
                &[],
                false,
            );
        })
    };
    let shown = shown_with(mod_overlay, None);
    assert_eq!(shown, whole, "the frame shown holds the mods' overlay as a present without generation draws it");
    assert_eq!(pixel(&shown, x + 3, y + 7)[..3], [0, 0, 255], "the overlay's opaque red stripe (BGRA) is on the frame");
    assert_ne!(shown, shown_with(None, None), "without it the frame differs");
    let shown_both = shown_with(mod_overlay, controls);
    assert_eq!(shown_both, both, "the controls' feedback is drawn over the mods' overlay as a present without generation draws it");
    assert_ne!(shown_both, shown, "the controls' feedback is on the frame");
}

/// `W`x`H` of R10G10B10A2 PQ codes, opaque: each texel's code for its column, per channel.
fn pq_columns(ctx: &'static VkContext, runner: &Runner, column: impl Fn(u32) -> [u32; 3]) -> NativeImage {
    let bytes: Vec<u8> = (0..H)
        .flat_map(|_| (0..W).flat_map(|x| {
            let [r, g, b] = column(x);
            (r | g << 10 | b << 20 | 3 << 30).to_le_bytes()
        }))
        .collect();
    upload(ctx, runner, NativeImageDesc::tex2d(24, W, H, 1), &bytes)
}

fn rgb10(bytes: &[u8], x: u32) -> [u32; 3] {
    let packed = u32::from_le_bytes(pixel(bytes, x, H / 2));
    [packed & 0x3ff, (packed >> 10) & 0x3ff, (packed >> 20) & 0x3ff]
}

#[test]
fn a_native_hdr10_plane_preserves_every_pq_code_without_a_grid() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let hdr = |format| VkSurfaceFormatKHR { format, colorSpace: VK_COLOR_SPACE_HDR10_ST2084_EXT };
    let formats = [hdr(VK_FORMAT_A2R10G10B10_UNORM_PACK32), hdr(VK_FORMAT_A2B10G10R10_UNORM_PACK32)];
    let output = super::super::hdr_surface::hdr10_format(&formats).unwrap();
    let composer = Composer::new(ctx, output.format, Output::Hdr10).unwrap();
    let codes: Vec<_> = (0..1024u32)
        .flat_map(|x| (x | (1023 - x) << 10 | (x ^ 0x155) << 20 | 3 << 30).to_le_bytes())
        .collect();
    let image = upload(ctx, &runner, NativeImageDesc::tex2d(24, 32, 32, 1), &codes);
    let plane = Plane { image: &image, space: Space::Pq, source: None, placement: None, key: None };

    let got = runner.canvas(&[24], None, 32, 32).unwrap().capture(|cmd, target, view, extent| {
        let composition = composer.prepare_hdr10(&[plane], extent).unwrap();
        assert!(matches!(composition.hdr, Hdr::Unchanged));
        composer.record_with_overlays(cmd, &[], (target, view, READ), extent, false, Some(&composition), Overlays::default());
    });

    assert!(got == codes, "native PQ codes changed");
}

/// What the splash's probe reads of an HDR title: its PQ codes as the sRGB an SDR plane beside it in HDR10 shows
/// (SDR white at 203 nits, the settings' default), drawn on the card.
#[test]
fn a_pq_plane_on_an_sdr_output_reads_as_the_srgb_it_shows_beside_sdr_planes() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    // PQ 10-bit codes: 594 is 203 nits (SDR white), 520 is 100 nits (linear 0.49 of it).
    let bands = [("SDR white", [594; 3], [255, 255, 255]), ("100 nits", [520; 3], [187, 187, 187]), ("black", [0; 3], [0, 0, 0]), ("BT.2020 red", [594, 0, 0], [255, 0, 0])];
    let image = pq_columns(ctx, &runner, |x| bands[(x * 4 / W) as usize].1);
    let composer = Composer::new(ctx, VK_FORMAT_R8G8B8A8_UNORM, Output::Sdr).unwrap();
    let plane = Plane { image: &image, space: Space::Pq, source: None, placement: None, key: None };
    let got = runner.canvas(&[28], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        composer.record_alone(cmd, &[plane], (output, view), extent, READ);
    });
    for (i, (what, _, want)) in bands.into_iter().enumerate() {
        let [r, g, b, _] = pixel(&got, W * i as u32 / 4 + W / 8, H / 2);
        let near = [r, g, b].iter().zip(want).all(|(&g, w)| g.abs_diff(w) <= 2);
        assert!(near, "{what}: {:?}, want {want:?}", [r, g, b]);
    }
}

/// The splash over an HDR title: SDR planes alone compose in HDR10 at UI white, and a PQ plane keyed with an sRGB
/// colour is keyed by what it shows as SDR.
#[test]
fn an_hdr10_output_takes_sdr_planes_alone_and_keys_a_pq_plane_by_its_sdr_colour() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_A2B10G10R10_UNORM_PACK32, Output::Hdr10).unwrap();
    let fill = |rgba: [u8; 4]| upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &rgba.repeat((W * H) as usize));
    let compose = |planes: &[Plane]| {
        runner.canvas(&[24], None, W, H).unwrap().capture(|cmd, output, view, extent| {
            let composition = composer.prepare_hdr10(planes, extent).expect("an HDR10 composition");
            composer.record_with_overlays(cmd, &[], (output, view, READ), extent, false, Some(&composition), Overlays::default());
        })
    };
    let near = |got: [u32; 3], want: u32| got.iter().all(|c| c.abs_diff(want) <= 3);

    let white = fill([255, 255, 255, 255]);
    let sdr = Plane { image: &white, space: Space::Srgb, source: None, placement: None, key: None };
    let got = rgb10(&compose(&[sdr]), W / 2);
    assert!(near(got, 594), "SDR white alone is 203 nits (PQ 594): {got:?}");

    let black = fill([0, 0, 0, 255]);
    let transparent = fill([255, 255, 255, 0]);
    let shown = compose(&[
        Plane { image: &black, ..sdr },
        Plane { image: &transparent, space: Space::Pq, ..sdr },
    ]);
    let got = rgb10(&shown, W / 2);
    assert!(near(got, 0), "a transparent PQ plane left light over black: {got:?}");

    let frame = pq_columns(ctx, &runner, |x| if x < W / 2 { [594; 3] } else { [520; 3] });
    let planes = [
        Plane { image: &black, ..sdr },
        Plane { image: &frame, space: Space::Pq, source: None, placement: None, key: Some([1.0, 1.0, 1.0, 0.03]) },
    ];
    let shown = compose(&planes);
    let (keyed, kept) = (rgb10(&shown, W / 4), rgb10(&shown, W * 3 / 4));
    assert!(near(keyed, 0), "PQ SDR white keyed out by an sRGB white key: {keyed:?}");
    assert!(near(kept, 520), "PQ 100 nits kept: {kept:?}");
}

/// Rec. 709 light relative to the UI white, as PQ codes: the picture an HDR10 title would draw it as.
fn hdr10_codes(relative: [f32; 3]) -> [u32; 3] {
    const TO_2020: [[f64; 3]; 3] = [[0.6274, 0.3293, 0.0433], [0.0691, 0.9195, 0.0114], [0.0164, 0.0880, 0.8956]];
    let white = f64::from(super::super::hdr_settings::settings().ui_white);
    TO_2020.map(|row| pq_encode_code(row.iter().zip(relative).map(|(k, v)| k * f64::from(v)).sum::<f64>() * white))
}

/// What PQ codes carry, as Rec. 709 light relative to the UI white.
fn hdr10_light(codes: [u32; 3]) -> [f32; 3] {
    const TO_709: [[f64; 3]; 3] = [[1.6605, -0.5876, -0.0728], [-0.1246, 1.1329, -0.0083], [-0.0182, -0.1006, 1.1187]];
    let white = f64::from(super::super::hdr_settings::settings().ui_white);
    let nits = codes.map(|code| pq_decode_code(code) / white);
    TO_709.map(|row| row.iter().zip(nits).map(|(k, v)| k * v).sum::<f64>() as f32)
}

/// An 8-bit sRGB colour as Rec. 709 light, where 1 is its white.
fn srgb_light(rgb: [u8; 3]) -> [f32; 3] {
    rgb.map(|v| ((f32::from(v) / 255.0 + 0.055) / 1.055).powf(2.4))
}

#[test]
fn the_neural_hdr_round_trip_keeps_pq_detail_and_draws_the_hud_in_linear_light() {
    use crate::vk::dlssg::{COLOUR, barrier, image_barrier};
    use crate::vk::dlssnr::Conversion;

    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_A2B10G10R10_UNORM_PACK32, Output::Hdr10).unwrap();
    let extent = VkExtent2D { width: W, height: H };
    let conversion = Conversion::new(ctx, extent).unwrap();
    let codes = |x: u32| [x * 8, 1023 - x * 8, x * 5];
    let scene = pq_columns(ctx, &runner, codes);
    let hud = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &[112u8, 88, 52, 255].repeat((W * H) as usize));
    let planes = [
        Plane { image: &scene, space: Space::Pq, source: None, placement: None, key: None },
        Plane { image: &hud, space: Space::Srgb, source: None, placement: Some([0.75, 0.0, 1.0, 1.0]), key: None },
    ];
    let mut over = composer.split(&planes, extent, false).unwrap();
    composer.cache_layer(&mut over, extent, true).unwrap();
    let draw = |with_hud| runner.canvas(&[24], None, W, H).unwrap().capture(|cmd, image, view, extent| {
        let present = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
        composer.record_scene(cmd, &planes, image, view, extent, present);
        // An unchanged model input must not quantize the 10-bit scene, even outside Rec. 709.
        conversion.prepare(cmd, image);
        conversion.finish(cmd, image, true);
        if with_hud {
            composer.record_over_scene(cmd, (image, view), extent, &over, Overlays::default());
        }
        barrier(ctx, cmd, &[image_barrier(image, COLOUR, present, READ)]);
    });
    let input = draw(false);
    for x in 0..W {
        assert_eq!(rgb10(&input, x), codes(x), "frame generation input at {x}");
    }
    let shown = draw(true);
    let expected = hdr10_codes(srgb_light([112, 88, 52]));
    for x in [W / 2, W * 7 / 8] {
        let want = if x == W / 2 { codes(x) } else { expected };
        assert!(rgb10(&shown, x).iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2), "shown at {x}");
    }
}

#[test]
fn the_colour_filter_corrects_an_hdr10_scene_on_every_path_and_leaves_the_hud_alone() {
    use std::sync::atomic::{AtomicBool, Ordering};

    static FILTER: AtomicBool = AtomicBool::new(false);
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let mut composer = Composer::new(ctx, VK_FORMAT_A2B10G10R10_UNORM_PACK32, Output::Hdr10).unwrap();
    composer.colour_filter = &FILTER;
    let grade = Grade::new(grade::Asked::DEFAULT).unwrap();
    let extent = VkExtent2D { width: W, height: H };

    // Light relative to the UI white: shade, asphalt, plaster at the white, the same far brighter, white at the white
    // and well past it. The last columns lie under the HUD.
    let lights: [[f32; 3]; 6] = [
        [0.02, 0.016, 0.01], [0.135, 0.1, 0.07], [1.0, 0.72, 0.4], [5.0, 3.6, 2.0], [1.0, 1.0, 1.0], [12.0, 12.0, 12.0],
    ];
    let columns = 8;
    let codes: Vec<_> = (0..columns).map(|i| hdr10_codes(lights[(i as usize).min(lights.len() - 1)])).collect();
    let scene = pq_columns(ctx, &runner, |x| codes[(x * columns / W) as usize]);
    let pq_scene = Plane { image: &scene, space: Space::Pq, source: None, placement: None, key: None };
    let panel = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &[112u8, 88, 52, 255].repeat((W * H) as usize));
    let hud = Plane { image: &panel, space: Space::Srgb, source: None, placement: Some([0.75, 0.0, 1.0, 1.0]), key: None };
    let at = |i: u32| (i * W / columns + W / columns / 2, H / 2);
    let px = |bytes: &[u8], i: u32| rgb10(bytes, at(i).0);
    let near = |got: [u32; 3], want: [u32; 3]| got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 3);

    let shown = |planes: &[Plane]| {
        runner.canvas(&[24], None, W, H).unwrap().capture(|cmd, output, view, extent| {
            let composition = composer.prepare_hdr10(planes, extent).expect("an HDR10 composition");
            composer.record_with_overlays(cmd, &[], (output, view, READ), extent, false, Some(&composition), Overlays::default());
        })
    };
    // The frame generators read the scene on its own, before the HUD is laid over it.
    let scene_alone = |planes: &[Plane]| {
        let mut over = composer.split(planes, extent, false).expect("a split HDR10 scene");
        composer.cache_layer(&mut over, extent, false).expect("the HDR10 grid");
        runner.canvas(&[24], None, W, H).unwrap().capture(|cmd, output, view, extent| {
            composer.record_scene(cmd, planes, output, view, extent, READ);
        })
    };

    FILTER.store(false, Ordering::SeqCst);
    let lone = composer.prepare_hdr10(&[pq_scene], extent).unwrap();
    assert!(matches!(lone.hdr, Hdr::Unchanged), "the picture goes out as it is while the filter is off");
    let (plain, plain_hud, plain_scene) = (shown(&[pq_scene]), shown(&[pq_scene, hud]), scene_alone(&[pq_scene]));
    for i in 0..lights.len() as u32 {
        assert_eq!(px(&plain, i), codes[i as usize], "off: column {i}");
        assert_eq!(px(&plain_scene, i), codes[i as usize], "off, for frame generation: column {i}");
    }

    FILTER.store(true, Ordering::SeqCst);
    let lone = composer.prepare_hdr10(&[pq_scene], extent).unwrap();
    assert!(matches!(lone.hdr, Hdr::Grid(_)), "the filter needs the grid a lone plane would skip");
    let hud_on_scene = [pq_scene, hud];
    let (alone, with_hud, for_generation) = (shown(&[pq_scene]), shown(&hud_on_scene), scene_alone(&hud_on_scene));
    let mut changed = 0;
    for i in 0..lights.len() as u32 {
        // The correction is what the reference makes of the light the picture's own codes carry.
        let want = hdr10_codes(grade.apply_light(hdr10_light(codes[i as usize])));
        changed += usize::from(!near(want, codes[i as usize]));
        for (what, bytes) in [("alone", &alone), ("under the HUD", &with_hud), ("for frame generation", &for_generation)] {
            assert!(near(px(bytes, i), want), "on, {what}: column {i} is {:?}, expected {want:?}", px(bytes, i));
        }
    }
    assert!(changed >= 4, "the filter should visibly change most of the scene");
    for i in [columns - 2, columns - 1] {
        assert_eq!(px(&with_hud, i), px(&plain_hud, i), "the HUD in column {i} is not the filter's to correct");
    }
    assert!(near(px(&with_hud, columns - 1), hdr10_codes(srgb_light([112, 88, 52]))), "the HUD is its own colour at the UI white");

    // An SDR scene, as a title that draws SDR on an HDR10 output has, is corrected the same way.
    let warm = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &[132u8, 112, 88, 255].repeat((W * H) as usize));
    let sdr_scene = Plane { image: &warm, space: Space::Srgb, source: None, placement: None, key: None };
    let relative = srgb_light([132, 112, 88]);
    let got = rgb10(&shown(&[sdr_scene]), W / 4);
    FILTER.store(false, Ordering::SeqCst);
    let was = rgb10(&shown(&[sdr_scene]), W / 4);
    assert!(near(was, hdr10_codes(relative)), "off: {was:?}");
    assert!(near(got, hdr10_codes(grade.apply_light(relative))), "on: {got:?}");
    assert!(!near(got, was));
}

#[test]
fn an_hdr10_composition_draws_a_layered_overlay_on_the_grid() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer =
        Composer::new(ctx, VK_FORMAT_A2B10G10R10_UNORM_PACK32, Output::Hdr10).unwrap();
    let fill = |rgba: [u8; 4]| {
        upload(
            ctx,
            &runner,
            NativeImageDesc::tex2d(28, W, H, 1),
            &rgba.repeat((W * H) as usize),
        )
    };
    let black = fill([0, 0, 0, 255]);
    let white = fill([255, 255, 255, 255]);
    let overlay = PerfHud {
        plane: Plane {
            image: &white,
            space: Space::Srgb,
            source: None,
            placement: Some([0.25, 0.25, 0.75, 0.75]),
            key: None,
        },
        query: None,
    };
    let near = |got: [u32; 3], want: u32| got.iter().all(|c| c.abs_diff(want) <= 3);
    let black_plane = Plane {
        image: &black,
        space: Space::Srgb,
        source: None,
        placement: None,
        key: None,
    };
    let grid = runner.canvas(&[24], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        let composition = composer
            .prepare_hdr10(&[black_plane], extent)
            .expect("an HDR10 grid composition");
        composer.record_with_overlays(cmd, &[], (output, view, READ), extent, false, Some(&composition), layer(overlay));
    });
    let got = rgb10(&grid, W / 2);
    assert!(
        near(got, 594),
        "SDR white overlay on an HDR10 grid is 203 nits (PQ 594): {got:?}"
    );
    let edge = rgb10(&grid, W / 8);
    assert!(
        near(edge, 0),
        "outside the overlay placement stays black: {edge:?}"
    );

    let scene = pq_columns(ctx, &runner, |_| [520; 3]);
    let scene_plane = Plane {
        image: &scene,
        space: Space::Pq,
        source: None,
        placement: None,
        key: None,
    };
    let unchanged = runner.canvas(&[24], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        let composition = composer.prepare_hdr10(&[scene_plane], extent).unwrap();
        composer.record_with_overlays(cmd, &[], (output, view, READ), extent, false, Some(&composition), layer(overlay));
    });
    let got = rgb10(&unchanged, W / 2);
    assert!(
        near(got, 594),
        "layered overlay promotes Hdr::Unchanged to the grid: {got:?}"
    );
    let edge = rgb10(&unchanged, W / 8);
    assert!(
        near(edge, 520),
        "outside the overlay keeps the 100-nit PQ scene (PQ 520): {edge:?}"
    );
}

#[test]
fn a_reused_xefg_scene_keeps_its_channels_and_survives_the_layout_check() {
    use super::super::dlssg::xefg;

    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let extent = VkExtent2D { width: W, height: H };
    let format = VK_FORMAT_B8G8R8A8_UNORM;
    let composer = Composer::new(ctx, format, Output::Sdr).unwrap();
    let target = xefg::scene_image(ctx, [W, H], format).unwrap();
    let scene = |rgba: [u8; 4]| {
        upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &rgba.repeat((W * H) as usize))
    };
    let red = scene([231, 90, 12, 255]);
    let blue = scene([15, 42, 221, 255]);
    for image in [&red, &blue] {
        let planes = [Plane { image, space: Space::Srgb, source: None, placement: None, key: None }];
        let mut over = composer.split(&planes, extent, true).unwrap();
        composer.cache_layer(&mut over, extent, false).unwrap();
        let expected = render(&runner, &composer, &planes, Composition::Scene, 87);
        let got = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
            assert!(target.begin_scene(cmd, VK_FORMAT_R8G8B8A8_UNORM).is_none());
            let (image, sampled) = target.begin_scene(cmd, format).unwrap();
            composer.record_scene(cmd, &planes, image, sampled, extent, VK_IMAGE_LAYOUT_GENERAL);
            composer.record_layer(cmd, extent, &over, Overlays::default(), 0.0);
            // Generator::record checks for a first-use transition here. Discarding
            // the colour now would lose the scene just drawn.
            assert!(target.to_general().is_none());
            composer.combine_layer(
                cmd,
                (sampled, VK_IMAGE_LAYOUT_GENERAL),
                (output, view, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL),
                extent,
                &over,
            );
        });
        assert_eq!(pixel(&got, W / 2, H / 2), pixel(&expected, W / 2, H / 2));
        assert!(got == expected);
    }
}

#[test]
fn a_layered_overlay_blends_once_on_combined_and_direct_shown_frames() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_B8G8R8A8_UNORM, Output::Sdr).unwrap();
    let black = upload(
        ctx,
        &runner,
        NativeImageDesc::tex2d(28, W, H, 1),
        &[0, 0, 0, 255].repeat((W * H) as usize),
    );
    let overlay = upload(
        ctx,
        &runner,
        NativeImageDesc::tex2d(28, W, H, 1),
        &[128, 128, 128, 128].repeat((W * H) as usize),
    );
    let extent = VkExtent2D { width: W, height: H };
    let scene_plane = Plane {
        image: &black,
        space: Space::Srgb,
        source: None,
        placement: None,
        key: None,
    };
    let layered = PerfHud {
        plane: Plane {
            image: &overlay,
            space: Space::Srgb,
            source: None,
            placement: Some([0.0, 0.0, 1.0, 1.0]),
            key: None,
        },
        query: None,
    };
    let once = [128u8, 128, 128, 255];
    let near_once = |bytes: &[u8], what: &str| {
        let got = pixel(bytes, W / 2, H / 2);
        assert!(
            got.iter().zip(once).all(|(&a, b)| a.abs_diff(b) <= 2),
            "{what}: {got:?}, want ~{once:?}"
        );
    };

    let mut over = composer
        .split(&[scene_plane], extent, true)
        .expect("full-screen SDR scene splits");
    composer
        .cache_layer(&mut over, extent, false)
        .expect("an SDR cached layer");
    let canvas = runner.canvas(&[87], None, W, H).unwrap();
    let (frame, frame_view) = canvas.colour();
    let combined = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        composer.record_scene(
            cmd,
            &[scene_plane],
            frame,
            frame_view,
            extent,
            VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        );
        composer.record_layer(cmd, extent, &over, layer(layered), 0.0);
        composer.combine_layer(
            cmd,
            (frame_view, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL),
            (output, view, READ),
            extent,
            &over,
        );
    });
    near_once(&combined, "combine_layer");

    let canvas = runner.canvas(&[87], None, W, H).unwrap();
    let (frame, frame_view) = canvas.colour();
    let direct_over = composer
        .split(&[scene_plane], extent, true)
        .expect("full-screen SDR scene splits");
    let shown = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        composer.record_scene(
            cmd,
            &[scene_plane],
            frame,
            frame_view,
            extent,
            VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        );
        composer.record_shown(
            cmd,
            (frame, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL),
            (output, view, READ),
            extent,
            &direct_over,
            None,
            None,
            Some(layered),
            &[],
            false,
        );
    });
    near_once(&shown, "record_shown direct");
}

#[test]
fn a_layered_overlay_with_a_clipped_source_matches_the_normal_plane_render() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_B8G8R8A8_UNORM, Output::Sdr).unwrap();
    let scene = upload(
        ctx,
        &runner,
        NativeImageDesc::tex2d(28, W, H, 1),
        &[0, 0, 0, 255].repeat((W * H) as usize),
    );
    let mut overlay_bytes = Vec::with_capacity(4 * 4 * 4);
    for _ in 0..4 {
        for _ in 0..2 {
            overlay_bytes.extend_from_slice(&[255, 0, 0, 255]);
        }
        for _ in 0..2 {
            overlay_bytes.extend_from_slice(&[0, 0, 255, 255]);
        }
    }
    let overlay = upload(
        ctx,
        &runner,
        NativeImageDesc::tex2d(28, 4, 4, 1),
        &overlay_bytes,
    );
    let scene_plane = Plane {
        image: &scene,
        space: Space::Srgb,
        source: None,
        placement: None,
        key: None,
    };
    let overlay_plane = Plane {
        image: &overlay,
        space: Space::Srgb,
        source: Some([2, 0, 4, 4]),
        placement: Some([0.0, 0.0, 0.5, 1.0]),
        key: None,
    };
    let layered = PerfHud {
        plane: overlay_plane,
        query: None,
    };
    let whole = render(&runner, &composer,
        &[scene_plane, overlay_plane],
        Composition::PreserveNativeSdr,
        87,
    );
    let cropped = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        composer.record_with_overlays(
            cmd, &[scene_plane], (output, view, READ), extent, true, None, layer(layered),
        );
    });
    assert_eq!(
        cropped, whole,
        "clipped-source overlay must crop, not squeeze"
    );
}

#[test]
fn three_to_two_preserves_both_phases_of_linear_light_coverage() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_R8G8B8A8_UNORM, Output::Sdr).unwrap();
    // In every group of three, the middle texel straddles the output boundary.
    let stripes: Vec<u8> = (0..HUD_H)
        .flat_map(|y| {
            (0..HUD_W).flat_map(move |x| {
                [
                    if x % 3 == 0 { 255 } else { 0 },
                    if x % 3 == 1 { 255 } else { 0 },
                    if y % 3 == 2 { 255 } else { 0 },
                    255,
                ]
            })
        })
        .collect();
    let image = upload(ctx, &runner, NativeImageDesc::tex2d(28, HUD_W, HUD_H, 1), &stripes);
    let plane = Plane { image: &image, space: Space::Srgb, source: None, placement: None, key: None };

    let pixels = render(&runner, &composer, &[plane], Composition::Scene, 28);

    // One third and two thirds of white in linear light encode to 156 and 213.
    for y in 0..H {
        for x in 0..W {
            let want = [if x % 2 == 0 { 213 } else { 0 }, 156, if y % 2 == 1 { 213 } else { 0 }, 255];
            let got = pixel(&pixels, x, y);
            assert!(got.into_iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1), "{x},{y}: {got:?}");
        }
    }
}

#[test]
fn reduced_hud_coverage_matches_counting_equal_subpixels() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_R8G8B8A8_UNORM, Output::Sdr).unwrap();
    let blue = [0, 0, 255, 255].repeat((W * H) as usize);
    let scene = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &blue);
    let base = Plane { image: &scene, space: Space::Srgb, source: None, placement: None, key: None };

    for (m, d) in [(2, 1), (3, 1), (4, 1), (4, 3), (5, 4), (6, 5), (12, 5), (5, 2), (7, 2)] {
        // Two groups in each direction exercise every phase and the next group's origin.
        let alpha = |x: u32, y: u32| ((x * 71 + y * 113) % 256) as u8;
        let marks: Vec<u8> = (0..2 * m)
            .flat_map(|y| (0..2 * m).flat_map(move |x| {
                let a = alpha(x, y);
                [a, 0, 0, a]
            }))
            .collect();
        let hud = upload(ctx, &runner, NativeImageDesc::tex2d(28, 2 * m, 2 * m, 1), &marks);
        let side = (2 * d) as f32;
        let placement = Some([0.0, 0.0, side / W as f32, side / H as f32]);
        let planes = [base, Plane { image: &hud, placement, ..base }];

        let pixels = render(&runner, &composer, &planes, Composition::PreserveNativeSdr, 28);

        // Expand each texel to d x d identical subpixels, then average m x m per output pixel.
        for y in 0..2 * d {
            for x in 0..2 * d {
                let mut sum = 0;
                for j in y * m..(y + 1) * m {
                    for i in x * m..(x + 1) * m {
                        sum += u32::from(alpha(i / d, j / d));
                    }
                }
                let red = ((sum + m * m / 2) / (m * m)) as u8;
                let got = pixel(&pixels, x, y);
                let want = [red, 0, 255 - red, 255];
                assert!(got.into_iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1),
                    "{m}:{d} at {x},{y}: {got:?}, want {want:?}");
            }
        }
    }
}

#[test]
fn three_to_two_places_translucent_hud_details_over_a_native_scene() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_R8G8B8A8_UNORM, Output::Sdr).unwrap();
    let blue = [0, 0, 255, 255].repeat((W * H) as usize);
    let mut marks = vec![0; (HUD_W * HUD_H * 4) as usize];
    for (x, y) in [(0, 0), (HUD_W / 2 + 1, HUD_H / 2 + 1), (HUD_W - 1, HUD_H - 1)] {
        let start = ((y * HUD_W + x) * 4) as usize;
        marks[start..start + 4].copy_from_slice(&[135, 0, 0, 135]);
    }
    // A green glow with no alpha still adds light at the top right.
    let glow = ((HUD_W - 1) * 4) as usize;
    marks[glow + 1] = 135;
    let scene = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &blue);
    let hud = upload(ctx, &runner, NativeImageDesc::tex2d(28, HUD_W, HUD_H, 1), &marks);
    let planes = [&scene, &hud].map(|image| Plane {
        image, space: Space::Srgb, source: None, placement: None, key: None,
    });

    let pixels = render(&runner, &composer, &planes, Composition::PreserveNativeSdr, 28);

    // Each corner covers 4/9 of one pixel. The middle mark covers 1/9 of each of four.
    for y in 0..H {
        for x in 0..W {
            let red = if (x, y) == (0, 0) || (x, y) == (W - 1, H - 1) {
                60
            } else if (W / 2..W / 2 + 2).contains(&x) && (H / 2..H / 2 + 2).contains(&y) {
                15
            } else {
                0
            };
            let got = pixel(&pixels, x, y);
            let green = if (x, y) == (W - 1, 0) { 60 } else { 0 };
            let want = [red, green, 255 - red, 255];
            assert!(got.into_iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1), "{x},{y}: {got:?}");
        }
    }
}

#[test]
fn mod_overlay_composites_after_frame_generation_in_sdr_and_hdr10() {
    use std::sync::Arc;

    fn provide_studio_frame(width: u32, height: u32) -> Option<crate::layers::ExternalFrame> {
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for y in height / 4..(height * 3) / 4 {
            for x in width / 4..(width * 3) / 4 {
                let i = ((y * width + x) * 4) as usize;
                // Premultiplied translucent magenta panel over the center of the screen.
                rgba[i..i + 4].copy_from_slice(&[128, 0, 128, 128]);
            }
        }
        Some(crate::layers::ExternalFrame {
            width,
            height,
            generation: 1,
            rgba_premul: Arc::from(rgba),
            placement: [0.0, 0.0, 1.0, 1.0],
        })
    }

    fn provide_second_mod_frame(width: u32, height: u32) -> Option<crate::layers::ExternalFrame> {
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for y in (height * 7) / 8..height {
            for x in 0..width / 8 {
                let i = ((y * width + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[0, 128, 128, 128]);
            }
        }
        Some(crate::layers::ExternalFrame {
            width,
            height,
            generation: 1,
            rgba_premul: Arc::from(rgba),
            placement: [0.0, 0.0, 1.0, 1.0],
        })
    }

    fn layers(w: u32, h: u32) -> crate::layers::Frames {
        [provide_studio_frame(w, h), provide_second_mod_frame(w, h)].into_iter().flatten().collect()
    }
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let mut stack = crate::layers::Stack::new(2);
    let input = crate::frame::FrameContext { overlays: Some(layers), ..Default::default() };

    // SDR: verify AMD FSR FG (record_shown) and DLSS-G/Apex NR/XeFG (record_layer + combine_layer)
    // both match non-FG composition, while record_scene excludes the mod overlay from interpolation.
    let sdr = Composer::new(ctx, VK_FORMAT_B8G8R8A8_UNORM, Output::Sdr).unwrap();
    let scene_bytes: Vec<_> = (0..H)
        .flat_map(|y| (0..W).flat_map(move |x| [20u8, ((x + y) % 180) as u8, 60u8, 255]))
        .collect();
    let scene = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &scene_bytes);
    let mut hud_bytes = vec![0u8; (W * H * 4) as usize];
    for y in 0..H / 8 {
        for x in 0..W / 8 {
            let i = ((y * W + x) * 4) as usize;
            hud_bytes[i..i + 4].copy_from_slice(&[0, 100, 0, 100]);
        }
    }
    let hud_img = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &hud_bytes);
    let base_planes = [
        Plane { image: &scene, space: Space::Srgb, source: None, placement: None, key: None },
        Plane { image: &hud_img, space: Space::Srgb, source: None, placement: None, key: None },
    ];

    let whole_sdr = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        stack.prepare(ctx, cmd, 0, extent, &input);
        let combined: Vec<_> = base_planes.into_iter().chain(stack.planes()).collect();
        sdr.record_alone(cmd, &combined, (output, view), extent, READ);
    });

    let scene_only = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        stack.prepare(ctx, cmd, 1, extent, &input);
        let combined: Vec<_> = base_planes.into_iter().chain(stack.planes()).collect();
        sdr.record_scene(cmd, &combined, output, view, extent, READ);
    });
    assert_ne!(
        pixel(&scene_only, W / 2, H / 2),
        pixel(&whole_sdr, W / 2, H / 2),
        "scene fed to frame generation must not contain the mod overlay"
    );

    let canvas = runner.canvas(&[87], None, W, H).unwrap();
    let (frame, frame_view) = canvas.colour();
    let amd_sdr = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        stack.prepare(ctx, cmd, 0, extent, &input);
        let combined: Vec<_> = base_planes.into_iter().chain(stack.planes()).collect();
        let mut over = sdr.split(&combined, extent, true).expect("SDR split with mod overlay");
        sdr.cache_layer(&mut over, extent, true).expect("AMD SDR cache_layer");
        sdr.record_scene(cmd, &combined, frame, frame_view, extent, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
        sdr.record_layer(cmd, extent, &over, Overlays::default(), 0.0);
        sdr.record_shown(
            cmd,
            (frame, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL),
            (output, view, READ),
            extent,
            &over,
            None,
            None,
            None,
            &[],
            false,
        );
    });
    let within = |a: &[u8], b: &[u8], tol: u8, what: &str| {
        for y in 0..H {
            for x in 0..W {
                let pa = pixel(a, x, y);
                let pb = pixel(b, x, y);
                assert!(
                    pa.into_iter().zip(pb).all(|(u, v)| u.abs_diff(v) <= tol),
                    "{what} mismatch at ({x},{y}): got={pa:?} want={pb:?}"
                );
            }
        }
    };
    within(&amd_sdr, &whole_sdr, 1, "AMD FSR FG SDR shown frame");

    let dlssg_sdr = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        stack.prepare(ctx, cmd, 1, extent, &input);
        let combined: Vec<_> = base_planes.into_iter().chain(stack.planes()).collect();
        let mut over = sdr.split(&combined, extent, true).expect("SDR split with mod overlay");
        sdr.cache_layer(&mut over, extent, false).expect("DLSS-G/Apex NR/XeFG SDR cache_layer");
        sdr.record_scene(cmd, &combined, frame, frame_view, extent, VK_IMAGE_LAYOUT_GENERAL);
        sdr.record_layer(cmd, extent, &over, Overlays::default(), 0.0);
        sdr.combine_layer(
            cmd,
            (frame_view, VK_IMAGE_LAYOUT_GENERAL),
            (output, view, READ),
            extent,
            &over,
        );
    });
    within(&dlssg_sdr, &whole_sdr, 1, "DLSS-G/Apex NR/XeFG SDR combined frame");

    // HDR10: verify AMD FSR FG HDR10 (record_layer onto grid + record_shown) matches prepare_hdr10.
    let hdr = Composer::new(ctx, VK_FORMAT_A2B10G10R10_UNORM_PACK32, Output::Hdr10).unwrap();
    let pq_scene = pq_columns(ctx, &runner, |_| [420, 420, 420]);
    let hdr_base = [
        Plane { image: &pq_scene, space: Space::Pq, source: None, placement: None, key: None },
        Plane { image: &hud_img, space: Space::Srgb, source: None, placement: None, key: None },
    ];

    let whole_hdr = runner.canvas(&[24], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        stack.prepare(ctx, cmd, 0, extent, &input);
        let combined: Vec<_> = hdr_base.into_iter().chain(stack.planes()).collect();
        let comp = hdr.prepare_hdr10(&combined, extent).expect("HDR10 composition with mod overlay");
        hdr.record_with_overlays(cmd, &[], (output, view, READ), extent, false, Some(&comp), Overlays::default());
    });

    let canvas = runner.canvas(&[24], None, W, H).unwrap();
    let (hdr_frame, hdr_frame_view) = canvas.colour();
    let amd_hdr = runner.canvas(&[24], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        stack.prepare(ctx, cmd, 1, extent, &input);
        let combined: Vec<_> = hdr_base.into_iter().chain(stack.planes()).collect();
        let mut over = hdr.split(&combined, extent, false).expect("HDR10 split with mod overlay");
        hdr.cache_layer(&mut over, extent, true).expect("AMD HDR10 cache_layer");
        hdr.record_scene(cmd, &combined, hdr_frame, hdr_frame_view, extent, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
        hdr.record_layer(cmd, extent, &over, Overlays::default(), 0.0);
        hdr.record_shown(
            cmd,
            (hdr_frame, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL),
            (output, view, READ),
            extent,
            &over,
            None,
            None,
            None,
            &[],
            false,
        );
    });
    for x in [W / 8, W / 2, (W * 7) / 8] {
        let got = rgb10(&amd_hdr, x);
        let want = rgb10(&whole_hdr, x);
        assert!(
            got.into_iter().zip(want).all(|(u, v)| u.abs_diff(v) <= 2),
            "AMD FSR FG HDR10 mismatch at x={x}: got={got:?} want={want:?}"
        );
    }

    stack.destroy();
}

#[test]
fn the_performance_hud_blends_over_mods_and_under_the_menu_only_in_its_rectangle() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_R8G8B8A8_UNORM, Output::Sdr).unwrap();
    let swatch = |rgba: [u8; 4]| upload(ctx, &runner, NativeImageDesc::tex2d(28, 1, 1, 1), &rgba);
    let scene = swatch([200, 125, 50, 255]);
    let overlay = swatch([20, 40, 80, 128]);
    let red = swatch([220, 0, 0, 255]);
    let green = swatch([0, 128, 0, 128]);
    let blue = swatch([0, 0, 255, 255]);
    let clock = crate::frame::CompositionClock::for_queue(ctx, ctx.graphics_queue().family()).unwrap();
    let mut query = clock.allocate_present().unwrap();
    clock.reset(std::sync::Arc::get_mut(&mut query).unwrap(), 1);
    let base = Plane { image: &scene, space: Space::Srgb, source: None, placement: None, key: None };
    let plane = |image, area| PerfHud {
        plane: Plane { image, placement: Some(area), ..base },
        query: None,
    };
    let mut hud = plane(&overlay, [0.25, 0.25, 0.75, 0.75]);
    hud.query = Some(query.pool());
    let layers = Overlays {
        controls: None,
        mod_overlay: Some(plane(&red, [0.0, 0.0, 0.5, 1.0])),
        perf_hud: Some(hud),
        layered: Some(plane(&green, [0.0, 0.5, 1.0, 0.75])),
        banners: &[None, Some(plane(&blue, [0.0, 0.5, 0.25, 0.75]))],
    };
    let actual = runner.canvas(&[28], None, 4, 4).unwrap().capture(|cmd, output, view, extent| {
        composer.record_with_overlays(cmd, &[base], (output, view, READ), extent, true, None, layers)
            .expect("performance HUD timing");
    });
    let blank = [200u8, 125, 50, 255];
    let red = [220, 0, 0, 255];
    let expected = [
        [red, red, blank, blank],
        [red, [130, 40, 80, 255], [120, 102, 105, 255], blank],
        [[0, 0, 255, 255], [65, 148, 40, 255], [60, 179, 52, 255], [100, 190, 25, 255]],
        [red, red, blank, blank],
    ];
    for (i, pixel) in actual.as_chunks::<4>().0.iter().enumerate() {
        let want = expected[i / 4][i % 4];
        assert!(pixel.iter().zip(want).all(|(&a, b)| a.abs_diff(b) <= 1), "pixel {i}: {pixel:?}, expected {want:?}");
    }
    let mut stamps = [0u64; 2];
    let read = unsafe {
        (ctx.dev.get_query_pool_results)(ctx.device, query.pool(), 2, 2, size_of_val(&stamps),
            stamps.as_mut_ptr().cast(), size_of::<u64>() as u64, VK_QUERY_RESULT_64_BIT)
    };
    assert_eq!(read, VK_SUCCESS);
}

fn present_linear(
    runner: &Runner,
    composer: &Composer,
    retiler: &GpuRetiler,
    inputs: &[(Space, VkExtent2D, &[u8])],
    dxgi: u32,
    extent: VkExtent2D,
) -> Vec<u8> {
    let ctx = runner.context();
    let images: Vec<_> = inputs.iter().map(|&(space, size, pixels)| {
        let format = if space == Space::Pq { 24 } else { 28 };
        let image = NativeImage::create(ctx, NativeImageDesc::tex2d(format, size.width, size.height, 1)).unwrap();
        assert_eq!(pixels.len(), (size.width * size.height * 4) as usize);
        let buffer = ctx.create_buffer(
            pixels.len() as u64, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT, true,
        ).unwrap();
        unsafe { std::ptr::copy_nonoverlapping(pixels.as_ptr(), buffer.mapped, pixels.len()) };
        (space, image, buffer)
    }).collect();
    let canvas = runner.canvas(&[dxgi], None, extent.width, extent.height).unwrap();
    let out = canvas.capture(|cmd, output, view, extent| {
        let mut planes = Vec::new();
        for (space, image, buffer) in &images {
            cmd_transition_image(
                ctx, cmd, image.image, VK_IMAGE_ASPECT_COLOR_BIT, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_GENERAL,
                VK_PIPELINE_STAGE_2_NONE, VK_ACCESS_2_NONE,
                VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
            );
            retiler.record_retile(cmd, buffer.device_address, image, 0, 0, 1,
                RetileParams::linear(image.desc.width * 4, buffer.size),
            ).unwrap();
            planes.push(Plane { image, space: *space, source: None, placement: None, key: None });
        }
        scene_first(&mut planes);
        let hdr = (composer.output == Output::Hdr10).then(|| composer.prepare_hdr10(&planes, extent).unwrap());
        composer.record_with_overlays(cmd, &planes, (output, view, READ), extent, hdr.is_none(), hdr.as_ref(), Overlays::default());
    });
    out
}

#[test]
fn present_compose_rgba_to_bgra() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let retiler = GpuRetiler::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_B8G8R8A8_UNORM, Output::Sdr).unwrap();
    let extent = VkExtent2D { width: 16, height: 16 };
    let pixels = [0x11, 0x22, 0x33, 0x44].repeat(256);
    let got = present_linear(&runner, &composer, &retiler, &[(Space::Srgb, extent, &pixels)], 87, extent);
    assert_eq!(got, [0x33, 0x22, 0x11, 0x44].repeat(256));
}

fn pq_encode_code(nits: f64) -> u32 {
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 32.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 128.0;
    let c3 = 2392.0 / 128.0;
    let l = (nits / 10_000.0).clamp(0.0, 1.0).powf(m1);
    (((c1 + c2 * l) / (1.0 + c3 * l)).powf(m2) * 1023.0).round() as u32
}

fn pq_decode_code(code: u32) -> f64 {
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 32.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 128.0;
    let c3 = 2392.0 / 128.0;
    let v = f64::from(code) / 1023.0;
    let p = v.powf(1.0 / m2);
    10_000.0 * ((p - c1).max(0.0) / (c2 - c3 * p)).powf(1.0 / m1)
}

fn pq10_pixel(rgb: u32, alpha: u32) -> [u8; 4] {
    let packed = rgb | (rgb << 10) | (rgb << 20) | (alpha << 30);
    packed.to_le_bytes()
}

fn assert_rgb10_near(packed: u32, expected: [u32; 3], context: &str) {
    assert_eq!(packed >> 30, 3, "{context}: output must be opaque");
    let actual = [
        packed & 0x3ff,
        (packed >> 10) & 0x3ff,
        (packed >> 20) & 0x3ff,
    ];
    for (channel, (actual, expected)) in actual.into_iter().zip(expected).enumerate() {
        assert!(
            actual.abs_diff(expected) <= 3,
            "{context}: channel {channel}, actual {actual}, expected {expected} (packed {packed:#010x})"
        );
    }
}

#[test]
fn present_compose_hdr10_sdr_overlay_and_linear_resampling() {
    let ctx = VkContext::global().expect("VkContext::global");
    let retiler = GpuRetiler::new(ctx).expect("GpuRetiler::new");
    let composer =
        Composer::new(ctx, VK_FORMAT_A2B10G10R10_UNORM_PACK32, Output::Hdr10).expect("Composer::new");

    let runner = Runner::new(ctx).unwrap();
    let compose = |scene: &[u8], src, overlay: &[u8], dst| {
        present_linear(&runner, &composer, &retiler, &[(Space::Srgb, dst, overlay), (Space::Pq, src, scene)], 24, dst)
    };
    let scene_code = pq_encode_code(100.0);
    let scene_pixels: Vec<_> = (0..4)
        .chain(0..4)
        .flat_map(|alpha| pq10_pixel(scene_code, alpha))
        .collect();
    let overlay_pixels: Vec<_> = [[0, 0, 0, 0]; 4]
        .into_iter()
        .chain([[128, 0, 0, 128]; 4])
        .flatten()
        .collect();
    let extent = VkExtent2D {
        width: 8,
        height: 1,
    };
    let output = compose(&scene_pixels,
        extent,
        &overlay_pixels,
        extent,
    );
    let pixels = output
        .as_chunks::<4>().0.iter()
        .map(|px| u32::from_le_bytes(*px))
        .collect::<Vec<_>>();
    let scene_nits = pq_decode_code(scene_code);
    let alpha = 128.0 / 255.0;
    let matrix_red = [0.6274, 0.0691, 0.0164];
    let blend = matrix_red.map(|coefficient| {
        let over = coefficient * 203.0 * alpha;
        scene_nits * (1.0 - alpha) + over
    });
    let expected_scene = pq_encode_code(scene_nits);
    for &pixel in &pixels[..4] {
        assert_rgb10_near(
            pixel,
            [expected_scene; 3],
            "transparent overlay preserves neutral PQ scene",
        );
    }
    for &pixel in &pixels[4..] {
        assert_rgb10_near(
            pixel,
            blend.map(pq_encode_code),
            "half-alpha SDR red blends in linear BT.2020 at 203-nit white",
        );
    }

    let light_code = pq_encode_code(400.0);
    let black = pq10_pixel(0, 3);
    let light = pq10_pixel(light_code, 3);
    // At (1, 1) a unit footprint covers half or a quarter of the bright column
    // when enlarging. Reducing 3:2 covers half a texel out of a width of 1.5.
    let row = [black, light, black];
    for (src, dst, coverage) in [(2, 3, 0.5), (2, 4, 0.25), (3, 2, 1.0 / 3.0)] {
        let scene = row[..src as usize].repeat(src as usize);
        let output = compose(scene.as_flattened(),
            VkExtent2D { width: src, height: src },
            &vec![0; (dst * dst * 4) as usize],
            VkExtent2D { width: dst, height: dst },
        );
        let pixel = u32::from_le_bytes(output.as_chunks::<4>().0[dst as usize + 1]);
        let expected = pq_encode_code(pq_decode_code(light_code) * coverage);
        assert_rgb10_near(pixel, [expected; 3], &format!("linear PQ coverage at (1, 1) scaling {src} to {dst}"));
    }
}

#[test]
fn only_a_full_scene_replaces_the_clear() {
    let extent = VkExtent2D { width: 3840, height: 2160 };
    let scene = Shape { width: 3840, height: 2160, source: None, placement: None };
    let op = |shape| {
        let placed = place_keeping(&[shape], extent, false);
        scene_load_op(placed[0].as_ref(), extent)
    };
    assert_eq!(op(scene), VK_ATTACHMENT_LOAD_OP_DONT_CARE);
    assert_eq!(op(Shape { width: 1920, height: 1080, ..scene }), VK_ATTACHMENT_LOAD_OP_DONT_CARE);
    assert_eq!(op(Shape { width: 3440, height: 1440, ..scene }), VK_ATTACHMENT_LOAD_OP_CLEAR);
    assert_eq!(op(Shape { placement: Some([0.25, 0.0, 0.75, 1.0]), ..scene }), VK_ATTACHMENT_LOAD_OP_CLEAR);
    assert_eq!(op(Shape { height: 0, ..scene }), VK_ATTACHMENT_LOAD_OP_CLEAR);
    assert_eq!(scene_load_op(None, extent), VK_ATTACHMENT_LOAD_OP_CLEAR);
}

#[test]
fn empty_and_letterboxed_outputs_keep_their_opaque_black_background() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_B8G8R8A8_UNORM, Output::Sdr).unwrap();
    let solid = |byte| {
        let data = vec![byte; (W * H * 2 * 4) as usize];
        upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H * 2, 1), &data)
    };
    let (scene, hud) = (solid(255), solid(0));
    let planes = [&scene, &hud].map(|image| Plane {
        image,
        space: Space::Srgb,
        source: None,
        placement: None,
        key: None,
    });
    let black = [0, 0, 0, 255];
    let empty = render(&runner, &composer, &[], Composition::Scene, 87);
    assert!(empty.chunks_exact(4).all(|p| p == black));
    for mode in [Composition::Scene, Composition::Legacy] {
        let bytes = render(&runner, &composer, &planes, mode, 87);
        for y in 0..H {
            for x in 0..W {
                let covered = (W / 4..3 * W / 4).contains(&x);
                assert_eq!(pixel(&bytes, x, y), if covered { [255; 4] } else { black }, "{x}, {y}");
            }
        }
    }
}

fn glass_panel<'a>(image: &'a NativeImage, placement: [f32; 4]) -> glass::Pane<'a> {
    let plane = Plane { image, space: Space::Srgb, source: None, placement: Some(placement), key: None };
    glass::Pane { hud: PerfHud { plane, query: None }, glass: glass::Glass { scale: 1.0, cover: 1.0 } }
}

/// Stripes two pixels wide, for a blur to even out.
fn stripes() -> Vec<u8> {
    (0..H).flat_map(|_| (0..W).flat_map(|x| if x / 2 % 2 == 0 { [20, 40, 60, 255] } else { [100, 80, 60, 255] })).collect()
}

#[test]
fn glass_blurs_the_picture_inside_the_panels_round_box_and_leaves_the_rest_alone() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_B8G8R8A8_UNORM, Output::Sdr).unwrap();
    assert!(composer.glass_ready());
    let scene = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &stripes());
    let base = [Plane { image: &scene, space: Space::Srgb, source: None, placement: None, key: None }];
    let (w, h) = (64, 40);
    let clear = upload(ctx, &runner, NativeImageDesc::tex2d(28, w, h, 1), &vec![0; (w * h * 4) as usize]);
    let half = upload(ctx, &runner, NativeImageDesc::tex2d(28, w, h, 1), &[0, 0, 0, 128].repeat((w * h) as usize));
    let area = [0.25, 0.25, 0.75, 0.25 + h as f32 / H as f32];
    let (x0, y0) = (W / 4, H / 4);
    let draw = |panels: &[glass::Pane<'_>]| {
        runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
            composer.record_with_overlays(cmd, &base, (output, view, READ), extent, true, None, Overlays::default());
            if let Some(panes) = composer.prepare_panes(extent, panels.iter().copied()) {
                composer.record_panes(cmd, (output, view, READ), extent, &panes, true);
            }
        })
    };
    let plain = draw(&[]);
    // The second time the images of the first are used again, and a smaller panel fits in them.
    for _ in 0..2 {
        let glass = draw(&[glass_panel(&clear, area)]);
        for y in 0..H {
            for x in 0..W {
                let inside = (x0..x0 + w).contains(&x) && (y0..y0 + h).contains(&y);
                if !inside {
                    assert_eq!(pixel(&glass, x, y), pixel(&plain, x, y), "({x},{y}) is outside the panel");
                }
            }
        }
        for (x, y) in [(x0, y0), (x0 + w - 1, y0), (x0, y0 + h - 1), (x0 + w - 1, y0 + h - 1)] {
            assert_eq!(pixel(&glass, x, y), pixel(&plain, x, y), "a round corner shows the picture");
        }
        // The stripes' mean in the middle, blue, green and red.
        for x in x0 + 16..x0 + w - 16 {
            let [b, g, r, a] = pixel(&glass, x, y0 + h / 2);
            assert!(b.abs_diff(60) <= 2 && g.abs_diff(60) <= 2 && r.abs_diff(60) <= 2 && a == 255, "{x}: {:?}", [b, g, r, a]);
        }
        let small = draw(&[glass_panel(&half, [0.25, 0.25, 0.5, 0.5])]);
        let [b, g, r, _] = pixel(&small, x0 + 16, y0 + 9);
        assert!([b, g, r].iter().all(|c| c.abs_diff(30) <= 3), "the panel's own picture is laid over the blur: {:?}", [b, g, r]);
    }
}

#[test]
fn glass_dims_a_bright_picture_and_shows_a_dark_one_as_it_is() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_B8G8R8A8_UNORM, Output::Sdr).unwrap();
    let clear = upload(ctx, &runner, NativeImageDesc::tex2d(28, 64, 40, 1), &[0; 64 * 40 * 4]);
    const MOST: u8 = 102;
    for (picture, want) in [([255; 3], [MOST; 3]), ([128; 3], [MOST; 3]), ([255, 255, 0], [106, 106, 0]), ([90; 3], [90; 3]), ([0, 0, 255], [0, 0, 255]), ([0; 3], [0; 3])] {
        let [r, g, b] = picture;
        let flat = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &[r, g, b, 255].repeat((W * H) as usize));
        let base = [Plane { image: &flat, space: Space::Srgb, source: None, placement: None, key: None }];
        let shown = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
            composer.record_with_overlays(cmd, &base, (output, view, READ), extent, true, None, Overlays::default());
            let panes = composer.prepare_panes(extent, [glass_panel(&clear, [0.25, 0.25, 0.75, 0.8])]).unwrap();
            composer.record_panes(cmd, (output, view, READ), extent, &panes, true);
        });
        let [b, g, r, _] = pixel(&shown, W / 2, H / 2);
        assert!([r, g, b].iter().zip(want).all(|(c, want)| c.abs_diff(want) <= 1), "{picture:?} shows as {:?}", [r, g, b]);
    }
}

#[test]
fn glass_is_the_same_on_a_frame_combined_after_generation() {
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_B8G8R8A8_UNORM, Output::Sdr).unwrap();
    let scene = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &stripes());
    let ui = upload(ctx, &runner, NativeImageDesc::tex2d(28, W, H, 1), &[0, 40, 0, 60].repeat((W * H) as usize));
    let plane = |image| Plane { image, space: Space::Srgb, source: None, placement: None, key: None };
    let planes = [plane(&scene), plane(&ui)];
    let panel = upload(ctx, &runner, NativeImageDesc::tex2d(28, 48, 40, 1), &[20, 0, 0, 90].repeat(48 * 40));
    let panes = [glass_panel(&panel, [0.1, 0.1, 0.5, 0.7]), glass_panel(&panel, [0.3, 0.3, 0.9, 0.9])];
    let direct = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        composer.record_with_overlays(cmd, &planes, (output, view, READ), extent, true, None, Overlays::default());
        composer.record_panes(cmd, (output, view, READ), extent, &composer.prepare_panes(extent, panes).unwrap(), true);
    });
    let canvas = runner.canvas(&[87], None, W, H).unwrap();
    let (frame, frame_view) = canvas.colour();
    let others = [runner.canvas(&[87], None, W, H).unwrap(), runner.canvas(&[87], None, W, H).unwrap()];
    let combined = runner.canvas(&[87], None, W, H).unwrap().capture(|cmd, output, view, extent| {
        let panes = composer.prepare_panes(extent, panes).unwrap();
        let mut over = composer.split(&planes, extent, true).unwrap();
        composer.cache_layer(&mut over, extent, false).unwrap();
        composer.record_scene(cmd, &planes, frame, frame_view, extent, VK_IMAGE_LAYOUT_GENERAL);
        composer.record_layer(cmd, extent, &over, Overlays::default(), 0.0);
        // Two generated frames and then the real one, in one command buffer.
        for (image, view) in others.iter().map(|c| c.colour()).chain([(output, view)]) {
            composer.combine_layer(cmd, (frame_view, VK_IMAGE_LAYOUT_GENERAL), (image, view, READ), extent, &over);
            composer.record_panes(cmd, (image, view, READ), extent, &panes, image == output);
        }
    });
    for (n, (a, b)) in direct.iter().zip(&combined).enumerate() {
        assert!(a.abs_diff(*b) <= 2, "byte {n}: {a} and {b}");
    }
}

/// `GLASS_PICTURES=/folder` with a `scene.rgba` of 2560x1440 in it: writes the panels over it and prints their time.
#[test]
#[ignore = "makes pictures for a look"]
fn glass_pictures() {
    use jaxe_core::f10::{Panel, Row, Span, Tone};
    use jaxe_core::hud::Level;
    let folder = std::path::PathBuf::from(std::env::var_os("GLASS_PICTURES").expect("GLASS_PICTURES"));
    let extent = VkExtent2D { width: 2560, height: 1440 };
    let output = (extent.width, extent.height);
    let ctx = VkContext::global().unwrap();
    let runner = Runner::new(ctx).unwrap();
    let composer = Composer::new(ctx, VK_FORMAT_R8G8B8A8_UNORM, Output::Sdr).unwrap();
    crate::hud::set_theme([0xe2, 0x6b, 0xb0], [0x13, 0x10, 0x18]);
    let span = |column, text: &str, tone| Span { column, text: text.into(), tone };
    let row = |label, value, when, tone| {
        vec![span(3, label, Tone::Text), span(38, value, Tone::Value), span(63, when, tone)]
    };
    let mut rows = vec![
        Row::Text(vec![span(1, "jaxe  Settings", Tone::Heading), span(52, "[Picture]", Tone::Value), span(61, " Controls ", Tone::Dim), span(71, " HUD ", Tone::Dim)]),
        Row::Text(vec![span(1, "Upscaling", Tone::Dim), span(71, "3/28", Tone::Dim)]),
        Row::Rule,
        Row::Text(row("Upscaler", "FSR 4 Ultra Quality", "next start", Tone::Later)),
        Row::Text(row("Sharpness", "0.2", "now", Tone::Now)),
    ];
    let mut chosen = row("Frame generation", "XeSS, 2 frames", "next start", Tone::Later);
    chosen[0].tone = Tone::Heading;
    rows.push(Row::Chosen(chosen));
    for (label, value) in [("Frame rate cap", "off"), ("V-Sync", "Mailbox"), ("Ray tracing", "On"), ("Texture detail", "Series X"),
        ("Field of view", "1.0"), ("Anti-Lag 2", "On"), ("Colour filter", "Off"), ("Performance panel", "Compact")] {
        rows.push(Row::Text(row(label, value, "now", Tone::Now)));
    }
    rows.push(Row::Rule);
    rows.push(Row::Text(vec![span(1, "Shows made-up frames between the game's own ones. Smoother, with a", Tone::Text)]));
    rows.push(Row::Text(vec![span(1, "little more delay.", Tone::Text)]));
    rows.push(Row::Rule);
    rows.push(Row::Text(vec![span(1, "Up/Down move  Left/Right page  A/Enter change  Y/Home default  B/Esc close", Tone::Dim)]));
    let menu_panel = Panel { columns: 76, rows, sheet: Some(crate::hud::sample_sheet()) };
    let started = std::time::Instant::now();
    let (size, placement, pixels, look) = crate::hud::menu::paint_glass(&menu_panel, output);
    println!("F10 painted on the processor in {:?}, the first time", started.elapsed());
    let middle = |paint: &mut dyn FnMut()| {
        let mut times: Vec<_> = (0..101).map(|_| { let from = std::time::Instant::now(); paint(); from.elapsed() }).collect();
        times.sort();
        times[50]
    };
    println!("F10 painted: glass {:?}, solid {:?}",
        middle(&mut || { std::hint::black_box(crate::hud::menu::paint_glass(&menu_panel, output)); }),
        middle(&mut || { std::hint::black_box(crate::hud::menu::paint(&menu_panel, output)); }));
    for (n, (accent, page)) in [
        ([0xe5, 0x48, 0x4d], [0x11, 0x11, 0x12]), ([0xb6, 0x9c, 0xf5], [0x12, 0x10, 0x15]), ([0x5b, 0x9d, 0xf5], [0x0e, 0x11, 0x17]),
        ([0x3d, 0xbe, 0x8b], [0x0f, 0x13, 0x11]), ([0xd9, 0xa8, 0x4e], [0x13, 0x12, 0x0f]), ([0xe2, 0x6b, 0xb0], [0x13, 0x10, 0x18]),
        ([0xc8, 0xcd, 0xd5], [0x12, 0x13, 0x14]),
    ].into_iter().enumerate() {
        crate::hud::set_theme(accent, page);
        let painted = crate::hud::menu::paint_glass(&menu_panel, output);
        std::fs::write(folder.join(format!("theme-{n}-{}x{}.out", painted.0.0, painted.0.1)), painted.2.as_flattened()).unwrap();
    }
    crate::hud::set_theme([0xe2, 0x6b, 0xb0], [0x13, 0x10, 0x18]);
    let menu = upload(ctx, &runner, NativeImageDesc::tex2d(28, size.0, size.1, 1), pixels.as_flattened());
    let plane = |image, placement| PerfHud { plane: Plane { image, space: Space::Srgb, source: None, placement: Some(placement), key: None }, query: None };
    let mut pictures = vec![("f10", glass::Pane { hud: plane(&menu, placement), glass: look.unwrap() })];
    let panels: Vec<_> = [("f1-fps", Level::Fps), ("f1-frame", Level::Frame), ("f1-full", Level::Full)].map(|(name, level)| {
        let panel = crate::hud::sample_glass(level, output);
        (name, upload(ctx, &runner, NativeImageDesc::tex2d(28, panel.size.0, panel.size.1, 1), panel.pixels.as_flattened()), panel)
    }).into();
    pictures.extend(panels.iter().map(|(name, image, panel)| (*name, glass::Pane { hud: plane(image, panel.placement), glass: panel.glass.unwrap() })));
    let clock = crate::frame::CompositionClock::for_queue(ctx, ctx.graphics_queue().family()).unwrap();
    for scene_name in ["bright", "dark"] {
        let Ok(bytes) = std::fs::read(folder.join(format!("{scene_name}.rgba"))) else { continue };
        let scene = upload(ctx, &runner, NativeImageDesc::tex2d(28, extent.width, extent.height, 1), &bytes);
        let base = Plane { image: &scene, space: Space::Srgb, source: None, placement: None, key: None };
        for (name, pane) in &pictures {
            let canvas = runner.canvas(&[28], None, extent.width, extent.height).unwrap();
            let mut times = Vec::new();
            let mut picture = Vec::new();
            for _ in 0..12 {
                let mut query = clock.allocate_present().unwrap();
                clock.reset(std::sync::Arc::get_mut(&mut query).unwrap(), 1);
                let mut pane = *pane;
                pane.hud.query = Some(query.pool());
                picture = canvas.capture(|cmd, output, view, extent| {
                    composer.record_with_overlays(cmd, &[base], (output, view, READ), extent, true, None, Overlays::default());
                    composer.record_panes(cmd, (output, view, READ), extent, &composer.prepare_panes(extent, [pane]).unwrap(), true);
                });
                let mut stamps = [0u64; 2];
                let read = unsafe {
                    (ctx.dev.get_query_pool_results)(ctx.device, query.pool(), 2, 2, size_of_val(&stamps),
                        stamps.as_mut_ptr().cast(), size_of::<u64>() as u64, VK_QUERY_RESULT_64_BIT)
                };
                assert_eq!(read, VK_SUCCESS);
                times.push((stamps[1] - stamps[0]) as f32 * ctx.properties.limits.timestamp_period / 1e6);
            }
            times.sort_by(f32::total_cmp);
            println!("{scene_name} {name}: {:.3} ms on the card (middle of {})", times[times.len() / 2], times.len());
            std::fs::write(folder.join(format!("{name}-{scene_name}.out")), picture).unwrap();
        }
    }
}
