//! The card's painting of the mods' overlay against the CPU's (`DrawList::rasterize`): every pixel must be equal.
use super::*;
use jaxe_mod::Utf8;
use jaxe_mod::overlay::{MeshVertex, Overlay};

fn painter() -> CardPainter {
    CardPainter::new(VkContext::global().unwrap()).expect("the test card paints the overlay exactly")
}

/// Draws `scene`, paints it on the card and on the CPU, and checks the two panels are the same, pixel for pixel.
fn same(painter: &mut CardPainter, canvas: &mut ModCanvas, output: (u32, u32), scene: impl FnOnce(&Overlay)) -> Option<ModFrame> {
    let list = canvas.collect(output, scene);
    let cpu = list.rasterize();
    let card = painter.paint(&list).unwrap();
    match (&cpu, &card) {
        (None, None) => {}
        (Some(cpu), Some(card)) => {
            assert_eq!((card.origin, card.size), (cpu.origin, cpu.size), "the panel's place");
            let width = cpu.size.0 as usize;
            let differ: Vec<_> = cpu
                .pixels
                .iter()
                .zip(&card.pixels)
                .enumerate()
                .filter(|(_, (c, g))| c != g)
                .map(|(i, (c, g))| ((i % width, i / width), *c, *g))
                .collect();
            assert!(
                differ.is_empty(),
                "{} of {} pixels differ; first (at, cpu, card): {:?}",
                differ.len(),
                cpu.pixels.len(),
                &differ[..differ.len().min(8)]
            );
        }
        _ => panic!("cpu painted {:?}, card {:?}", cpu.as_ref().map(|f| f.size), card.as_ref().map(|f| f.size)),
    }
    cpu
}

fn png(image: &image::RgbaImage) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

/// A small deterministic generator: the same scenes every run.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    /// A coordinate: mostly on the output, sometimes at a pixel's centre or edge, sometimes extreme.
    fn coordinate(&mut self, extent: f32) -> f32 {
        match self.below(16) {
            0 => self.pick(&EXTREMES),
            1 => self.below(extent as u64) as f32 + 0.5,
            2 => self.below(extent as u64) as f32,
            3 => f32::from_bits((self.below(extent as u64) as f32).to_bits() + self.below(3) as u32),
            _ => self.range(-0.1 * extent, 1.1 * extent),
        }
    }

    /// A colour channel: mostly `0..=1`, sometimes out of range, tiny or not finite.
    fn channel(&mut self) -> f32 {
        match self.below(12) {
            0 => self.pick(&EXTREMES),
            1 => self.range(-0.5, 2.5),
            _ => self.unit(),
        }
    }

    fn pick(&mut self, values: &[f32]) -> f32 {
        values[self.below(values.len() as u64) as usize]
    }
}

/// Values at and around every edge the painters handle.
const EXTREMES: [f32; 22] = [
    0.0,
    -0.0,
    1e-45,
    1e-40,
    f32::MIN_POSITIVE,
    f32::from_bits((127 - 40) << 23), // 2^-40, the smallest coordinate kept
    f32::from_bits((127 - 41) << 23), // 2^-41, made 0
    1e-30,
    1e-7,
    0.5,
    1.0,
    1.5,
    -1.0,
    65_536.0,
    1e19,
    -1e19,
    1e30,
    3e38,
    f32::MAX,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::NAN,
];

#[test]
fn every_kind_of_item_paints_alike_on_the_card() {
    let mut painter = painter();
    let mut canvas = ModCanvas::default();
    let dir = tempfile::tempdir().unwrap();
    let icon = dir.path().join("icon.png");
    let mut pixels = image::RgbaImage::new(5, 3);
    for (x, y, p) in pixels.enumerate_pixels_mut() {
        *p = image::Rgba([(x * 50) as u8, (y * 90) as u8, 200, (40 + x * 40 + y * 10) as u8]);
    }
    pixels.save(&icon).unwrap();
    let icon = icon.to_str().unwrap().to_owned();
    let memory = png(&image::RgbaImage::from_fn(7, 4, |x, y| image::Rgba([x as u8 * 30, 250, y as u8 * 60, 255 - x as u8 * 20])));
    same(&mut painter, &mut canvas, (320, 200), |d| unsafe {
        let c = d.ctx;
        (d.rect)(c, 2.0, 2.0, 316.0, 196.0, 0.1, 0.1, 0.12, 0.85, 0.0);
        (d.rect)(c, 10.4, 10.6, 60.0, 30.0, 0.9, 0.3, 0.2, 0.6, 9.0);
        (d.outline)(c, 80.0, 10.0, 50.0, 40.0, 0.2, 0.8, 0.4, 1.0, 12.0, 3.0);
        (d.outline)(c, 140.0, 10.0, 50.0, 40.0, 0.2, 0.4, 0.8, 0.7, 0.0, 1.0);
        (d.line)(c, 5.0, 60.0, 150.0, 95.0, 1.0, 1.0, 0.0, 0.8, 3.0);
        (d.line)(c, 150.0, 60.0, 5.0, 61.0, 0.0, 1.0, 1.0, 0.5, 1.0);
        (d.text)(c, 10.0, 100.0, Utf8::new("Servers: 128 players — ping 42ms"), 1.0, 1.0, 1.0, 1.0, 1.0, 0);
        (d.text)(c, 310.0, 120.0, Utf8::new("Label text"), 0.8, 0.9, 0.9, 0.2, 0.9, 2);
        (d.text)(c, 160.0, 130.0, Utf8::new("12:34"), 3.0, 1.0, 0.5, 0.0, 1.0, 1);
        (d.text)(c, 200.0, 20.0, Utf8::new("Scaled 1.7x"), 1.7, 0.6, 1.0, 0.6, 1.0, 0);
        assert_eq!((d.image)(c, Utf8::new(&icon), 200.0, 60.0, 40.0, 24.0, 1.0, 0.8, 0.6, 0.9), 1);
        assert_eq!((d.image_add)(c, Utf8::new(&icon), 220.0, 70.0, 40.0, 24.0, 1.8, 0.5, 2.0, 0.7), 1);
        let (mut w, mut h) = (0u32, 0u32);
        assert_eq!((d.image_load_memory)(c, 7, memory.as_ptr(), memory.len(), &mut w, &mut h), 1);
        assert_eq!((d.image_draw_memory)(c, 7, 250.0, 100.0, 21.0, 12.0, 1.0, 1.0, 1.0, 1.0, 0), 1);
        assert_eq!((d.image_draw_memory)(c, 7, 260.0, 104.0, 21.0, 12.0, 0.5, 1.5, 1.0, 0.8, 1), 1);
        let id = (d.canvas_create)(c, 16, 16);
        let texels: Vec<u8> = (0..16 * 16 * 4).map(|i| (i * 37 % 256) as u8).collect();
        assert_eq!((d.canvas_update)(c, id, texels.as_ptr(), texels.len(), 0), 1);
        assert_eq!((d.canvas_draw)(c, id, 10.0, 150.0, 32.0, 32.0, 1.0, 1.0, 1.0, 1.0), 1);
        assert_eq!((d.canvas_draw_add)(c, id, 50.0, 150.0, 24.0, 40.0, 1.2, 1.0, 0.8, 0.6), 1);
        (d.circle)(c, 120.3, 160.7, 20.0, 0.9, 0.2, 0.9, 0.8, 0.0);
        (d.circle)(c, 170.5, 160.5, 18.0, 0.2, 0.9, 0.2, 1.0, 4.5);
        (d.circle)(c, 200.0, 150.0, 0.7, 1.0, 1.0, 1.0, 1.0, 0.0);
        (d.triangle)(c, 220.0, 140.0, 260.0, 190.0, 210.5, 185.25, 1.0, 0.6, 0.1, 0.9);
        (d.triangle)(c, 260.0, 140.0, 300.0, 140.0, 280.0, 180.0, 0.1, 0.6, 1.0, 0.5);
        (d.triangle)(c, 260.0, 140.0, 280.0, 180.0, 300.0, 140.0, 0.1, 1.0, 0.3, 0.5);
        let corners = [[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 0.5], [0.0, 0.0, 1.0, 1.0], [1.0, 1.0, 1.0, 0.0]];
        (d.rect_gradient)(c, 240.0, 10.0, 70.0, 40.0, corners.as_ptr());
        (d.push_clip)(c, 100.0, 50.0, 80.0, 40.0);
        let vertices = [
            MeshVertex { x: 90.0, y: 45.0, u: 0.0, v: 0.0, r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            MeshVertex { x: 190.3, y: 48.1, u: 1.0, v: 0.0, r: 1.0, g: 0.5, b: 0.5, a: 0.9 },
            MeshVertex { x: 185.7, y: 99.9, u: 1.0, v: 1.0, r: 0.5, g: 1.0, b: 0.5, a: 0.7 },
            MeshVertex { x: 95.2, y: 96.4, u: 0.0, v: 1.0, r: 0.5, g: 0.5, b: 1.0, a: 1.0 },
        ];
        let indices = [0, 1, 2, 0, 2, 3, 0, 3, 2];
        (d.draw_mesh)(c, id, vertices.as_ptr(), vertices.len(), indices.as_ptr(), indices.len());
        (d.pop_clip)(c);
        let plain = vertices.map(|v| MeshVertex { x: v.x + 100.0, y: v.y + 80.0, ..v });
        (d.draw_mesh)(c, 0, plain.as_ptr(), plain.len(), indices.as_ptr(), indices.len());
    })
    .expect("a panel");
}

#[test]
fn a_tinted_image_over_transparency_paints_known_pixels() {
    // The pixels the CPU painter gave before the card painted it; the card must give them too.
    let mut painter = painter();
    let mut canvas = ModCanvas::default();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("icon.png");
    image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 255, 255, 128])).save(&file).unwrap();
    let file = file.to_str().unwrap().to_owned();
    let panel = same(&mut painter, &mut canvas, (8, 8), |d| unsafe {
        (d.rect)(d.ctx, -1., 2., 3., 1., 1., 0., 0., 0.5, 0.);
        assert_eq!((d.image)(d.ctx, Utf8::new(&file), 1., 2., 2., 2., 0., 1., 0., 1.), 1);
    })
    .unwrap();
    assert_eq!((panel.origin, panel.size), ((0, 2), (3, 2)));
    assert_eq!(panel.pixels[..4], [[128, 0, 0, 128], [64, 128, 0, 192], [0, 128, 0, 128], [0; 4]]);
    assert!(same(&mut painter, &mut canvas, (8, 8), |_| {}).is_none());
}

#[test]
fn a_textured_mesh_samples_alike_at_every_pixel() {
    // Bilinear samples divide fractional mixes by 255 at every pixel: a warped, magnified quad over a random
    // texture gives several hundred thousand of them, each landing between texels at another place.
    let mut painter = painter();
    let mut canvas = ModCanvas::default();
    let mut dice = Dice(11);
    let (tw, th) = (37u32, 23u32);
    let texels: Vec<u8> = (0..tw * th * 4).map(|_| dice.below(256) as u8).collect();
    same(&mut painter, &mut canvas, (900, 700), |d| unsafe {
        let c = d.ctx;
        let id = (d.canvas_create)(c, tw, th);
        assert_eq!((d.canvas_update)(c, id, texels.as_ptr(), texels.len(), 0), 1);
        let corner = |x, y, u, v, a| MeshVertex { x, y, u, v, r: 1.0, g: 0.93, b: 0.71, a };
        let vertices = [
            corner(13.3, 9.7, -0.013, 0.021, 1.0),
            corner(887.1, 31.9, 1.007, -0.004, 0.83),
            corner(861.6, 688.2, 0.991, 1.019, 0.97),
            corner(29.4, 640.5, 0.003, 0.987, 0.61),
        ];
        let indices = [0, 1, 2, 0, 2, 3];
        (d.draw_mesh)(c, id, vertices.as_ptr(), vertices.len(), indices.as_ptr(), indices.len());
    })
    .expect("a panel");
}

/// One random item of any kind.
unsafe fn random_item(d: &Overlay, dice: &mut Dice, output: (f32, f32), canvases: &[u32], files: &[String]) {
    let c = d.ctx;
    let (w, h) = output;
    let colour = |dice: &mut Dice| [dice.channel(), dice.channel(), dice.channel(), dice.channel()];
    let [r, g, b, a] = colour(dice);
    let canvas = |dice: &mut Dice| canvases[dice_index(dice, canvases.len())];
    unsafe {
        match dice.below(13) {
            0 => (d.rect)(c, dice.coordinate(w), dice.coordinate(h), dice.coordinate(w), dice.coordinate(h), r, g, b, a, dice.range(-2.0, 40.0)),
            1 => (d.outline)(c, dice.coordinate(w), dice.coordinate(h), dice.coordinate(w), dice.coordinate(h), r, g, b, a, dice.range(-2.0, 40.0), dice.range(-1.0, 12.0)),
            2 => (d.line)(c, dice.coordinate(w), dice.coordinate(h), dice.coordinate(w), dice.coordinate(h), r, g, b, a, dice.range(-1.0, 70.0)),
            3 => {
                const WORDS: [&str; 6] = ["Players 32/64", "ping 120ms", "Ünïcødé ✓", "0123456789,.", "", "WWWW iiii"];
                let s = WORDS[dice.below(WORDS.len() as u64) as usize];
                let scale = dice.pick(&[0.1, 0.5, 0.8, 0.95, 1.0, 1.3, 1.7, 2.0, 2.5, 3.0, 4.7, 16.0, 40.0, f32::NAN]);
                (d.text)(c, dice.coordinate(w), dice.coordinate(h), Utf8::new(s), scale, r, g, b, a, dice.below(4) as i32);
            }
            4 => {
                let file = &files[dice.below(files.len() as u64) as usize];
                (d.image)(c, Utf8::new(file), dice.coordinate(w), dice.coordinate(h), dice.range(0.0, w), dice.range(0.0, h), r, g, b, a);
            }
            5 => {
                let file = &files[dice.below(files.len() as u64) as usize];
                let over = |dice: &mut Dice| dice.range(-0.5, 2.5);
                (d.image_add)(c, Utf8::new(file), dice.coordinate(w), dice.coordinate(h), dice.range(0.0, w), dice.range(0.0, h), over(dice), over(dice), over(dice), a);
            }
            6 => {
                (d.canvas_draw)(c, canvas(dice), dice.coordinate(w), dice.coordinate(h), dice.range(0.0, w), dice.range(0.0, h), r, g, b, a);
            }
            7 => {
                (d.canvas_draw_add)(c, canvas(dice), dice.coordinate(w), dice.coordinate(h), dice.range(0.0, w), dice.range(0.0, h), r * 2.0, g * 2.0, b * 2.0, a);
            }
            8 => (d.circle)(c, dice.coordinate(w), dice.coordinate(h), dice.coordinate(w.max(h) / 2.0), r, g, b, a, dice.pick(&[0.0, -1.0, 0.5, 1.0, 3.3, 20.0, 1e30])),
            9 => (d.triangle)(c, dice.coordinate(w), dice.coordinate(h), dice.coordinate(w), dice.coordinate(h), dice.coordinate(w), dice.coordinate(h), r, g, b, a),
            10 => {
                let corners = [colour(dice), colour(dice), colour(dice), colour(dice)];
                (d.rect_gradient)(c, dice.coordinate(w), dice.coordinate(h), dice.coordinate(w), dice.coordinate(h), corners.as_ptr());
            }
            11 => {
                if dice.below(2) == 0 {
                    (d.pop_clip)(c);
                } else {
                    (d.push_clip)(c, dice.coordinate(w), dice.coordinate(h), dice.coordinate(w), dice.coordinate(h));
                }
            }
            _ => {
                // An egui-like mesh: a fan and a grid of quads sharing vertices.
                let count = 3 + dice.below(24) as usize;
                let vertices: Vec<MeshVertex> = (0..count)
                    .map(|_| MeshVertex {
                        x: dice.coordinate(w),
                        y: dice.coordinate(h),
                        u: if dice.below(8) == 0 { dice.pick(&EXTREMES) } else { dice.range(-0.2, 1.2) },
                        v: if dice.below(8) == 0 { dice.pick(&EXTREMES) } else { dice.range(-0.2, 1.2) },
                        r: dice.channel(),
                        g: dice.channel(),
                        b: dice.channel(),
                        a: dice.channel(),
                    })
                    .collect();
                let indices: Vec<u32> = (0..3 * count).map(|_| dice.below(count as u64 + 1) as u32).collect();
                let texture = if dice.below(3) == 0 { 0 } else { canvas(dice) };
                (d.draw_mesh)(c, texture, vertices.as_ptr(), vertices.len(), indices.as_ptr(), indices.len());
            }
        }
    }
}

fn dice_index(dice: &mut Dice, len: usize) -> usize {
    dice.below(len as u64) as usize
}

#[test]
fn random_scenes_paint_alike_on_the_card() {
    let mut painter = painter();
    let mut canvas = ModCanvas::default();
    let dir = tempfile::tempdir().unwrap();
    let mut dice = Dice(0x5EED);
    let files: Vec<String> = (0..3)
        .map(|n| {
            let (w, h) = (1 + dice.below(9) as u32, 1 + dice.below(9) as u32);
            let image = image::RgbaImage::from_fn(w, h, |_, _| image::Rgba((dice.next() as u32).to_le_bytes()));
            let path = dir.path().join(format!("{n}.png"));
            image.save(&path).unwrap();
            path.to_str().unwrap().to_owned()
        })
        .collect();
    let output = (200, 150);
    let mut canvases = Vec::new();
    for scene in 0..160 {
        same(&mut painter, &mut canvas, output, |d| unsafe {
            if canvases.is_empty() || dice.below(6) == 0 {
                let (w, h) = (1 + dice.below(40) as u32, 1 + dice.below(40) as u32);
                let id = (d.canvas_create)(d.ctx, w, h);
                assert_ne!(id, 0, "scene {scene}");
                let texels: Vec<u8> = (0..w * h * 4).map(|_| dice.next() as u8).collect();
                (d.canvas_update)(d.ctx, id, texels.as_ptr(), texels.len(), 0);
                canvases.push(id);
            }
            for _ in 0..1 + dice.below(40) {
                random_item(d, &mut dice, (output.0 as f32, output.1 as f32), &canvases, &files);
            }
        });
    }
}

#[test]
fn canvas_changes_reach_the_card() {
    let mut painter = painter();
    let mut canvas = ModCanvas::default();
    let output = (64, 64);
    let texels = |seed: u8, w: u32, h: u32| -> Vec<u8> { (0..w * h * 4).map(|i| (i as u8).wrapping_mul(seed) | 1).collect() };
    let mut id = 0;
    let draw = |d: &Overlay, id: u32| unsafe {
        assert_eq!((d.canvas_draw)(d.ctx, id, 0.0, 0.0, 64.0, 64.0, 1.0, 1.0, 1.0, 1.0), 1);
    };
    // Made and filled whole; then a few rows; then whole again; each frame as the CPU paints it.
    same(&mut painter, &mut canvas, output, |d| unsafe {
        id = (d.canvas_create)(d.ctx, 32, 32);
        let all = texels(3, 32, 32);
        (d.canvas_update)(d.ctx, id, all.as_ptr(), all.len(), 0);
        draw(d, id);
    });
    for (n, rect) in [[0, 0, 32, 1], [5, 7, 3, 9], [31, 31, 1, 1], [0, 16, 32, 16]].into_iter().enumerate() {
        same(&mut painter, &mut canvas, output, |d| unsafe {
            let [x, y, w, h] = rect;
            let part = texels(7 + n as u8, w, h);
            assert_eq!((d.canvas_update_rect)(d.ctx, id, x, y, w, h, part.as_ptr(), part.len(), 0), 1);
            draw(d, id);
        });
    }
    // More changes between two draws than a canvas remembers: the card's copy is made again whole.
    same(&mut painter, &mut canvas, output, |d| unsafe {
        for n in 0..(MAX_CHANGES + 3) {
            let part = texels(n as u8, 1, 1);
            (d.canvas_update_rect)(d.ctx, id, n as u32 % 32, n as u32 / 32, 1, 1, part.as_ptr(), part.len(), 0);
        }
        draw(d, id);
    });
    // Drawn, changed, drawn again in one frame: each draw shows the canvas as it was then.
    same(&mut painter, &mut canvas, output, |d| unsafe {
        draw(d, id);
        let part = texels(99, 16, 16);
        (d.canvas_update_rect)(d.ctx, id, 8, 8, 16, 16, part.as_ptr(), part.len(), 0);
        assert_eq!((d.canvas_draw)(d.ctx, id, 16.0, 16.0, 32.0, 32.0, 1.0, 1.0, 1.0, 0.5), 1);
    });
    // Destroyed and made again under the same id at another size.
    same(&mut painter, &mut canvas, output, |d| unsafe {
        (d.canvas_destroy)(d.ctx, id);
        let again = (d.canvas_create)(d.ctx, 9, 5);
        let all = texels(11, 9, 5);
        (d.canvas_update)(d.ctx, again, all.as_ptr(), all.len(), 0);
        draw(d, again);
    });
}

/// `jaxe_canvas`'s `MAX_CANVAS_CHANGES`.
const MAX_CHANGES: usize = 64;

#[test]
fn texels_survive_growth_and_eviction() {
    let mut painter = painter();
    let mut canvas = ModCanvas::default();
    let output = (96, 96);
    // Enough distinct canvases, each drawn in a few frames only, that the texels grow and give room back.
    let mut ids = Vec::new();
    for frame in 0..40u32 {
        same(&mut painter, &mut canvas, output, |d| unsafe {
            if ids.len() < 48 {
                let id = (d.canvas_create)(d.ctx, 256, 128);
                let texels: Vec<u8> = (0..256 * 128 * 4).map(|i: u32| (i ^ frame.wrapping_mul(2_654_435_761)) as u8).collect();
                (d.canvas_update)(d.ctx, id, texels.as_ptr(), texels.len(), 0);
                ids.push(id);
            }
            for (k, &id) in ids.iter().rev().take(3).enumerate() {
                (d.canvas_draw)(d.ctx, id, k as f32 * 30.0, 0.0, 30.0, 96.0, 1.0, 1.0, 1.0, 0.8);
            }
            if frame % 7 == 0 {
                (d.canvas_draw)(d.ctx, ids[0], 0.0, 40.0, 96.0, 20.0, 1.0, 1.0, 1.0, 1.0);
            }
        });
    }
}

#[test]
fn room_given_back_joins_its_neighbours() {
    let mut arena = Arena::default();
    let a = arena.allocate(10, 1);
    let b = arena.allocate(20, 1);
    let c = arena.allocate(30, 1);
    assert_eq!((a, b, c), (0, 10, 30));
    arena.give_back(b, 20);
    arena.give_back(a, 10);
    arena.give_back(c, 30);
    assert_eq!(arena.free, [(0, arena.capacity)], "all room is one stretch again");
    // Entries not drawn this present give their room back before the texels grow.
    let list = ModCanvas::default().collect((1, 1), |_| {});
    let mut placing = Placing { arena: &mut arena, list: &list, present: 2, bytes: Vec::new(), uploads: Vec::new() };
    let capacity = placing.arena.capacity;
    let (first, placed) = placing.entry(Key::Atlas(0), capacity);
    assert!(placed);
    placing.present = 3;
    let (second, placed) = placing.entry(Key::Atlas(1), capacity);
    assert!(placed);
    assert_eq!((first, second, placing.arena.capacity), (0, 0, capacity), "the idle entry made room");
    assert!(!placing.arena.entries.contains_key(&Key::Atlas(0)));
}

#[test]
fn a_painting_never_recorded_uploads_everything_again() {
    // `ModLayer::paint` forgets the arena when the card had no room after encoding: the entries that encoding
    // placed hold nothing, so each must be placed and uploaded anew, in room that is all free again.
    let mut arena = Arena::default();
    let list = ModCanvas::default().collect((1, 1), |_| {});
    let mut placing = Placing { arena: &mut arena, list: &list, present: 1, bytes: Vec::new(), uploads: Vec::new() };
    let _ = placing.atlas(0);
    let sent = placing.uploads.len();
    assert_eq!(sent, 1, "a new atlas is uploaded");
    let _ = placing.atlas(0);
    assert_eq!(placing.uploads.len(), sent, "a placed atlas is not uploaded again");
    let capacity = arena.capacity;
    arena.forget();
    assert!(arena.entries.is_empty());
    assert_eq!((arena.free.as_slice(), arena.capacity), ([(0, capacity)].as_slice(), capacity), "the room is kept, all free");
    let mut placing = Placing { arena: &mut arena, list: &list, present: 2, bytes: Vec::new(), uploads: Vec::new() };
    let _ = placing.atlas(0);
    assert_eq!(placing.uploads.len(), 1, "the forgotten atlas is uploaded again");
}
