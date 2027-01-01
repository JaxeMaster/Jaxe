//! Run the actual assignment routine against a single private component.
//! No started title, live objects or write to a player's files.
use super::*;

// SAFETY: same arguments as the memset import in the checked routine.
pub(super) unsafe extern "C" fn fill(dst: *mut u8, value: i32, len: usize) -> *mut u8 {
    unsafe { dst.write_bytes(value as u8, len) };
    dst
}

fn put<T: Copy>(bytes: &mut [u8], offset: usize, value: T) {
    assert!(offset + size_of::<T>() <= bytes.len());
    // SAFETY: checked range in the test buffer.
    unsafe {
        bytes
            .as_mut_ptr()
            .add(offset)
            .cast::<T>()
            .write_unaligned(value)
    };
}

// SAFETY: only called on a verified private mapping before any title thread.
pub(super) unsafe fn compare_with_original(rt: &Runtime, size: usize) {
    const POOL: usize = 0xabb_fa58;
    const ACTIVE: usize = 0x997_4ab0;
    const ID: u32 = 3 << 17;
    assert!(size > POOL + 0x238 && size > ACTIVE);
    let s = rt.sites;
    // One slot in the pedestrian pool, one record, one schedule component.
    let mut component = [0u8; 0x120];
    let mut data = [0u8; 0x1a0];
    put(&mut data, 0xa0, component.as_mut_ptr());
    let mut record = [0u8; 0x40];
    put(&mut record, 0x30, data.as_ptr());
    let descriptors = [record.as_ptr() as usize, record.len()];
    let indices = [0u16];
    let mut pool = [0u8; 0x238];
    put(&mut pool, 0x14, 1u32);
    put(&mut pool, 0x20, indices.as_ptr());
    put(&mut pool, 0x30, descriptors.as_ptr());
    let mut entity = [0u8; 0xa0];
    entity[0x30] = 3;
    entity[0x7c] = 4; // 128 m behind the test camera
    put(&mut entity, 0x9c, ID);
    let mut manager = [0u8; 0x160];
    put(&mut manager, 0xf4, 4u32);
    put(&mut manager, 0x124, [16900f32, 90000., 302500.]);
    put(&mut manager, 0x140, [1u8, 2, 3, 6]);
    // SAFETY: these data globals are private to the mapping, all referenced
    // records stay live, and the original code only sees one valid entry.
    unsafe {
        let selector = (rt.base + s.schedule_kind) as *mut u8;
        let active = (rt.base + ACTIVE) as *mut u8;
        let table = (rt.base + POOL) as *mut [u8; 0x238];
        let old_selector = selector.replace(0);
        let old_active = active.replace(1);
        let old_table = table.replace(pool);
        let native: unsafe extern "system" fn(*mut u8, *mut List) =
            std::mem::transmute(rt.base + s.assign);
        let mut assign = |score: f32, hooked: Option<(&Runtime, bool)>| {
            component.fill(0);
            component[0xe8] = 3;
            component[0x116] = 1;
            let mut item = Item {
                entity: entity.as_ptr(),
                metadata: MaybeUninit::new([0; 8]),
                score,
                phase: 1,
                visibility: 3,
                padding: MaybeUninit::new([0; 2]),
            };
            let mut list = List {
                capacity: 1,
                count: 1,
                items: &mut item,
            };
            if let Some((world, camera)) = hooked {
                background::assign_with_views(
                    world,
                    manager.as_mut_ptr(),
                    &mut list,
                    false,
                    || camera.then(away_views),
                );
            } else {
                native(manager.as_mut_ptr(), &mut list);
            }
            let measured = (component[0x115], component[0x114]);
            #[cfg(feature = "bench")]
            assert_eq!(background::probe::periods(rt, ID), Some(measured));
            measured
        };
        assert_eq!(assign(16899., None), (1, 1));
        assert_eq!(assign(16900., None), (2, 2));
        assert_eq!(assign(90000., None), (3, 3));
        assert_eq!(assign(302500., None), (6, 6));
        check_pedestrian(rt, size, |world, camera| {
            assign(16899., Some((world, camera)))
        });
        table.write(old_table);
        active.write(old_active);
        selector.write(old_selector);
    }
}

// SAFETY: private mapping as above. Exercise the real component lookup,
// score adjustment, assignment and final period with one NPC and one player.
unsafe fn check_pedestrian(
    rt: &Runtime,
    size: usize,
    mut run: impl FnMut(&Runtime, bool) -> (u8, u8),
) {
    const WIDTH: usize = 77;
    const ID: u32 = 3 << 17;
    assert!(size > rt.sites.ped_pool + 0x38);
    unsafe extern "system" fn solo(_: *const u8, _: u32) -> *const u8 {
        ptr::null()
    }
    let mut player = [0u8; 0xa0];
    player[0x30] = 3;
    put(&mut player, 0x9c, ID + 1);
    let player_ref = player.as_ptr();
    let player_data = [0u8; 0x10b8];
    let mut descriptors = [0u8; 0x340];
    put(&mut descriptors, 0x330, player_data.as_ptr());
    put(&mut descriptors, 0x338, player_data.len());
    let mut slots = [[u16::MAX; WIDTH]; 2];
    slots[1][0x33] = 0;
    let mut pool = [0u8; 0x38];
    put(&mut pool, 0x14, WIDTH as u32);
    put(&mut pool, 0x20, slots.as_mut_ptr());
    put(&mut pool, 0x30, descriptors.as_ptr());
    let mut states = [0u8; 2];
    let mut state_ptr = states.as_mut_ptr();
    let mut context = [0u8; 0x20];
    let mut mode = [0u8; 0x416];
    mode[0x415] = 1;
    put(&mut context, 0x18, mode.as_mut_ptr());
    let mut context_ptr = context.as_ptr();
    let group_bytes = [0u8; 0x290];
    let groups = group_bytes.as_ptr();
    let step = 1.0f32 / 60.;
    let mut s = rt.sites;
    s.player = ptr::addr_of!(player_ref) as usize;
    s.groups = ptr::addr_of!(groups) as usize;
    s.real_step = ptr::addr_of!(step) as usize;
    s.group_lookup = solo as *const () as usize;
    s.assign += rt.base;
    s.clock += rt.base;
    s.ped_data += rt.base;
    s.ped_pool += rt.base;
    s.ped_states = ptr::addr_of_mut!(state_ptr) as usize;
    s.ped_context = ptr::addr_of_mut!(context_ptr) as usize;
    s.schedule_lookup += rt.base;
    s.schedule_kind += rt.base;
    let world = Runtime { base: 0, sites: s };
    unsafe {
        let table = s.ped_pool as *mut [u8; 0x38];
        let old_pool = table.replace(pool);
        assert_eq!(run(&world, false), (1, 1));
        assert_eq!(run(&world, true), (2, 2));
        for column in [0x25, 0x46, 0x33] {
            slots[0][column] = 0;
            assert_eq!(run(&world, true), (1, 1));
            slots[0][column] = u16::MAX;
        }
        state_ptr.write(0x82);
        assert_eq!(run(&world, true), (1, 1));
        ptr::addr_of_mut!(state_ptr).write(ptr::null_mut());
        assert_eq!(run(&world, true), (1, 1));
        mode.as_mut_ptr().add(0x415).write(0);
        assert_eq!(run(&world, true), (2, 2));
        (*table)[0x14] = 76;
        assert_eq!(run(&world, true), (1, 1));
        (*table)[0x14] = WIDTH as u8;
        let slot_ptr = table.cast::<u8>().add(0x20).cast::<*const u16>();
        let old_slots = slot_ptr.replace(ptr::null());
        assert_eq!(run(&world, true), (1, 1));
        slot_ptr.write(old_slots);
        assert_eq!(run(&world, true), (2, 2));
        ptr::addr_of_mut!(context_ptr).write(ptr::null());
        assert_eq!(run(&world, true), (1, 1));
        table.write(old_pool);
    }
}
