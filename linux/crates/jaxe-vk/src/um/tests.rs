use super::*;
use crate::vk::ffi::{VK_MEMORY_HEAP_DEVICE_LOCAL_BIT, VkPhysicalDeviceMemoryProperties};

const MIB: usize = 1 << 20;
const GIB: u64 = 1 << 30;

#[test]
fn a_title_address_moves_by_the_card_base_and_null_stays_null() {
    let cases = [
        (0, 0, 0),
        (0, 0x12_3456_7000, 0x12_3456_7000),
        (0, u64::MAX, u64::MAX),
        (0x7ffc_0000_0000, 0, 0),
        (0x7ffc_0000_0000, 0x12_3456_7000, 0x800e_3456_7000),
    ];
    for (base, va, card) in cases {
        assert_eq!(card_address(base, va), card, "{va:#x} over {base:#x}");
    }
}

fn heaps(list: &[(u64, bool)]) -> VkPhysicalDeviceMemoryProperties {
    // SAFETY: a plain C struct of integers, all-zero is a valid value.
    let mut memory: VkPhysicalDeviceMemoryProperties = unsafe { std::mem::zeroed() };
    memory.memoryHeapCount = list.len() as u32;
    for (heap, &(size, local)) in memory.memoryHeaps.iter_mut().zip(list) {
        heap.size = size;
        heap.flags = if local { VK_MEMORY_HEAP_DEVICE_LOCAL_BIT } else { 0 };
    }
    memory
}

#[test]
fn a_discrete_card_with_a_small_bar_is_unreached_and_an_apu_carve_out_is_not() {
    let mb = MIB as u64;
    // RX 7700 XT, resizable BAR off: 12 GB card-only heap, 8 GB system heap, 256 MB visible heap.
    let off = heaps(&[(12016 * mb, true), (7949 * mb, false), (256 * mb, true)]);
    assert!(unreached(256 * mb, &off));
    // An APU's 512 MB carve-out, all of which the CPU reaches.
    let apu = heaps(&[(512 * mb, true), (7949 * mb, false)]);
    assert!(!unreached(512 * mb, &apu));
    // A system heap larger than the visible one does not count: it is not the card's.
    let system_only = heaps(&[(256 * mb, true), (15898 * mb, false)]);
    assert!(!unreached(256 * mb, &system_only));
}

#[test]
fn a_later_ask_replaces_only_the_part_it_covers() {
    let mut asked = Requested::default();
    asked.ask(0x4000_0000, 0x40_0000, false, false);
    asked.ask(0x4010_0000, 0x20_0000, true, true);
    asked.ask(0x4018_0000, 0x08_0000, false, false);
    asked.ask(0x5000_0000, 0x10_0000, false, true);
    asked.ask(0x6000_0000, 0x1_0000, true, false);
    asked.ask(0x6000_0000, 0x1_0000, false, false);
    let combined = |asked: &Requested| asked.ranges(|range| range.combined);
    let heap = |asked: &Requested| asked.ranges(|range| range.heap);
    assert_eq!(heap(&asked), [(0x4010_0000, 0x4018_0000), (0x4020_0000, 0x4030_0000), (0x5000_0000, 0x5010_0000)]);
    assert_eq!(combined(&asked), [(0x4010_0000, 0x4018_0000), (0x4020_0000, 0x4030_0000)]);
    asked.ask(0x4000_0000, 0x40_0000, true, false);
    assert_eq!(combined(&asked), [(0x4000_0000, 0x4040_0000)]);
    assert_eq!(heap(&asked), [(0x5000_0000, 0x5010_0000)]);
}

#[test]
fn the_pool_pages_under_an_address_are_those_of_the_view_over_it() {
    let views = ViewMap::from([(0x10_0000usize, (0x2_0000usize, 3u32, 0x40_0000u64)), (0x20_0000, (0x1_0000, 5, 0))]);
    assert_eq!(pages_in(&views, 0x10_0000), Some((3, 0x40_0000)));
    assert_eq!(pages_in(&views, 0x11_0100), Some((3, 0x41_0100)), "the byte of the pool under it");
    assert_eq!(pages_in(&views, 0x12_0000), None, "past the end of the view before it");
    assert_eq!(pages_in(&views, 0xf_ffff), None, "below every view");
    assert_eq!(pages_in(&views, 0x20_ffff), Some((5, 0xffff)));
    assert_eq!(pages_in(&ViewMap::new(), 0x10_0000), None);
}

#[test]
fn a_mapping_threads_own_bind_finds_what_a_queue_point_bound_first() {
    let waiting = binds::Pending::new();
    let at = SPACE.1 - 3 * K64;
    let order = stage_now_in(&waiting, [shows(binds::Name::Pool(0x7a00_0000), 0, at, K64, binds::Shadow::Follows)]);
    let mut driver_calls = 0usize;
    let mut bind = |batch: &[binds::Bind]| -> Result<(), (usize, i32)> {
        driver_calls += batch.len();
        Ok(())
    };
    assert_eq!(flush_waiting_in(&waiting, None, |_| true, &mut bind, |_| {}), 0);
    assert!(bind_staged_in(&waiting, order, Vec::new(), &mut bind, |_| {}), "nothing of the list is left: success");
    assert_eq!(driver_calls, 1, "the queue point bound it, and only once");
}

/// ABI 2's entry, as `radv_um.h` pins it with a static assert.
#[test]
fn a_bind_entry_is_forty_bytes_laid_out_as_the_driver_reads_it() {
    use crate::vk::ffi::VkUnifiedMemoryBindJAXE as Entry;
    use std::mem::{align_of, offset_of, size_of};
    assert_eq!((size_of::<Entry>(), align_of::<Entry>()), (40, 8));
    let offsets = [
        offset_of!(Entry, address),
        offset_of!(Entry, size),
        offset_of!(Entry, pool),
        offset_of!(Entry, offset),
        offset_of!(Entry, flags),
        offset_of!(Entry, _pad),
    ];
    assert_eq!(offsets, [0, 8, 16, 24, 32, 36]);
}

fn paged(window: u64, bytes: u64, origin: Origin, card: bool) -> Pool {
    Pool {
        origin,
        name: binds::Name::Pool(window),
        vram: card,
        bytes,
        views: 0,
        dead: false,
        want_card: card,
        pages: pages_of(bytes, card),
    }
}

fn state_of(pools: Vec<Pool>, views: &[(usize, (usize, u32, u64))]) -> Mutex<State> {
    Mutex::new(State {
        pools: pools.into_iter().map(Some).collect(),
        views: views.iter().copied().collect(),
        spans: BTreeMap::new(),
        seq: 0,
        changed: VecDeque::new(),
        kept: BTreeMap::new(),
    })
}

fn bind_recorded(waiting: &binds::Pending, order: binds::Order, seen: &mut Vec<binds::Bind>, ok: bool) -> bool {
    let done = waiting.flush(
        None,
        |o| o == order,
        |batch| {
            seen.extend_from_slice(batch);
            if ok { Ok(()) } else { Err((0, -2)) }
        },
        |_| {},
    );
    if done.is_err() {
        let again = waiting.flush(None, |o| o == order, |_| Ok(()), |_| {});
        assert!(again.is_ok());
    }
    done.is_ok()
}

#[test]
fn hide_image_pages_commits_forget_and_pool_free_only_when_the_cpu_part_is_hidden() {
    let waiting = binds::Pending::new();
    let at = 0x1_0000_0000usize;
    let len = K64;
    let mut dying = paged(0xdead_beef, len as u64, Origin::Images, false);
    (dying.views, dying.dead) = (1, true);
    let state = state_of(vec![dying], &[(at, (len, 0, 0))]);

    let mut freed = 0usize;
    let mut hides = 0usize;
    let ok = hide_image_pages_with(
        &state,
        &waiting,
        at,
        len,
        |_, _| {
            hides += 1;
            false
        },
        |_| panic!("no bind when the CPU's part was not taken back"),
        |_| freed += 1,
    );
    assert!(!ok);
    assert_eq!((hides, freed), (1, 0));
    {
        let guard = state.lock().unwrap();
        assert_eq!(guard.views.get(&at), Some(&(len, 0, 0)));
        assert_eq!(guard.pools[0].as_ref().expect("dead pool must remain pinned").views, 1);
    }

    let mut seen = Vec::new();
    let ok = hide_image_pages_with(
        &state,
        &waiting,
        at,
        len,
        |_, _| {
            hides += 1;
            true
        },
        |order| bind_recorded(&waiting, order, &mut seen, true),
        |_| freed += 1,
    );
    assert!(ok);
    assert_eq!((hides, freed), (2, 1));
    assert_eq!(seen, vec![shows_nothing(at, len)]);
    {
        let guard = state.lock().unwrap();
        assert!(guard.views.get(&at).is_none());
        assert!(guard.pools[0].is_none());
    }

    let ok = hide_image_pages_with(&state, &waiting, at, len, |_, _| panic!("no hide without a view"), |_| panic!("no bind without a view"), |_| freed += 1);
    assert!(ok);
    assert_eq!((hides, freed), (2, 1));
}

fn two_image_pools(bytes: u64) -> Mutex<State> {
    state_of(vec![paged(0x1000_0000, bytes, Origin::Images, true), paged(0x2000_0000, bytes, Origin::Images, true)], &[])
}

#[test]
fn show_image_pages_batch_binds_every_run_in_one_call() {
    let waiting = binds::Pending::new();
    let state = two_image_pools(4 * K64 as u64);
    let entries = [
        ImagePageMap { id: 0, offset: 0, len: K64, at: 0x1_0000_0000, cpu: false },
        ImagePageMap { id: 1, offset: K64 as u64, len: 2 * K64, at: 0x1_0001_0000, cpu: false },
        ImagePageMap { id: 0, offset: 2 * K64 as u64, len: K64, at: 0x1_0003_0000, cpu: true },
    ];
    let mut access = Vec::new();
    let mut seen = Vec::new();
    let mut binds = 0;
    let res = show_image_pages_batch_with(
        &state,
        &waiting,
        &entries,
        |_, _, _, _, cpu| {
            access.push(cpu);
            true
        },
        |_, _| panic!("unexpected rollback hide"),
        |order| {
            binds += 1;
            bind_recorded(&waiting, order, &mut seen, true)
        },
        |_| panic!("unexpected free_pool"),
    );
    assert_eq!(res, Ok(()));
    assert_eq!(access, [Access::None, Access::None, Access::ReadWrite], "the CPU's access only where it asked");
    let zero = |window, offset| binds::Source::Pages { name: binds::Name::Pool(window), offset, shadow: binds::Shadow::Zero };
    assert_eq!(binds, 1);
    assert_eq!(
        seen,
        vec![
            binds::Bind { at: 0x1_0000_0000, len: K64 as u64, source: zero(0x1000_0000, 0) },
            binds::Bind { at: 0x1_0001_0000, len: 2 * K64 as u64, source: zero(0x2000_0000, K64 as u64) },
            binds::Bind { at: 0x1_0003_0000, len: K64 as u64, source: zero(0x1000_0000, 2 * K64 as u64) },
        ],
        "one bind, every run, the shadow reading zero"
    );

    let guard = state.lock().unwrap();
    assert_eq!(guard.pools[0].as_ref().unwrap().views, 2);
    assert_eq!(guard.pools[1].as_ref().unwrap().views, 1);
    assert_eq!(guard.views.get(&0x1_0001_0000), Some(&(2 * K64, 1, K64 as u64)));
}

#[test]
fn show_image_pages_batch_validation_rollback_and_bind_failures() {
    let waiting = binds::Pending::new();
    let state = two_image_pools(2 * K64 as u64);

    let oob = [
        ImagePageMap { id: 0, offset: 0, len: K64, at: 0x1_0000_0000, cpu: true },
        ImagePageMap { id: 1, offset: 2 * K64 as u64, len: K64, at: 0x1_0001_0000, cpu: true },
    ];
    let res = show_image_pages_batch_with(
        &state,
        &waiting,
        &oob,
        |_, _, _, _, _| panic!("must not show after validation failure"),
        |_, _| panic!("must not hide"),
        |_| panic!("must not bind"),
        |_| panic!("must not free pool"),
    );
    assert_eq!(res, Err(Vec::new()));
    assert_eq!(state.lock().unwrap().pools[0].as_ref().unwrap().views, 0);

    let entries = [
        ImagePageMap { id: 0, offset: 0, len: K64, at: 0x1_0000_0000, cpu: true },
        ImagePageMap { id: 1, offset: 0, len: K64, at: 0x1_0001_0000, cpu: true },
        ImagePageMap { id: 0, offset: K64 as u64, len: K64, at: 0x1_0002_0000, cpu: true },
        ImagePageMap { id: 1, offset: K64 as u64, len: K64, at: 0x1_0003_0000, cpu: true },
    ];
    let mut hides = Vec::new();
    let res = show_image_pages_batch_with(
        &state,
        &waiting,
        &entries,
        |_, _, _, at, _| at != 0x1_0002_0000,
        |at, len| {
            hides.push((at, len));
            at != 0x1_0000_0000
        },
        |_| panic!("must not bind after the CPU's part failed"),
        |_| {},
    );
    assert_eq!(res, Err(vec![0, 2]));
    assert_eq!(hides, vec![(0x1_0000_0000, K64), (0x1_0001_0000, K64)]);
    {
        let guard = state.lock().unwrap();
        assert_eq!(guard.pools[0].as_ref().unwrap().views, 1, "entry 0 keeps pool 0 pinned");
        assert_eq!(guard.pools[1].as_ref().unwrap().views, 0, "taken-back entry 1 & untouched 3 unpinned");
        assert!(guard.views.is_empty());
    }

    let state = two_image_pools(2 * K64 as u64);
    let two = [
        ImagePageMap { id: 0, offset: 0, len: K64, at: 0x1_0000_0000, cpu: false },
        ImagePageMap { id: 1, offset: 0, len: K64, at: 0x1_0001_0000, cpu: false },
    ];
    let mut seen = Vec::new();
    let res = show_image_pages_batch_with(
        &state,
        &waiting,
        &two,
        |_, _, _, _, access| access == Access::None,
        |_, _| panic!("must not hide on a failed bind"),
        |order| bind_recorded(&waiting, order, &mut seen, false),
        |_| panic!("must not free pinned pools"),
    );
    assert_eq!(res, Ok(()));
    assert_eq!(seen.len(), 2, "both runs were in the one failed bind");
    let guard = state.lock().unwrap();
    assert_eq!(guard.pools[0].as_ref().unwrap().views, 1);
    assert_eq!(guard.pools[1].as_ref().unwrap().views, 1);
    assert_eq!(guard.views.len(), 2);
}

const HEAP: usize = 0xa00_0000;

fn heap_state(at: usize, half: usize) -> Mutex<State> {
    let pool = || {
        let mut pool = paged(0, half as u64, Origin::TitlePages, false);
        pool.views = 1;
        pool
    };
    state_of(vec![pool(), pool()], &[(at, (half, 0, 0)), (at + half, (half, 1, 0))])
}

/// #2002: a page-mapping copy's hide the card keeps must keep its pool alive, or the pool is freed
/// (or its free refused by the driver) while the card's page table still points into it.
#[test]
fn a_hide_the_card_keeps_pins_its_pool_until_its_last_part_is_shown_again() {
    let at = 0x7_4000_0000;
    let state = heap_state(at, 8 * MIB);
    let mut state = state.lock().unwrap();
    let (_, dead) = forget(&mut state, at, 4 * MIB);
    assert!(dead.is_empty());
    let (removed, _) = forget(&mut state, at + 4 * MIB, 4 * MIB);
    assert_eq!(removed, vec![(at + 4 * MIB, 4 * MIB, 0)]);
    card_kept(&mut state, &removed);
    assert_eq!(state.pools[0].as_ref().unwrap().views, 1, "the kept range holds the pool");
    state.pools[0].as_mut().unwrap().dead = true;

    let (cut, dead) = unkeep_card(&mut state, at + 5 * MIB, MIB);
    assert_eq!(cut, vec![(at + 5 * MIB, MIB)]);
    assert!(dead.is_empty(), "the two sides left kept still hold the pool");
    assert_eq!(state.pools[0].as_ref().unwrap().views, 2);

    let (_, dead) = unkeep_card(&mut state, at + 4 * MIB, MIB);
    assert!(dead.is_empty());
    let (cut, dead) = unkeep_card(&mut state, at, 8 * MIB);
    assert_eq!(cut, vec![(at + 6 * MIB, 2 * MIB)]);
    assert_eq!(dead.len(), 1, "the last kept part gone, the dead pool is the caller's to free");
    assert!(state.pools[0].is_none());
    assert!(card_kept_at().range(at..at + 8 * MIB).next().is_none());
}

#[test]
fn a_redirect_pins_its_pools_refuses_overlap_and_restores_once() {
    let state = heap_state(HEAP, 8 * MIB);
    let mut freed = 0;
    let mut shows = 0;
    assert!(map_gpu_only_keep_cpu_with(&state, 7, 0, 10 * MIB, HEAP, || { shows += 1; true }, |_| freed += 1));
    {
        let s = state.lock().unwrap();
        assert!(s.kept[&HEAP].shown && !s.kept[&HEAP].broken);
        assert_eq!(s.pools[0].as_ref().unwrap().views, 2);
        assert_eq!(s.pools[1].as_ref().unwrap().views, 2);
    }
    assert!(!map_gpu_only_keep_cpu_with(&state, 7, 0, K64, HEAP + 10 * MIB - K64, || { shows += 1; true }, |_| freed += 1));
    assert_eq!(shows, 1);
    let mut gives = 0;
    assert!(!restore_gpu_identity_with(&state, HEAP, 8 * MIB, || { gives += 1; true }, |_| freed += 1));
    assert!(!restore_gpu_identity_with(&state, HEAP + K64, 10 * MIB, || { gives += 1; true }, |_| freed += 1));
    assert_eq!(gives, 0);
    assert!(!restore_gpu_identity_with(&state, HEAP, 10 * MIB, || { gives += 1; false }, |_| freed += 1));
    assert_eq!(state.lock().unwrap().pools[0].as_ref().unwrap().views, 2);
    assert!(restore_gpu_identity_with(&state, HEAP, 10 * MIB, || { gives += 1; true }, |_| freed += 1));
    assert_eq!(gives, 2);
    {
        let s = state.lock().unwrap();
        assert!(s.kept.is_empty());
        assert_eq!(s.pools[0].as_ref().unwrap().views, 1);
        assert_eq!(s.pools[1].as_ref().unwrap().views, 1);
    }
    assert!(!restore_gpu_identity_with(&state, HEAP, 10 * MIB, || { gives += 1; true }, |_| freed += 1));
    assert_eq!((gives, freed), (2, 0));
}

#[test]
fn a_refused_redirect_lets_go_of_its_pins_and_frees_a_pool_that_died_meanwhile() {
    let state = heap_state(HEAP, 8 * MIB);
    let mut freed = 0;
    let ok = map_gpu_only_keep_cpu_with(
        &state,
        7,
        0,
        8 * MIB,
        HEAP,
        || {
            let mut s = state.lock().unwrap();
            let _ = forget(&mut s, HEAP, 8 * MIB);
            s.pools[0].as_mut().unwrap().dead = true;
            assert_eq!(s.pools[0].as_ref().unwrap().views, 1, "the redirect's pin holds the pool");
            false
        },
        |_| freed += 1,
    );
    assert!(!ok);
    assert_eq!(freed, 1);
    let s = state.lock().unwrap();
    assert!(s.kept.is_empty());
    assert!(s.pools[0].is_none());
}

#[test]
fn a_title_unmap_under_a_redirect_breaks_it_but_frees_nothing_until_restore() {
    let state = heap_state(HEAP, 8 * MIB);
    let mut freed = 0;
    assert!(map_gpu_only_keep_cpu_with(&state, 7, 0, 10 * MIB, HEAP, || true, |_| freed += 1));
    {
        let mut s = state.lock().unwrap();
        let _ = forget(&mut s, HEAP + 12 * MIB, K64);
        assert!(!s.kept[&HEAP].broken);
        let (_, dead) = forget(&mut s, HEAP + 2 * MIB, MIB);
        assert!(dead.is_empty());
        assert!(s.kept[&HEAP].broken);
        let (_, dead) = forget(&mut s, HEAP, 16 * MIB);
        assert!(dead.is_empty());
        s.pools[0].as_mut().unwrap().dead = true;
        assert_eq!(s.pools[0].as_ref().unwrap().views, 1);
    }
    assert!(restore_gpu_identity_with(&state, HEAP, 10 * MIB, || true, |_| freed += 1));
    assert_eq!(freed, 1);
    let s = state.lock().unwrap();
    assert!(s.pools[0].is_none());
    assert_eq!(s.pools[1].as_ref().unwrap().views, 0);
}

/// The pager's shape: each pool shown at window A for the CPU and window B for the card.
const A: usize = 0x1_8040_0000;
const B: usize = A + 0x6_0000_0000;

/// Pools of one 2 MiB page each, not asking for the card, pool `i` at `A + i * GRAIN` and `B + i * GRAIN`;
/// `card[i]` is where its page is now.
fn pager(card: &[bool], kept: Vec<(usize, usize)>) -> Snapshot {
    let pools = card
        .iter()
        .enumerate()
        .map(|(i, &c)| Some((false, GRAIN, binds::Name::Pool(0x10_0000_0000 + i as u64 * GRAIN), pages_of(GRAIN, c), Origin::TitlePages)))
        .collect();
    let mut views = ViewMap::new();
    for window in [A, B] {
        for i in 0..card.len() {
            views.insert(window + i * GRAIN as usize, (GRAIN as usize, i as u32, 0));
        }
    }
    Snapshot { pools, views, kept, owned: Vec::new() }
}

/// Marks keeping each pool's whole B view on the card, as an in-place texture over it does.
fn on_card(pools: usize) -> Vec<(usize, usize, Keep)> {
    (0..pools).map(|i| (B + i * GRAIN as usize, GRAIN as usize, Keep::Card)).collect()
}

fn ids(picks: &[Pick]) -> Vec<u32> {
    let mut ids: Vec<u32> = picks.iter().map(|p| p.id).collect();
    ids.sort_unstable();
    ids
}

#[test]
fn a_keep_cpu_redirect_leaves_what_the_pool_asked_for_and_refuses_or_sends_back_the_rest() {
    let free = 8 * GIB;
    // One pool of one page shown at A and B: whether it asked for the card, whether its page is
    // there, what a redirect covers, whether the pass is urgent. A pool that asked for the
    // card gets no marks (its page is wanted for being shown and used just now, tick 1 against
    // its last use at 0); one that did not is marked to stay on the card over B.
    let whole = Some((B, GRAIN as usize));
    let cases = [
        ("asked for the card, on it, redirected", true, true, whole, false, [&[][..], &[], &[], &[]]),
        ("used just now, in RAM, no redirect", true, false, None, false, [&[0][..], &[], &[], &[]]),
        ("used just now, in RAM, redirected", true, false, whole, false, [&[][..], &[0], &[], &[]]),
        ("marked, in RAM, no redirect", false, false, None, false, [&[0][..], &[], &[], &[]]),
        ("marked, in RAM, redirected", false, false, whole, false, [&[][..], &[0], &[], &[]]),
        ("marked, in RAM, 64 KiB of it redirected", false, false, Some((B + GRAIN as usize - K64, K64)), false, [&[][..], &[0], &[], &[]]),
        ("marked, on the card, no redirect", false, true, None, false, [&[][..], &[], &[], &[]]),
        ("promoted, redirected", false, true, whole, false, [&[][..], &[], &[0], &[]]),
        ("promoted, redirected, urgent", false, true, whole, true, [&[][..], &[], &[0], &[]]),
    ];
    for (name, want_card, card, redirect, urgent, [up, refused, kept_down, down]) in cases {
        let mut snapshot = pager(&[card], redirect.into_iter().collect());
        snapshot.pools[0].as_mut().unwrap().0 = want_card;
        let marks = if want_card { Vec::new() } else { on_card(1) };
        let picked = pick_moves(&snapshot, &marks, 1, free, GIB, 0, urgent, i64::MAX);
        assert_eq!(ids(&picked.up), up, "{name}: up");
        assert_eq!(ids(&picked.refused), refused, "{name}: refused");
        assert_eq!(ids(&picked.kept_down), kept_down, "{name}: back to RAM for the redirect");
        assert_eq!(ids(&picked.down), down, "{name}: down");
    }
}

/// Pools of one page each that asked for the card, as the title's committed buffers do, with no view and no mark.
fn committed(card: &[bool]) -> Snapshot {
    let pools = card
        .iter()
        .enumerate()
        .map(|(i, &c)| Some((true, GRAIN, binds::Name::Pool(0x10_0000_0000 + i as u64 * GRAIN), pages_of(GRAIN, c), Origin::TitleCommitted)))
        .collect();
    Snapshot { pools, views: ViewMap::new(), kept: Vec::new(), owned: Vec::new() }
}

#[test]
fn a_page_sent_to_ram_in_a_shortage_goes_home_when_the_card_has_room() {
    // Long after its last noted use, with room past the reserve: it goes back.
    let roomy = pick_moves(&committed(&[false, true]), &[], 10_000, 8 * GIB, GIB, 0, false, i64::MAX);
    assert_eq!(ids(&roomy.up), [0]);
    assert!(roomy.down.is_empty());

    // The card still short: it waits, and so does a page when the room is another process's dip.
    let short = pick_moves(&committed(&[false, true]), &[], 10_000, GIB + RESIDENCY_STEP - 1, GIB, 0, false, i64::MAX);
    assert!(short.up.is_empty() && short.down.is_empty());
    let held = pick_moves(&committed(&[false, true]), &[], 10_000, 2 * GIB, GIB, GIB, false, i64::MAX);
    assert!(held.up.is_empty() && held.down.is_empty());
}

#[test]
fn a_pass_moves_at_most_a_step_home_or_back_to_ram() {
    let pools = (RESIDENCY_STEP / GRAIN) as usize + 3;
    let home = pick_moves(&committed(&vec![false; pools]), &[], 10_000, 8 * GIB, GIB, 0, false, i64::MAX);
    assert_eq!(home.up.len() as u64 * GRAIN, RESIDENCY_STEP);

    let snapshot = pager(&vec![true; pools], vec![(B, pools * GRAIN as usize)]);
    let back = pick_moves(&snapshot, &on_card(pools), 1, 8 * GIB, GIB, 0, false, i64::MAX);
    assert_eq!(ids(&back.kept_down), (0..(RESIDENCY_STEP / GRAIN) as u32).collect::<Vec<_>>());
}

#[test]
fn cold_returns_and_promotions_keep_making_progress_across_passes() {
    // A short final page can leave less than a whole cold page in the return budget.
    for (active_mib, marked, idle, cold, free_mib) in [
        (0usize, false, 96, 32, 128),
        (34, true, 1, 18, 64),
        (34, false, 1, 18, 64),
        (64, true, 1, 33, 64),
        (98, false, 1, 50, 64),
        (33, true, 1, 32, 66),
    ] {
        let active = (active_mib * MIB).div_ceil(GRAIN as usize);
        let mut snapshot = pager(&vec![false; active], vec![]);
        for pool in snapshot.pools.iter_mut().flatten() {
            pool.0 = true;
            pool.3[0].last = 10_000;
        }
        let tail = active_mib * MIB % GRAIN as usize;
        if tail != 0 {
            snapshot.pools[active - 1].as_mut().unwrap().1 = tail as u64;
            for (len, id, _) in snapshot.views.values_mut() {
                if *id as usize == active - 1 {
                    *len = tail;
                }
            }
        }
        let marks = if marked { on_card(active) } else { Vec::new() };
        snapshot.pools.extend(committed(&vec![false; idle]).pools);
        let mut borrowed = pager(&vec![true; cold], vec![]);
        for pool in borrowed.pools.iter_mut().flatten() {
            pool.3[0].had_title_view = true;
        }
        snapshot.pools.extend(borrowed.pools);
        let mut free = GIB + free_mib * MIB as u64;
        for tick in 10_000..10_004 {
            let picked = pick_moves_with_available(&snapshot, &marks, tick, free, GIB, 0, false, i64::MAX, || 8 * GIB as usize);
            let moved: u64 = picked.up.iter().chain(&picked.kept_down).chain(&picked.down).map(|p| p.bytes).sum();
            assert!(moved <= RESIDENCY_STEP);
            if tick == 10_000 && active > 0 {
                assert!(!picked.up.is_empty() && picked.up.iter().all(|p| (p.id as usize) < active));
            }
            for p in picked.up {
                snapshot.pools[p.id as usize].as_mut().unwrap().3[0].card = true;
                free -= p.bytes;
            }
            for p in picked.kept_down.into_iter().chain(picked.down) {
                snapshot.pools[p.id as usize].as_mut().unwrap().3[0].card = false;
                free += p.bytes;
            }
            if snapshot.pools[active + idle..].iter().flatten().any(|pool| pool.3[0].card) {
                assert!(free >= GIB + RESIDENCY_STEP, "cold pages stranded after tick {tick}");
            }
        }
        for (want_card, _, _, pages, _) in snapshot.pools.iter().flatten() {
            assert_eq!(pages[0].card, *want_card, "active_mib={active_mib}, marked={marked}");
        }
    }
}

#[test]
fn a_full_step_of_cold_pages_leaves_room_for_an_active_texture() {
    let count = (RESIDENCY_STEP / GRAIN) as usize;
    let mut card = vec![true; count + 1];
    card[count] = false;
    let mut snapshot = pager(&card, vec![]);
    for pool in snapshot.pools.iter_mut().flatten() {
        pool.3[0].had_title_view = true;
    }
    let marks = [(B + count * GRAIN as usize, GRAIN as usize, Keep::Card)];

    let minimum = (GIB + RESIDENCY_STEP) as usize;
    let cases = [
        (minimum, i64::MAX, count - 1),
        (minimum, (RESIDENCY_STEP + GRAIN) as i64, 1),
        (minimum - 1, i64::MAX, 0),
    ];
    for (available, room, returns) in cases {
        let picked = pick_moves_with_available(&snapshot, &marks, 10_000, 8 * GIB, GIB, 0, false, room, || available);

        assert_eq!(ids(&picked.up), [count as u32]);
        assert_eq!(picked.kept_down.len(), returns);
    }
}

#[test]
fn a_pool_without_a_redirect_is_still_promoted_beside_one_with_it() {
    // Pool 0's B redirected, pool 1's not; both marked to stay on the card, both in RAM.
    let snapshot = pager(&[false, false], vec![(B, GRAIN as usize)]);
    let picked = pick_moves(&snapshot, &on_card(2), 1, 8 * GIB, GIB, 0, false, i64::MAX);
    assert_eq!(ids(&picked.up), [1]);
    assert_eq!(ids(&picked.refused), [0]);

    // Both on the card: only the redirected one goes back.
    let snapshot = pager(&[true, true], vec![(B, GRAIN as usize)]);
    let picked = pick_moves(&snapshot, &on_card(2), 1, 8 * GIB, GIB, 0, false, i64::MAX);
    assert_eq!(ids(&picked.kept_down), [0]);
    assert!(picked.down.is_empty() && picked.up.is_empty());
}

#[test]
fn pages_in_an_owners_range_are_never_moved_to_the_card_and_come_back_when_they_were() {
    let free = 8 * GIB;
    // Pools 0 and 1 in the owner's windows (A and B, as the pager gives them), pool 2 shown
    // only beyond them; all three marked to stay on the card, as card reads of chunks in RAM
    // blocks mark them.
    let owned = |card: &[bool]| {
        let mut s = pager(card, Vec::new());
        s.views = s.views.into_iter().map(|(at, view)| (if view.1 == 2 { at + 0x10_0000_0000 } else { at }, view)).collect();
        s.owned = vec![(A, 2 * GRAIN as usize), (B, 2 * GRAIN as usize)];
        s
    };
    let marks: Vec<(usize, usize, Keep)> =
        on_card(2).into_iter().chain([(B + 0x10_0000_0000 + 2 * GRAIN as usize, GRAIN as usize, Keep::Card)]).collect();

    // In RAM: the owner's two are left there, the third moves as before.
    let picked = pick_moves(&owned(&[false, false, false]), &marks, 1, free, GIB, 0, false, i64::MAX);
    assert_eq!(ids(&picked.up), [2]);
    assert_eq!(ids(&picked.refused), [0, 1]);

    // Marks over window A alone (the CPU's view) are refused the same.
    let at_a: Vec<(usize, usize, Keep)> = (0..2).map(|i| (A + i * GRAIN as usize, GRAIN as usize, Keep::Card)).collect();
    let picked = pick_moves(&owned(&[false, false, false]), &at_a, 1, free, GIB, 0, false, i64::MAX);
    assert!(picked.up.is_empty());
    assert_eq!(ids(&picked.refused), [0, 1]);

    // Already on the card (residency put them there): the owner's go back, the third stays.
    let picked = pick_moves(&owned(&[true, true, true]), &marks, 1, free, GIB, 0, false, i64::MAX);
    assert_eq!(ids(&picked.kept_down), [0, 1]);
    assert!(picked.down.is_empty() && picked.up.is_empty());
}

#[test]
fn an_arena_a_page_short_of_the_space_holds_the_title_below_the_heaps_window() {
    let memory = crate::vk::host::TitleMemory::Rebased { base: 0xe0_0000_0000, size: SPACE.1 as u64 - K64 as u64 };
    assert!(holds_title(memory, HOST_WINDOW.floor));
    assert!(!holds_title(memory, SPACE.1));
}

#[test]
fn all_marked_checks_single_and_multi_word_spans_across_word_boundaries() {
    // 6 words = 384 pages (64 KiB each), covering single-word edges and 2..4-word spans.
    let map: Vec<AtomicU64> = (0..6).map(|_| AtomicU64::new(0)).collect();
    let set_range = |first_page: usize, count: usize, on: bool| {
        mark(&map, first_page * K64, count * K64, on);
    };

    // Single-word edge cases: bit 0, bit 63, full 64-page word, and unaligned byte range.
    for &(first_page, count) in &[(0, 1), (63, 1), (0, 64), (17, 19)] {
        for word in &map {
            word.store(0, Ordering::Relaxed);
        }
        assert!(!all_marked(&map, first_page * K64, count * K64));
        set_range(first_page, count, true);
        assert!(all_marked(&map, first_page * K64, count * K64));
        assert!(all_marked(&map, first_page * K64 + 123, count * K64 - 200.min(count * K64 - 1)));
        // Missing one bit inside the range fails.
        set_range(first_page + count / 2, 1, false);
        assert!(!all_marked(&map, first_page * K64, count * K64));
    }

    // Multi-word spans: 2-word straddle, 3-word (full middle word), and 4-word unaligned span.
    for &(first_page, count) in &[
        (60, 10),   // words 0..=1
        (62, 70),   // words 0..=2 (full middle word 1)
        (15, 200),  // words 0..=3 (full middle words 1 and 2)
        (64, 128),  // exact word boundaries: words 1..=2
    ] {
        for word in &map {
            word.store(0, Ordering::Relaxed);
        }
        set_range(first_page, count, true);
        assert!(all_marked(&map, first_page * K64, count * K64), "all set for {first_page}+{count}");
        // Unset bits outside the span do not affect the result.
        if first_page > 0 {
            assert!(!all_marked(&map, (first_page - 1) * K64, (count + 1) * K64));
        }
        assert!(!all_marked(&map, first_page * K64, (count + 1) * K64));

        // Clearing a single bit in the first, middle, or last word must return false.
        for &drop_page in &[first_page, first_page + count / 2, first_page + count - 1] {
            set_range(drop_page, 1, false);
            assert!(
                !all_marked(&map, first_page * K64, count * K64),
                "missing page {drop_page} in {first_page}+{count}"
            );
            set_range(drop_page, 1, true);
        }
        assert!(all_marked(&map, first_page * K64, count * K64));
    }

    // Zero-length checks the single page containing `at` (via `len.max(1)`).
    for word in &map {
        word.store(0, Ordering::Relaxed);
    }
    assert!(!all_marked(&map, 64 * K64 + 7, 0));
    set_range(64, 1, true);
    assert!(all_marked(&map, 64 * K64 + 7, 0));
}
