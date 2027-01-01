mod scheduler;
mod worker;

use super::background::{Item, List};
use super::*;
use std::mem::MaybeUninit;
use std::ptr;

fn table() -> Simulation {
    jaxe_game::hooks::hooks(jaxe_game::KNOWN_BUILDS[0].blake3)
        .unwrap()
        .simulation
        .unwrap()
}

#[test]
fn launcher_modes_wire_only_the_requested_calls() {
    let s = table();
    for key in [None, Some("0"), Some("on"), Some("1 "), Some("invalid")] {
        assert_eq!(Mode::parse(key, false), None);
    }
    for (key, jobs, background) in [
        ("jobs", true, false),
        ("background", false, true),
        ("1", true, true),
    ] {
        assert_eq!(Mode::parse(Some(key), true), None);
        let mode = Mode::parse(Some(key), false).unwrap();
        let mut calls = Vec::new();
        wire(mode, s, |site, to| {
            calls.push((site, to));
            Ok(())
        })
        .unwrap();
        assert_eq!(calls.len(), 2 * usize::from(jobs) + usize::from(background));
        for (site, to) in calls {
            let (expected, original) = if site.rva == s.assignment.rva {
                assert!(background);
                (background::assign as *const () as usize, s.assign)
            } else {
                assert!(jobs);
                (worker as *const () as usize, s.drain)
            };
            assert_eq!(to, expected);
            assert!(jaxe_loader::callhook::is_call_to(
                &site.bytes,
                site.rva,
                original
            ));
        }
    }
}

#[test]
fn installation_stops_on_a_failed_write() {
    let mut attempts = 0;
    let result = wire(Mode::Combined, table(), |_, _| {
        attempts += 1;
        anyhow::ensure!(attempts != 2, "second call refused");
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(attempts, 2);
}

#[test]
fn contending_workers_preserve_every_callback_and_terminal_increment() {
    for (start, end) in [(0, 0), (9, 17), (1, 32), (0, 32), (0, 513), (7, 8195)] {
        let queue = Queue {
            next: AtomicU32::new(start),
            end,
        };
        let hits: Vec<_> = (0..end).map(|_| AtomicU32::new(0)).collect();
        let grouped = AtomicU32::new(0);
        let workers = 8;
        let gate = std::sync::Barrier::new(workers);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    gate.wait();
                    drain_batches(&queue, |part| {
                        if !ptr::eq(part, &queue) {
                            let n = part.end - part.next.load(Relaxed);
                            assert!((2..=8).contains(&n));
                            grouped.fetch_add(n, Relaxed);
                        }
                        loop {
                            let index = part.next.fetch_add(1, Relaxed);
                            if index >= part.end {
                                break;
                            }
                            hits[index as usize].fetch_add(1, Relaxed);
                        }
                    });
                });
            }
        });
        assert_eq!(queue.next.load(Relaxed), end + workers as u32);
        assert_eq!(grouped.load(Relaxed) > 0, end - start >= 32);
        for (index, hit) in hits.iter().enumerate() {
            assert_eq!(hit.load(Relaxed), u32::from(index >= start as usize));
        }
    }
}

// Fixture for the native data boundary. The original assignment consumes the
// thresholds and scores and records its results in the test list.
unsafe extern "system" fn consume(manager: *mut u8, list: *mut List) {
    unsafe {
        let count = manager.add(0xf4).cast::<u32>().read_unaligned() as usize;
        let items = std::slice::from_raw_parts_mut((*list).items, (*list).count as usize);
        for item in items {
            let mut slot = 0;
            while slot + 1 < count {
                let cutoff = manager.add(0x124 + slot * 4).cast::<f32>().read_unaligned();
                if item.score < cutoff {
                    break;
                }
                slot += 1;
            }
            item.phase = manager.add(0x140 + slot).read();
        }
    }
}

#[test]
fn assignment_protects_the_player_nearby_visible_grouped_and_combat_entities() {
    // All pointer fields below refer to storage owned by this test thread.
    thread_local! {
        static PEOPLE: std::cell::Cell<[*const u8; 3]> = const { std::cell::Cell::new([ptr::null(); 3]) };
        static PED_CALLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        static NO_CANDIDATES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    unsafe extern "system" fn ped(id: u32) -> *const u8 {
        PED_CALLS.set(PED_CALLS.get() + 1);
        PEOPLE
            .get()
            .get((id & 0x1ffff) as usize)
            .copied()
            .unwrap_or(ptr::null())
    }
    unsafe extern "system" fn group(_: *const u8, id: u32) -> *const u8 {
        static PAIR: [u32; 2] = [0, 2];
        if id == 0x60002 {
            PAIR.as_ptr().cast()
        } else {
            ptr::null()
        }
    }

    let mut manager = [0u8; 0x160];
    manager[0xf4] = 3;
    manager[0x124..0x128].copy_from_slice(&625f32.to_le_bytes());
    manager[0x128..0x12c].copy_from_slice(&3600f32.to_le_bytes());
    manager[0x140..0x143].copy_from_slice(&[1, 2, 4]);
    let mut mind = [0u8; 0x1b0];
    let mut player_data = [0u8; 0x10b8];
    let mut ped_data = [0u8; 0x10b8];
    let mut aiming = [0u8; 0xf78];
    let mut entities = [[0u8; 0xa0]; 10];
    for (i, entity) in entities.iter_mut().enumerate() {
        entity[0x30] = 3;
        entity[0x9e] = 6;
        entity[0x9c] = 1;
        entity[0x7c] = 4;
        if i == 0 {
            entity[0x9c] = 0;
            entity[0x7c] = 0;
        }
    }
    entities[2][0x7c] = 1; // near, across a cell boundary
    entities[3][0x7c..0x7e].copy_from_slice(&(-4i16).to_le_bytes()); // in front
    entities[4][0x9c] = 2; // grouped
    entities[6][0x30] = 2; // far vehicle
    entities[7][0x30] = 2;
    entities[7][0x7c] = 2; // vehicle inside the protected 80 m
    entities[8][0x30] = 6; // other object
    entities[9][0x9c] = 3; // no ped data
    let player = entities[0].as_ptr();
    let groups = [0u8; 0x290];
    let registry = groups.as_ptr();
    let clock = 1234u32;
    let mut dt = 1.0f32 / 60.0;
    let mut sites = table();
    let mut pool = [0u8; 0x38];
    pool[0x14] = 77;
    let slots = [[u16::MAX; 77]; 4];
    pool[0x20..0x28].copy_from_slice(&(slots.as_ptr() as usize).to_ne_bytes());
    pool[0x30..0x38].copy_from_slice(&(player_data.as_ptr() as usize).to_ne_bytes());
    let no_context = ptr::null::<u8>();
    sites.ped_pool = pool.as_ptr() as usize;
    sites.ped_context = ptr::addr_of!(no_context) as usize;
    sites.player = ptr::addr_of!(player) as usize;
    sites.groups = ptr::addr_of!(registry) as usize;
    sites.clock = ptr::addr_of!(clock) as usize;
    sites.real_step = ptr::addr_of_mut!(dt) as usize;
    sites.ped_data = ped as *const () as usize;
    sites.group_lookup = group as *const () as usize;
    sites.assign = consume as *const () as usize;
    let rt = Runtime { base: 0, sites };
    // SAFETY: all three buffers are large enough for these pointer fields.
    unsafe {
        ped_data
            .as_mut_ptr()
            .add(0x1078)
            .cast::<*mut u8>()
            .write_unaligned(mind.as_mut_ptr());
        aiming
            .as_mut_ptr()
            .add(0x4e0)
            .cast::<*const u8>()
            .write_unaligned(entities[5].as_ptr());
        player_data
            .as_mut_ptr()
            .add(0x10b0)
            .cast::<*const u8>()
            .write_unaligned(aiming.as_ptr());
    }
    PEOPLE.set([player_data.as_ptr(), ped_data.as_ptr(), ped_data.as_ptr()]);
    let mut run = |paused, visible, seconds: f32, fighting: bool| {
        dt = seconds;
        mind[0x1ac] = u8::from(fighting);
        let mut items = entities.each_ref().map(|entity| Item {
            entity: entity.as_ptr(),
            metadata: MaybeUninit::uninit(),
            score: 900.0,
            phase: 0,
            visibility: 0,
            padding: MaybeUninit::uninit(),
        });
        items[1].visibility = visible;
        items[3].visibility = 1;
        items[6].score = 400.0;
        items[7].score = 400.0; // same native band as the distant vehicle
        if NO_CANDIDATES.get() {
            for (i, item) in items.iter_mut().enumerate() {
                if i % 2 == 0 {
                    item.visibility = 4;
                } else {
                    item.score = 3600.0;
                }
            }
        }
        let mut list = List {
            capacity: 10,
            count: 10,
            items: items.as_mut_ptr(),
        };
        let views = || (visible != 1 && visible != 0).then(away_views);
        // SAFETY: all fixture records and callbacks outlive this assignment.
        unsafe {
            background::assign_with_views(&rt, manager.as_mut_ptr(), &mut list, paused, views)
        };
        items.map(|item| item.phase)
    };
    let normal = [2, 2, 2, 2, 2, 2, 1, 1, 2, 2];
    let only_vehicle = [2, 2, 2, 2, 2, 2, 2, 1, 2, 2];
    assert_eq!(
        run(false, 0, 1.0 / 60.0, false),
        [2, 4, 2, 2, 2, 2, 2, 1, 2, 2]
    );
    assert_eq!(run(false, 1, 1.0 / 60.0, false), only_vehicle);
    // Reproduce the street case. A distant solo pedestrian has flags but
    // is well behind the player camera for consecutive frames.
    assert_eq!(
        run(false, 3, 1.0 / 60.0, false),
        [2, 4, 2, 2, 2, 2, 2, 1, 2, 2]
    );
    assert_eq!(run(false, 3, 1.0 / 60.0, true), only_vehicle);
    assert_eq!(run(false, 3, 1.0 / 30.0, false), only_vehicle);
    assert_eq!(run(true, 3, 1.0 / 60.0, false), normal);
    for bits in [5, 8, 9, 0x80, 0xff] {
        assert_eq!(run(false, bits, 1.0 / 60.0, false), only_vehicle);
    }
    assert_eq!(run(false, 0, 1.0 / 60.0, true), only_vehicle);
    assert_eq!(run(false, 0, 1.0 / 30.0, false), only_vehicle);
    assert_eq!(run(true, 0, 1.0 / 60.0, false), normal);
    assert_eq!(run(false, 0, f32::NAN, false), normal);
    assert_eq!(run(false, 0, 1.0 / 18.0, false), normal);
    NO_CANDIDATES.set(true);
    PED_CALLS.set(0);
    assert_eq!(
        run(false, 0, 1.0 / 60.0, false),
        [2, 4, 2, 4, 2, 4, 1, 4, 2, 4]
    );
    assert_eq!(PED_CALLS.get(), 0, "no eligible scores require player data");
    NO_CANDIDATES.set(false);
    PEOPLE.set([ptr::null(); 3]);
    assert_eq!(run(false, 0, 1.0 / 60.0, false), normal);
}

pub(super) fn away_views() -> background::Views {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let camera = jaxe_gpu::dlssfg::Camera {
        matrix: [
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [1., 0., 0., 0.],
            [0., 0., 0., 1.],
        ],
        fov_degrees: 60.,
        aspect: 16. / 9.,
        near: 0.1,
        far: 1000.,
    };
    [(camera, now - Duration::from_millis(16)), (camera, now)]
}

#[test]
#[ignore = "requires JAXE_GAME_DIR with the supported title"]
fn mapped_image_refuses_one_mismatch_then_installs_all_calls_without_starting() {
    let path = std::path::PathBuf::from(std::env::var_os("JAXE_GAME_DIR").unwrap())
        .join("game_scarlett_master.exe");
    let prepared = jaxe_loader::prepare(&std::fs::read(path).unwrap()).unwrap();
    let hash = prepared.original_hash.to_hex();
    let s = jaxe_game::hooks::hooks(&hash).unwrap().simulation.unwrap();
    let dir = std::env::temp_dir().join(format!("jaxe-sim-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let image = jaxe_loader::load(&prepared, &dir).unwrap();
    let base = image.base();
    let size = image.info().size_of_image as usize;
    let sites = [s.workers[0], s.workers[1], s.assignment];
    let before = sites.map(|site| site.bytes);
    // SAFETY: unstarted private mapping. Compare only the call instructions.
    let read = || sites.map(|site| unsafe { ((base + site.rva) as *const [u8; 5]).read() });
    let result = std::panic::catch_unwind(|| unsafe {
        assert_eq!(read(), before);
        install_mode("unknown", base, size, Mode::Combined).unwrap();
        install_mode(&hash, base, s.assign, Mode::Combined).unwrap();
        assert_eq!(read(), before);
        let last = base + s.assignment.rva;
        let nop = [0x90; 5];
        jaxe_loader::patch(last, &before[2], &nop).unwrap();
        install_mode(&hash, base, size, Mode::Combined).unwrap();
        assert_eq!(read(), [before[0], before[1], nop]);
        let rt = Runtime { base, sites: s };
        assert!(rt.matches(size, Mode::Jobs));
        assert!(!rt.matches(size, Mode::Background));
        worker::compare_with_original(&rt);
        jaxe_loader::patch(last, &nop, &before[2]).unwrap();
        assert!(rt.matches(size, Mode::Combined));
        let (slot, old) = image.bound_import("VCRUNTIME140.dll", "memset").unwrap();
        assert_eq!(slot, 0x6794368);
        image
            .hook_import(
                "VCRUNTIME140.dll",
                "memset",
                scheduler::fill as *const () as usize,
            )
            .unwrap();
        scheduler::compare_with_original(&rt, size);
        image
            .hook_import("VCRUNTIME140.dll", "memset", old)
            .unwrap();
        // A return is not necessarily the end of the function. Exercise
        // the final byte of each routine, including out-of-line blocks.
        let ped_checks = s
            .ped_checks
            .into_iter()
            .zip(PED_CHECKS)
            .map(|(start, (len, _))| ("pedestrian fallback", start, len, Mode::Background));
        for (name, start, len, affected) in [
            ("drain", s.drain, 0xcd, Mode::Jobs),
            ("assign", s.assign, 0x58c, Mode::Background),
            ("schedule", s.schedule_lookup, 0x97, Mode::Background),
            ("ped", s.ped_data, 0x4b, Mode::Background),
            ("group", s.group_lookup, 0x145, Mode::Background),
        ]
        .into_iter()
        .chain(ped_checks)
        {
            assert!(rt.matches(size, Mode::Combined));
            assert!(start + len <= size);
            let end = base + start + len;
            let original = [((end - 1) as *const u8).read()];
            let changed = [original[0] ^ 1];
            jaxe_loader::patch(end - 1, &original, &changed).unwrap();
            assert_eq!(
                rt.matches(size, Mode::Jobs),
                affected != Mode::Jobs,
                "{name}"
            );
            assert_eq!(
                rt.matches(size, Mode::Background),
                affected != Mode::Background,
                "{name}"
            );
            assert!(!rt.matches(size, Mode::Combined), "{name}");
            for mode in [affected, Mode::Combined] {
                install_mode(&hash, base, size, mode).unwrap();
                assert_eq!(read(), before, "{name} should block {mode:?}");
            }
            jaxe_loader::patch(end - 1, &changed, &original).unwrap();
        }
        assert_eq!(read(), before);
        install_mode(&hash, base, size, Mode::Combined).unwrap();
        for (i, call) in read().iter().enumerate() {
            assert_ne!(call, &before[i]);
            assert_eq!(call[0], 0xe8);
            let disp = i32::from_le_bytes(call[1..].try_into().unwrap());
            let to = (base + sites[i].rva + 5).wrapping_add_signed(disp as isize);
            let expected = if i == 2 {
                background::assign as *const ()
            } else {
                worker as *const ()
            };
            if to != expected as usize {
                // Loader relay for destinations outside rel32 range.
                assert_eq!((to as *const [u8; 6]).read(), [0xff, 0x25, 0, 0, 0, 0]);
                assert_eq!(
                    ((to + 6) as *const usize).read_unaligned(),
                    expected as usize
                );
            }
        }
    });
    // SAFETY: no title thread was started and no mapping is used after this point.
    unsafe { image.unload() };
    std::fs::remove_file(dir.join(prepared.file_name())).unwrap();
    std::fs::remove_dir(dir).unwrap();
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
}
