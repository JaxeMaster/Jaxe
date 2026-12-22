use super::*;
use crate::d3d12x::descriptors::indexed::{IndexedDescriptors, is_image_handle};
use crate::d3d12x::textures::ImageViewKey;
use crate::resource::texture_words as words;
use jaxe_formats::texture::{Desc as ConsoleDesc, Dimension, LAYOUT_SWIZZLE, Pipes, Swizzle};

const UNNAMED: Content = Content { name_hash: 0 };
const DXGI: u32 = 28;
const SIDE: u32 = 64;
const LEVELS: u32 = 7;

fn description() -> Desc {
    let mut d = words(3, DXGI, (SIDE, SIDE), 1, LEVELS as u16);
    d[11] = LAYOUT_SWIZZLE | Swizzle::SW_4KB_S.0;
    d
}

fn console() -> Layout {
    let desc = ConsoleDesc {
        dimension: Dimension::Tex2d,
        width: SIDE,
        height: SIDE,
        depth: 1,
        mips: LEVELS,
        element_bytes: 4,
        block: 1,
        samples: 1,
        swizzle: Swizzle::SW_4KB_S,
    };
    Layout::for_gpu(&desc, Pipes::SERIES_X, 0).expect("a console layout")
}

pub(super) fn bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed;
    let mut out = vec![0u8; len];
    for chunk in out.chunks_mut(8) {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        chunk.copy_from_slice(&x.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes()[..chunk.len()]);
    }
    out
}

struct Source {
    tiled: Vec<u8>,
    plain: Vec<Vec<u8>>,
}

fn source(seed: u64) -> Source {
    let layout = console();
    let mut tiled = vec![0u8; layout.size as usize];
    let mut plain = Vec::new();
    for level in 0..LEVELS {
        let m = &layout.mips[level as usize];
        let row = (m.width * 4) as usize;
        let image = bytes(seed + u64::from(level), row * m.height as usize);
        layout
            .tile(&mut tiled, level, 0, &image, row, row * m.height as usize)
            .expect("tile a level");
        plain.push(image);
    }
    Source { tiled, plain }
}

fn rig() -> Front {
    let ctx = IndexedDescriptors::test_device();
    let set = Arc::new(IndexedDescriptors::for_test(ctx, 64).unwrap());
    let views = HandleViews::new(Card::Indexed(ctx, set), drop);
    let mut front = Front::new(HostTextures::new(ctx, drop), views, Maker::Here);
    front.submit = Some(Front::send);
    front
}

impl Front {
    fn send(&self) {
        static RETILER: OnceLock<GpuRetiler> = OnceLock::new();
        let ctx = IndexedDescriptors::test_device();
        let retiler = RETILER.get_or_init(|| GpuRetiler::new(ctx).unwrap());
        let mut recorded = None;
        ctx.submit_one_shot(ctx.graphics_queue(), |cmd| {
            recorded = Some(self.record(retiler, cmd));
            Ok(())
        }).expect("the ops' submission");
        let (sent, shows) = self.submitted(recorded.unwrap());
        self.make_shows(shows, false);
        drop(sent);
    }

    fn land(&self, at: usize, bytes: &[u8]) {
        let half = bytes.len() / 2;
        for (a, b) in [(half, bytes.len()), (0, half)] {
            let into = self.model.destination(at + a, b - a);
            let Destination::Buffer(hold) = &into else {
                panic!("a read's destination is its buffer");
            };
            // SAFETY: the hold's bytes, which this request alone writes.
            unsafe { std::ptr::copy_nonoverlapping(bytes[a..].as_ptr(), hold.at(), b - a) };
            self.landed(into, true);
        }
    }
}

fn in_place(class: u64) -> Range {
    Range {
        kind: Kind::InPlace,
        texinfo: 0x1000,
        class,
        desc: description(),
        first: 0,
        size: console().size,
        levels: LEVELS,
        slices: 1,
        shifted: false,
    }
}

#[test]
fn a_mip_handle_is_handed_out_read_landed_shown_and_read_back_through_the_facade() {
    let table = rig();
    let f = &table;
    let src = source(1);
    let h = f.hand_out(&in_place(1), UNNAMED);
    assert_eq!(f.model.kind(h), Some(Kind::InPlace));
    assert_eq!(
        f.views.keys(),
        (0, 0),
        "its views' entry is open, with none yet"
    );
    let at = f.read_into(h, 0, src.tiled.len() as u64) as usize;
    assert!(f.model.reads_pending(h));
    table.land(at, &src.tiled);
    assert!(
        !f.model.reads_pending(h),
        "landed and staged on the landing thread"
    );
    assert_eq!(f.try_level(h, 0, 0).unwrap(), None, "not yet: not issued");
    f.issued(h);
    assert_eq!(f.try_level(h, 0, 0).unwrap(), None, "not yet: not sent");
    table.send();
    assert_eq!(f.model.shown(h).map(|(first, _)| first), Some(0));
    for level in 0..LEVELS {
        let plain = f.try_level(h, level, 0).unwrap().expect("sent");
        assert_eq!(plain.bytes, src.plain[level as usize], "level {level}");
    }
    assert_eq!(f.level(h, 3, 0).unwrap().bytes, src.plain[3]);
    assert!(matches!(
        f.level(h, LEVELS, 0),
        Err(ReadError::NotHeld { .. })
    ));
    let s = f.stats();
    assert_eq!(s.handed_out, [0, 1, 0]);
    assert_eq!(
        (s.reads_asked, s.issued, s.reads),
        (1, 1, LEVELS as u64 + 1)
    );
    assert_eq!((s.not_yet, s.reads_flushed, s.refused[2]), (2, 0, 1));
    assert_eq!((s.shows, s.hosts.uploads), (1, 1));
    f.release(&[h]);
    assert_eq!(f.model.kind(h), None);
    assert!(matches!(
        f.try_level(h, 0, 0),
        Err(ReadError::NotShown { .. })
    ));
    let s = f.stats();
    assert_eq!((s.released, s.refused[0]), (1, 1));
    assert_eq!(s.hosts.made, s.hosts.destroyed, "every texture let go");
}

#[test]
fn a_loaded_handle_is_staged_from_its_bytes_and_shown_at_the_next_submission() {
    let table = rig();
    let f = &table;
    let src = source(2);
    let h = f.hand_out_loaded(Loaded {
        texture: 0x2000,
        desc: description(),
        bytes: &|| &src.tiled,
        row_prefix: 256,
    }).unwrap();
    assert_eq!(f.model.kind(h), Some(Kind::Loaded));
    assert_eq!(
        f.try_level(h, 0, 0).unwrap(),
        None,
        "not yet: its show not sent"
    );
    assert_eq!(f.row_prefix(h, 256).as_deref(), Some(&src.tiled[..256]));
    assert_eq!(f.row_prefix(h, 512), None, "a prefix shorter than asked");
    table.send();
    for level in 0..LEVELS {
        let plain = f.try_level(h, level, 0).unwrap().expect("sent");
        assert_eq!(plain.bytes, src.plain[level as usize], "level {level}");
    }
    let first = f.cached_level0(h).unwrap();
    assert_eq!(first.bytes, src.plain[0]);
    assert!(
        Arc::ptr_eq(&first, &f.cached_level0(h).unwrap()),
        "read once"
    );
    assert_eq!(f.stats().handed_out, [0, 0, 1]);
    assert_eq!(f.stats().premises, [0; 7]);
    f.release(&[h]);
    assert_eq!(f.row_prefix(h, 16), None);
    assert!(f.cached_level0(h).is_err());
}

#[test]
fn a_view_of_a_handle_is_published_at_the_titles_slot_through_the_facade() {
    let table = rig();
    let f = &table;
    let h = f.hand_out(&in_place(1), UNNAMED);
    let view = HandleView {
        handle: h,
        key: ImageViewKey {
            dxgi_format: DXGI,
            view_type: 1,
            base_mip: 0,
            mip_count: LEVELS,
            base_layer: 0,
            layer_count: 1,
            swizzle_mapping: 0x1688,
            usage: crate::vk::ffi::VK_IMAGE_USAGE_SAMPLED_BIT,
            min_lod: 0,
            plane_slice: 0,
        },
        levels: LEVELS,
        desc: resource_desc(&description()),
    };
    let mut slot = [0xFFFF_FFFFu32; 8];
    let at = std::ptr::from_mut(&mut slot) as u64;
    let words = f.publish_view(&view, at).expect("words");
    assert_eq!(slot, words);
    assert!(is_image_handle(&slot));
    slot.fill(0xBAD);
    f.release(&[h]);
    assert_eq!(f.publish_view(&view, at), None, "released");
    let bare = HandleView {
        handle: HANDLE,
        ..view
    };
    assert_eq!(f.publish_view(&bare, at), None);
    assert_eq!(slot, [0xBAD; 8]);
}

#[test]
fn a_blocking_read_of_a_level_not_yet_sent_flushes_the_ops_first() {
    let table = rig();
    let f = &table;
    let src = source(3);
    let h = f.hand_out_loaded(Loaded {
        texture: 0x3000,
        desc: description(),
        bytes: &|| &src.tiled,
        row_prefix: 0,
    }).unwrap();
    assert_eq!(f.level(h, 2, 0).unwrap().bytes, src.plain[2]);
    assert_eq!(f.stats().reads_flushed, 1);
    assert_eq!(f.level(h, 0, 0).unwrap().bytes, src.plain[0]);
    assert_eq!(f.stats().reads_flushed, 1);
    f.release(&[h]);
}

fn plain(desc: &NativeImageDesc, mip: u32, slice: u32) -> PlainLayout {
    let info = dxgi_format_info(desc.dxgi_format).unwrap();
    readback::plain(desc, &info, desc.usage, 0, mip, slice).unwrap()
}

#[test]
fn a_descriptions_shape_is_its_host_texture_and_console_layout() {
    let cube = describe(&words(3, 71, (128, 128), 6, 8), 0).unwrap().full;
    assert!(cube.is_cube);
    assert_eq!(plain(&cube, 7, 5).size, 8, "a 1x1 level is one BC1 block");
    assert!(!describe(&words(3, 28, (64, 32), 6, 7), 0).unwrap().full.is_cube);
    let volume = describe(&words(4, 28, (64, 32), 16, 7), 0).unwrap().full;
    let p = plain(&volume, 1, 0);
    assert_eq!((p.width, p.height, p.depth, p.size), (32, 16, 8, 32 * 4 * 16 * 8));
    let lines = describe(&words(2, 28, (1, 1), 6, 1), 0).unwrap().full;
    assert!(!lines.is_cube, "six slices of a 1D texture are no cube");
    assert_eq!(plain(&lines, 0, 5).size, 4);
    let lines = describe(&words(2, 28, (64, 1), 4, 7), 0).unwrap().full;
    assert_eq!(plain(&lines, 6, 3).size, 4);
}

#[test]
fn colour_tables_are_1d_and_unsupported_layouts_never_read_title_bytes() {
    let colour_table = {
        let mut d: Desc = [0; 14];
        d[..10].copy_from_slice(&[2, 0, 0, 0, 133, 0, 1, 0x1_0001, 29, 1]);
        d
    };
    let line = describe(&colour_table, 0).unwrap();
    assert_eq!(plain(&line.full, 0, 0).size, 133 * 4);
    assert_eq!(line.full.image_type, crate::vk::ffi::VK_IMAGE_TYPE_1D);
    let mut two_samples = words(3, 28, (64, 64), 1, 1);
    two_samples[9] = 2;
    let f = rig();
    for desc in [[0; 14], words(3, 121, (64, 64), 1, 1), two_samples, words(1, 0, (4096, 1), 1, 1)] {
        assert_eq!(f.hand_out_loaded(Loaded {
            texture: 0x2000,
            desc,
            bytes: &|| panic!("unsupported texture read"),
            row_prefix: 0,
        }), None);
    }
}

#[test]
fn a_shapes_plain_levels_are_the_titles_measures() {
    for (dxgi, (w, h), level, measures) in [
        (28, (64, 64), 0, (256, 64, 16_384)),
        (28, (64, 64), 3, (32, 8, 256)),
        (71, (6, 6), 0, (16, 2, 32)),
        (71, (6, 6), 1, (8, 1, 8)),
        (77, (100, 36), 0, (400, 9, 3600)),
        (77, (100, 36), 2, (112, 3, 336)),
        (98, (2048, 512), 0, (8192, 128, 1_048_576)),
        (98, (2048, 512), 11, (16, 1, 16)),
    ] {
        let levels = 32 - u32::max(w, h).leading_zeros();
        let s = describe(&words(3, dxgi, (w, h), 1, levels as u16), 0).unwrap();
        let p = plain(&s.full, level, 0);
        let (row, rows, size) = measures;
        assert_eq!(
            (p.row_pitch, p.rows, p.slice_pitch, p.size),
            (row, rows, size, size),
            "format {dxgi} {w}x{h} level {level}"
        );
    }
}

#[test]
fn an_in_place_range_has_the_full_layout_from_level_0() {
    let desc = words(3, DXGI, (SIDE, SIDE), 1, LEVELS as u16);
    let mut range = Range {
        desc,
        ..in_place(1)
    };
    let rs = range_shape(&range).expect("a shape");
    assert_eq!((rs.shift, rs.full.mip_levels), (0, LEVELS));
    let full_size = rs.layout.size;
    range.first = 3;
    assert_eq!(range_shape(&range).expect("a shape").shift, 0);
    range.kind = Kind::Whole;
    let whole = range_shape(&range).expect("a whole range");
    assert_eq!((whole.shift, whole.layout.size), (0, full_size));
    range.shifted = true;
    let shifted = range_shape(&range).expect("a whole range viewed shifted");
    assert_eq!(shifted.shift, 3);
    assert_eq!(
        (shifted.layout.desc.mips, shifted.layout.desc.width),
        (LEVELS - 3, SIDE >> 3)
    );
    assert_eq!(
        shifted.full.mip_levels, LEVELS,
        "the shape is the full texture's"
    );
    range.first = LEVELS;
    assert!(matches!(range_shape(&range), Err(ShapeError::Layout(_))));
}

#[test]
fn a_title_range_is_shaped_by_its_description_and_read_back() {
    let table = rig();
    let f = &table;
    for (dimension, dxgi, element_bytes, block, width, height, slices, levels) in [
        (3u32, 28u32, 4u32, 1u32, 64u32, 64u32, 1u16, 7u32),
        (3, 71, 8, 4, 16, 16, 1, 5),
        (2, 29, 4, 1, 133, 1, 1, 1),
        (2, 28, 4, 1, 16, 1, 4, 5),
    ] {
        let range = Range {
            desc: words(dimension, dxgi, (width, height), slices, levels as u16),
            levels,
            ..in_place(1)
        };
        let rs = range_shape(&range).expect("a shape");
        let layout = &rs.layout;
        let mut tiled = vec![0u8; layout.size as usize];
        let mut plain = Vec::new();
        for level in 0..levels {
            let m = &layout.mips[level as usize];
            let row = (m.width * element_bytes) as usize;
            let mut images = Vec::new();
            for slice in 0..u32::from(slices) {
                let seed = u64::from(dimension * 100_000 + dxgi * 1000 + level * 10 + slice);
                let image = bytes(seed, row * m.height as usize);
                layout
                    .tile(
                        &mut tiled,
                        level,
                        slice,
                        &image,
                        row,
                        row * m.height as usize,
                    )
                    .expect("tile a level");
                images.push(image);
            }
            plain.push(images);
        }
        let range = Range {
            size: layout.size,
            ..range
        };
        let h = f.hand_out(&range, UNNAMED);
        let at = f.read_into(h, 0, layout.size) as usize;
        table.land(at, &tiled);
        f.issued(h);
        table.send();
        assert!(
            f.model.shown(h).is_some(),
            "dimension {dimension} format {dxgi}: shown"
        );
        for level in 0..levels {
            for slice in 0..u32::from(slices) {
                let p = f.try_level(h, level, slice).unwrap().expect("sent");
                assert_eq!(p.layout.block, block);
                assert_eq!(
                    p.bytes, plain[level as usize][slice as usize],
                    "dimension {dimension} format {dxgi} level {level} slice {slice}"
                );
            }
        }
        f.release(&[h]);
    }
    let h = f.hand_out(&Range {
        desc: words(3, 121, (64, 64), 1, 7),
        ..in_place(1)
    }, UNNAMED);
    assert!(f.model.shown(h).is_none());
    let s = f.stats();
    assert_eq!((s.no_texture, s.formats_121_124), ([1, 0], 1));
    assert_eq!(s.premises, [0; 7]);
    f.release(&[h]);
    assert_eq!(f.stats().hosts.made, f.stats().hosts.destroyed);
}

#[test]
fn a_resource_object_at_a_loaded_handle_is_answered_with_its_title_memory() {
    let table = rig();
    let f = &table;
    let src = source(4);
    let loaded = f.hand_out_loaded(Loaded {
        texture: 0x4000,
        desc: description(),
        bytes: &|| &src.tiled,
        row_prefix: 0,
    }).unwrap();
    let memory = src.tiled.as_ptr() as u64;
    assert_eq!(f.at_handle(loaded), AtHandle::Loaded { memory });
    assert_eq!(f.at_handle(loaded), AtHandle::Loaded { memory });
    let s = f.stats();
    assert_eq!(s.objects_at_loaded, 2);
    assert_eq!(s.premises, [0; 7]);
    assert_eq!(f.model.kind(loaded), Some(Kind::Loaded));
    f.release(&[loaded]);
    assert_eq!(f.at_handle(loaded), AtHandle::Dead);
    assert_eq!(f.stats().objects_at_loaded, 2);
    let bare = f.hand_out_loaded(Loaded {
        texture: 0x5000,
        desc: description(),
        bytes: &|| &[],
        row_prefix: 0,
    }).unwrap();
    assert_eq!(f.at_handle(bare), AtHandle::Refused);
    let s = f.stats();
    assert_eq!(s.objects_at_loaded, 2);
    assert_eq!(s.premises[Premise::OtherKind as usize], 1);
    f.release(&[bare]);
}

#[test]
fn a_named_handle_released_and_handed_out_again_takes_the_kept_texture() {
    const CONTENT: Content = Content { name_hash: 0x73 };
    let table = rig();
    let f = &table;
    f.keep(512 << 20, true, |_| Some(Room::default()));
    let src = source(5);
    let h1 = f.hand_out(&in_place(1), CONTENT);
    assert!(f.wants_reads(h1), "nothing kept yet: it reads");
    let at = f.read_into(h1, 0, src.tiled.len() as u64) as usize;
    table.land(at, &src.tiled);
    f.issued(h1);
    table.send();
    assert_eq!(f.model.shown(h1).map(|(first, _)| first), Some(0));
    f.release(&[h1]);
    let k = f.stats().kept.expect("kept textures on");
    assert_eq!((k.entered, k.kept), (1, 1), "its texture is kept");
    let made = f.stats().hosts.made;

    let h2 = f.hand_out(&in_place(1), CONTENT);
    assert_ne!(h2, HANDLE);
    assert!(!f.wants_reads(h2), "answered by the store: no read");
    f.issued(h2);
    table.send();
    assert_eq!(f.model.shown(h2).map(|(first, _)| first), Some(0));
    for level in 0..LEVELS {
        let plain = f.try_level(h2, level, 0).unwrap().expect("sent");
        assert_eq!(plain.bytes, src.plain[level as usize], "level {level}");
    }
    let s = f.stats();
    let k = s.kept.expect("kept textures on");
    assert_eq!((k.from_kept, k.kept), (1, 0));
    assert_eq!(s.hosts.made, made, "no texture made for it");
    assert_eq!(s.hosts.uploads, 1, "one upload: the first handle's");
    assert_eq!(s.reads_asked, 1);
    f.release(&[h2]);

    let off = rig();
    let h = off.hand_out(&in_place(1), CONTENT);
    assert!(off.wants_reads(h));
    assert_eq!(off.stats().kept, None);
    off.release(&[h]);
}

#[test]
fn kept_bytes_excludes_zero_unwritten_and_classifies_spilled_textures() {
    use crate::d3d12x::streamed_textures::kept::Keep;
    let cases = [
        ("plain", 4096, false, false, Some(Keep::Card(4096))),
        ("zero_bytes", 0, false, false, None),
        ("unwritten", 4096, true, false, None),
        ("spilled", 4096, false, true, Some(Keep::Spilled(4096))),
        ("unwritten_and_spilled", 4096, true, true, None),
    ];
    for (name, bytes, unwritten, spilled, want) in cases {
        assert_eq!(kept_bytes_of(bytes, unwritten, spilled), want, "case {name}");
    }
}
