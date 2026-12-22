use super::*;
use jaxe_gpu::hud::ModCanvas;

fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([80, 60, 10, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

const WHITE: u32 = 0xFFFF_FFFF;

#[test]
fn each_tick_replaces_the_previous_list_and_an_empty_tick_clears_it() {
    let c = Client::new(PathBuf::new(), PathBuf::new());
    let mut canvas = ModCanvas::default();
    let mut frame = || canvas.render((128, 80), |s| c.render(s));
    c.drawing.begin_tick();
    c.drawing.rect(1.0, 1.0, 10.0, 10.0, WHITE);
    c.drawing.line(15.0, 3.0, 50.0, 3.0, 2.0, 0xFF00_00FF);
    c.drawing.text("hi", 80.0, 20.0, 1.0, 0x00FF_00FF, 1);
    c.drawing.rect(0.0, 0.0, 100.0, 50.0, 0xFFFF_FF00);
    c.drawing.circle(f32::NAN, 0.0, 3.0, WHITE);
    assert!(!c.has_content() && frame().is_none());
    c.drawing.commit_tick();
    let first = frame().unwrap();
    assert!(first.pixels.contains(&[255; 4]));
    assert!(first.pixels.contains(&[255, 0, 0, 255]));
    assert!(first.pixels.iter().any(|p| p[1] > 0 && p[0] == 0));
    c.drawing.begin_tick();
    c.drawing.circle(5.0, 5.0, 3.0, WHITE);
    assert_eq!(first.pixels, frame().unwrap().pixels);
    c.drawing.commit_tick();
    let circle = frame().unwrap();
    assert!(circle.size.0 < 10 && circle.pixels.contains(&[255; 4]));

    c.drawing.begin_tick();
    for n in 0..4106 {
        c.drawing
            .rect((n % 128) as f32, (n / 128) as f32, 1.0, 1.0, WHITE);
    }
    c.drawing.commit_tick();
    assert_eq!(frame().unwrap().pixels, [[255; 4]; 4096]);
    c.drawing.begin_tick();
    c.drawing.commit_tick();
    assert!(!c.has_content() && frame().is_none());
}

#[test]
fn textures_are_jailed_shared_by_path_or_bytes_released_and_evicted_from_the_overlay() {
    let root = tempfile::tempdir().unwrap();
    let (mod_dir, data_dir, outside) = (
        root.path().join("mod"),
        root.path().join("data"),
        root.path().join("out"),
    );
    for dir in [&mod_dir, &data_dir, &outside] {
        std::fs::create_dir(dir).unwrap();
    }
    std::fs::write(mod_dir.join("icon.png"), png(20, 10)).unwrap();
    std::fs::write(mod_dir.join("notes.txt"), b"not an image").unwrap();
    std::fs::write(data_dir.join("saved.png"), png(4, 4)).unwrap();
    std::fs::write(outside.join("x.png"), png(4, 4)).unwrap();
    let c = Client::new(mod_dir.clone(), data_dir.clone());
    let mut canvas = ModCanvas::default();

    let icon = c.create_texture("icon.png");
    assert!(icon > 0);
    assert_eq!(c.create_texture(".\\icon.png"), icon);
    assert!(c.create_texture(data_dir.join("saved.png").to_str().unwrap()) > 0);
    for refused in [
        "../out/x.png",
        outside.join("x.png").to_str().unwrap(),
        "notes.txt",
        "missing.png",
        "",
    ] {
        assert_eq!(c.create_texture(refused), -1, "{refused}");
    }
    let mem = c.create_texture_memory(&png(8, 8));
    assert!(mem > 0);
    assert_eq!(c.create_texture_memory(&png(8, 8)), mem);
    assert_eq!(c.create_texture_memory(b"garbage"), -1);

    c.drawing.begin_tick();
    c.drawing.draw_image(icon, 0.0, 0.0, 40.0, 0.0, 1.0);
    c.drawing
        .draw_image_add(mem, 0.0, 0.0, 8.0, 8.0, 0x00FF_00FF);
    c.drawing.commit_tick();
    let first = canvas.render((64, 64), |s| c.render(s)).unwrap();
    assert_eq!(first.size, (40, 20));
    assert_eq!(first.pixels[0], [80, 180, 10, 255]);
    assert_eq!(first.pixels[8], [80, 60, 10, 255]);
    let icon_path = mod_dir.join("icon.png");
    std::fs::remove_file(&icon_path).unwrap();
    assert_eq!(
        first.pixels,
        canvas.render((64, 64), |s| c.render(s)).unwrap().pixels
    );
    let Source::Memory { key, .. } = c.textures().get(mem).unwrap().source else {
        panic!()
    };
    assert!(c.release_texture(icon));
    assert!(!c.release_texture(icon));
    assert!(c.release_texture(mem));
    assert!(!c.release_texture(0) && !c.release_texture(-1));
    assert!(
        canvas
            .render((64, 64), |s| {
                c.render(s);
                assert!(!s.image_release(icon_path.to_str().unwrap()));
                assert!(!s.image_release_memory(key));
            })
            .is_none()
    );
    std::fs::write(&icon_path, png(20, 10)).unwrap();
    assert_eq!(c.create_texture("icon.png"), icon, "freed slot reused");
    assert_eq!(
        first.pixels[8],
        canvas.render((64, 64), |s| c.render(s)).unwrap().pixels[0]
    );
    c.close();
    assert!(
        canvas
            .render((64, 64), |s| {
                c.render(s);
                assert!(!s.image_release(icon_path.to_str().unwrap()));
            })
            .is_none()
    );
    assert!(!c.has_content());
}
