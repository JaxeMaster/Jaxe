//! Exercise engine entries with deterministic CPU fixtures. Indirect calls
//! land on typed mock list methods which copy the arguments immediately.
use super::*;
use std::cell::{Cell, RefCell};

thread_local! {
    pub(super) static IMAGE:Cell<usize>=const {Cell::new(0)};
    static LIST:Cell<usize>=const {Cell::new(0)};
    static TLS:Cell<usize>=const {Cell::new(0)};
    static CALLS:RefCell<Vec<Vec<u64>>>=const {RefCell::new(Vec::new())};
}
pub(super) fn image_context() -> Context {
    Context(IMAGE.get())
}
pub(super) fn tls() -> Context {
    Context(TLS.get())
}
pub(super) fn log(row: &[u64]) {
    CALLS.with_borrow_mut(|calls| calls.push(row.to_vec()));
}
pub(super) fn take() -> Vec<Vec<u64>> {
    CALLS.take()
}
pub(super) fn region(storage: &mut [u64]) -> Context {
    Context(storage.as_mut_ptr() as usize)
}

extern "system" fn acquire<const ASYNC: bool>(block: usize) {
    log(&[1, ASYNC as u64]);
    Context(block).set(abi::LIST, LIST.get());
}
extern "system" fn barriers(_: usize, n: u32, p: usize) {
    log(&[2, n.into(), Context(p).get(0)]);
}
extern "system" fn buffer(_: usize, dst: usize, at: u64, src: usize, start: u64, bytes: u64) {
    log(&[3, dst as u64, at, src as u64, start, bytes]);
}
extern "system" fn query<const START: bool>(_: usize, heap: usize, ty: u32, id: u32) {
    log(&[4, START as u64, heap as u64, ty.into(), id.into()]);
}
extern "system" fn resolve(
    _: usize,
    heap: usize,
    ty: u32,
    first: u32,
    n: u32,
    dst: usize,
    at: u64,
) {
    log(&[
        5,
        heap as u64,
        ty.into(),
        first.into(),
        n.into(),
        dst as u64,
        at,
    ]);
}
extern "system" fn index(_: usize, id: u32, _: usize) -> u32 {
    id + 30
}
extern "system" fn close(_: usize, _: usize, id: u32) {
    log(&[6, id.into()]);
}
extern "system" fn timestamp(_: usize, at: u64, value: u64, flush: u32, flags: u32) {
    log(&[7, at, value, flush.into(), flags.into()]);
}
extern "system" fn whole(_: usize, d: usize, s: usize, f: u32) {
    log(&[8, d as u64, s as u64, f.into()]);
}
extern "system" fn color(_: usize, view: u64, values: *const [f32; 4], _: u32, _: usize) {
    log(&[9, view, Context(values as usize).get(0)]);
}
extern "system" fn finish(_: u32, _: u32, _: usize, _: *mut u16, usage: u16) {
    log(&[10, usage.into()]);
}
extern "system" fn end(_: usize, _: usize, _: *mut u16, usage: u16) {
    log(&[11, usage.into()]);
}
extern "system" fn depth(_: usize, view: u64, flags: u32, z: f32, s: u8, _: u32, _: usize) {
    log(&[12, view, flags.into(), z.to_bits().into(), s.into()]);
}
extern "system" fn prepare(_: usize, _: u8, _: usize, _: *mut u16, usage: u16) {
    log(&[13, usage.into()]);
}
extern "system" fn cache_action(_: usize, a: u32, b: u32, c: u64, d: u64) {
    log(&[14, a.into(), b.into(), c, d]);
}
extern "system" fn allocate<const ASYNC: bool>(a: usize, b: u32, c: u32) -> usize {
    log(&[15, ASYNC as u64, a as u64, b as u64, c as u64]);
    if IMAGE.get() != 0 && !ASYNC {
        image_context().get::<usize>(0x75df1b8) + 128
    } else {
        33
    }
}
extern "system" fn transition(_: usize) {
    log(&[16, tls().get(0x12a8)]);
}
extern "system" fn awaited(q: usize, value: u64, _: *mut usize, mode: u32) -> u64 {
    log(&[17, q as u64, value, mode.into()]);
    42
}

// Stand in for the two unmodified engine flush entries in a work-only run.
// Send their groups to the actual fixture list so the worker must consume them.
extern "system" fn original_flush<const ASYNC: bool>(base: usize) {
    log(&[29, ASYNC as u64]);
    let list = List(LIST.get());
    let count = Context(base).get::<u32>(0x1b1a0);
    invoke!(list.slot(146), (usize, u32, usize) -> (), list.0, count, base + 0xa0);
    Context(base).set(0x1b1a0, [0u64; 3]);
}

pub(super) fn helper(rva: usize) -> usize {
    let entry = match rva {
        abi::FLUSH_BARRIERS => original_flush::<false> as *const (),
        abi::FLUSH_ASYNC => original_flush::<true> as *const (),
        abi::ACQUIRE_GRAPHICS => acquire::<false> as *const (),
        abi::ACQUIRE_ASYNC => acquire::<true> as *const (),
        0x4f550c0 | 0x55acd50 => index as *const (),
        0x1f77e50 | 0x4f3db50 => close as *const (),
        0x4da9b00 => finish as *const (),
        0x4dbe2f0 => end as *const (),
        0x4dbce00 => prepare as *const (),
        0x4d9f3e0 => allocate::<false> as *const (),
        0x4e32420 => allocate::<true> as *const (),
        0x4e3b090 | 0x4e9e100 => transition as *const (),
        0x4fb0ad0 => awaited as *const (),
        0x4da9f50 => done_upload as *const (),
        0x44b6a0 => frame_done as *const (),
        0x10a330 => return 123,
        _ => panic!("unexpected helper {rva:x}"),
    };
    entry as usize
}

pub(super) fn fixture(f: impl FnOnce(Context)) {
    let mut table = [0usize; 160];
    table[15] = buffer as *const () as usize;
    table[26] = uav as *const () as usize;
    table[28] = query::<true> as *const () as usize;
    table[29] = query::<false> as *const () as usize;
    table[30] = resolve as *const () as usize;
    table[51] = depth as *const () as usize;
    table[52] = color as *const () as usize;
    table[72] = timestamp as *const () as usize;
    table[85] = texture as *const () as usize;
    table[86] = whole as *const () as usize;
    table[131] = cache_action as *const () as usize;
    table[146] = barriers as *const () as usize;
    let list = table.as_ptr();
    LIST.set(std::ptr::addr_of!(list) as usize);
    let mut storage = vec![0u64; 0x48000 / 8];
    f(region(&mut storage));
    LIST.set(0);
    assert!(take().is_empty());
}

#[test]
fn command_groups_install_disjoint_families_and_cover_the_original_table() {
    fn installed(group: Group) -> [usize; 32] {
        let mut routes = [0; 32];
        let mut recycled = 0;
        let count = group.apply(
            |site, at, signature, handler| {
                assert!(ENTRIES.contains(&(site, at, signature)));
                assert_eq!(routes[site as usize], 0);
                routes[site as usize] = handler;
                Ok(())
            },
            |release| recycled = release,
        ).unwrap();
        assert_eq!(count, routes.iter().filter(|&&p| p != 0).count());
        assert_eq!(recycled != 0, matches!(group, Group::All | Group::Transfers | Group::Publication));
        if recycled != 0 {
            assert_eq!(recycled, return_view as *const () as usize);
        }
        routes
    }
    assert!(Group::parse(Some("typo")).is_err());
    assert!(Group::parse(Some("")).is_err());
    let all = installed(Group::parse(None).unwrap());
    assert_eq!(all, installed(Group::parse(Some("all")).unwrap()));
    let transfers = installed(Group::parse(Some("transfers")).unwrap());
    let work = installed(Group::parse(Some("work")).unwrap());
    for (site, _, _) in ENTRIES {
        let i = site as usize;
        assert_eq!(all[i], address(site));
        let pair = if [0, 5, 10, 11, 12, 13, 14, 15, 17, 18, 23, 24].contains(&i) {
            (all[i], 0)
        } else {
            (0, all[i])
        };
        assert_eq!((transfers[i], work[i]), pair, "{site:?}");
    }
}

#[test]
fn transfer_subgroups_route_each_entry_once_and_keep_shared_sites_with_publication() {
    fn targets(name: &str) -> ([usize; 32], usize) {
        let group = Group::parse(Some(name)).unwrap();
        let mut routes = [0; 32];
        let mut release = 0;
        group
            .apply(
                |site, _, _, handler| {
                    assert_eq!(routes[site as usize], 0);
                    routes[site as usize] = handler;
                    Ok(())
                },
                |handler| release = handler,
            )
            .unwrap();
        assert_eq!(group.shared(), release != 0);
        (routes, release)
    }
    let (parent, shared) = targets("transfers");
    let (copies, copy_release) = targets("copies");
    let (publication, publish_release) = targets("publication");
    assert_ne!(shared, 0);
    assert_eq!((copy_release, publish_release), (0, shared));
    for (i, &handler) in parent.iter().enumerate() {
        let expected = match i {
            0 | 5 | 10..=15 | 17 | 18 => (handler, 0),
            23 | 24 => (0, handler),
            _ => (0, 0),
        };
        assert_eq!((copies[i], publication[i]), expected, "site {i}");
        assert_eq!(copies[i] | publication[i], handler);
    }
}

#[test]
fn command_install_failure_never_changes_the_view_return_target() {
    for group in [Group::All, Group::Transfers, Group::Copies, Group::Publication, Group::Work] {
        let result = group.apply(
            |_, _, _, _| anyhow::bail!("fixture failure"),
            |_| panic!("unexpected view return override"),
        );
        assert!(result.is_err());
    }
}

#[test]
fn automatic_commands_require_both_integrations_and_matching_entries() {
    assert_eq!(preflight(true, true, || true).unwrap(), Some(Group::All));
    assert_eq!(preflight(true, false, || unreachable!()).unwrap(), None);
    assert_eq!(preflight(true, true, || false).unwrap(), None);
    assert!(preflight(false, false, || unreachable!()).is_err());
    assert!(preflight(false, true, || false).is_err());
}

#[test]
fn command_table_rejects_each_mismatch_before_installation() {
    use std::collections::BTreeSet;
    assert!(!valid(0xa943ac7, |_, _| true));
    assert!(valid(0xa943ac8, |_, _| true));
    let mut offsets: BTreeSet<_> = abi::SITES.iter().map(|x| x.0).collect();
    let mut numbers = BTreeSet::from([1, 16, 19, 20]);
    for (site, at, _) in ENTRIES {
        assert!(numbers.insert(site as usize));
        assert!(offsets.insert(at));
        assert!(!valid(usize::MAX, |a, _| a != at));
    }
    assert_eq!(numbers, BTreeSet::from_iter(0..32));
}

#[test]
fn acquire_only_for_pending_groups_and_clear_all_three_words() {
    fixture(|ctx| {
        for asynchronous in [false, true] {
            let at = ctx.0
                + if asynchronous {
                    abi::ASYNC_BLOCK
                } else {
                    abi::GRAPHICS_BLOCK
                };
            let block = Context(at);
            let flush = if asynchronous {
                flush_async
            } else {
                flush_graphics
            };
            flush(at);
            assert!(take().is_empty());
            block.set(0xa0, 17u64);
            block.set(0x1b1a0, [2u64, 13, 14]);
            flush(at);
            assert_eq!(take(), [vec![1, asynchronous as u64], vec![2, 2, 17]]);
            assert_eq!(block.get::<[u64; 3]>(0x1b1a0), [0; 3]);
            assert_eq!(block.get::<u64>(0xa0), 17);
            flush(at);
        }
    });
}

#[test]
fn pending_groups_precede_buffer_copy_and_offsets_use_each_allocation() {
    fixture(|ctx| {
        let block = Block::graphics(ctx.0).base;
        block.set(0x1b1a0, 1u32);
        let (src, dst) = (Context(ctx.0 + 128), Context(ctx.0 + 256));
        let (a, b) = (Context(ctx.0 + 512), Context(ctx.0 + 640));
        for (request, resource, offset, id, len) in
            [(src, a, 4u64, 10usize, 16u32), (dst, b, 12, 11, 30)]
        {
            request.set(8, resource.0);
            request.set(16, offset);
            resource.set(8, len);
            resource.set(12, 2u16);
            resource.set(16, 0x2040u16);
            resource.set(20, 7u32);
            resource.set(32, id);
        }
        src.set(24, u64::MAX);
        transfers::copy(block.0, dst.0, src.0);
        assert_eq!(
            take(),
            [vec![1, 0], vec![2, 1, 0], vec![3, 11, 19, 10, 11, 28]]
        );
        a.set(16, 0u16);
        src.set(24, 9u64);
        transfers::copy(block.0, dst.0, src.0);
        transfers::in_place(ctx.0, dst.0);
        assert_eq!(take(), [vec![3, 11, 19, 10, 4, 9], vec![8, 11, 11, 16]]);
        // A wide source stays wide when computing the remaining byte count.
        a.set(8, 1u32 << 31);
        src.set(24, u64::MAX);
        transfers::copy(block.0, dst.0, src.0);
        assert_eq!(take(), [vec![3, 11, 19, 10, 4, 48]]);
    });
}

#[test]
fn query_ranges_preserve_gaps_and_clocks_never_begin_or_resolve() {
    fixture(|ctx| {
        let q = Context(ctx.0 + 128);
        let flags = [1u8, 1, 0, 0, 1, 0, 1, 1, 0];
        q.set(8, 9u32);
        q.set(0x48, flags.as_ptr() as usize);
        q.set(0x58, 100usize);
        q.set(0x60, 90usize);
        q.set(0x68, 3u32);
        queries::resolve(ctx.0, q.0);
        assert_eq!(
            take(),
            [
                vec![1, 0],
                vec![5, 100, 3, 0, 2, 90, 0],
                vec![5, 100, 3, 4, 1, 90, 32],
                vec![5, 100, 3, 6, 2, 90, 48]
            ]
        );
        queries::begin(ctx.0, q.0, 5);
        queries::end(ctx.0, q.0, 5);
        assert_eq!(
            take(),
            [vec![4, 1, 100, 3, 35], vec![4, 0, 100, 3, 35], vec![6, 5]]
        );
        q.set(0x3a, 2u8);
        queries::begin(ctx.0, q.0, 3);
        queries::end(ctx.0, q.0, 3);
        queries::resolve(ctx.0, q.0);
        assert_eq!(take(), [vec![7, 124, 0, 0, 1], vec![6, 3]]);
    });
}

#[test]
fn repeated_rate_state_stays_in_context_and_cache_sync_uses_the_same_list() {
    fixture(|ctx| {
        rate_image(ctx.0, 1);
        rate_image(ctx.0, 1);
        rate_pattern(ctx.0, 42);
        assert_eq!(ctx.get::<usize>(0x47a28), 1);
        assert_eq!(ctx.get::<u32>(0x47a30), 42);
        cache(ctx.0);
        assert_eq!(
            take(),
            [vec![1, 0], vec![14, 0xc280, 0x20000, 0, 0xffff_ffff_ff00]]
        );
        ctx.set(8, 44usize);
        assert_eq!(allocate_graphics(ctx.0, 45, 46), 33);
        assert_eq!(allocate_async(ctx.0, 45, 46), 33);
        assert_eq!(wait(11, 0xfe00_0000_0000_0012, 4), 42);
        assert_eq!(
            take(),
            [
                vec![15, 0, 44, 45, 46],
                vec![15, 1, 44, 45, 46],
                vec![17, 11, 18, 4]
            ]
        );
    });
}

#[test]
fn returned_slot_is_relinked_after_contention_and_tag_rollover() {
    let head = AtomicU64::new(0xffff_fffe_0000_0011);
    let mut links = Vec::new();
    push(&head, 5, |old| {
        links.push(old);
        if links.len() == 1 {
            head.store(0xffff_ffff_0000_0033, Ordering::Release);
        }
    });
    assert_eq!(links, [17, 51]);
    assert_eq!(head.load(Ordering::Acquire), 5);
}

#[test]
fn active_chains_restart_and_close_on_remapped_indices() {
    fixture(|ctx| {
        let mut storage = vec![0u64; 0x75e8000 / 8];
        let img = region(&mut storage);
        IMAGE.set(img.0);
        let q = Context(ctx.0 + 128);
        let chain = Context(ctx.0 + 256);
        let mut ids = [45u32, 33];
        let next = [1u32, u32::MAX];
        let mut old = [0u32; 4];
        img.set(0x75e7c60, q.0);
        img.set(0x75e7d60, chain.0);
        chain.set(8, ids.as_mut_ptr() as usize);
        chain.set(16, next.as_ptr() as usize);
        chain.set(24, old.as_mut_ptr() as usize);
        chain.set(0x30, 2u32);
        q.set(0x58, 9usize);
        q.set(0x68, 10u32);
        queries::start(ctx.0);
        queries::stop(ctx.0);
        assert_eq!(ids, [2, 3]);
        assert_eq!(old, [0, 0, 45, 33]);
        assert_eq!(
            take(),
            [
                vec![1, 0],
                vec![4, 1, 9, 10, 2],
                vec![4, 1, 9, 10, 3],
                vec![4, 0, 9, 10, 2],
                vec![4, 0, 9, 10, 3]
            ]
        );
        TLS.set(ctx.0);
        ctx.set(0x12a8, 0xfaceusize);
        img.set(0x75defe8, 100usize);
        let link = 0usize;
        transitions(std::ptr::addr_of!(link) as usize);
        assert_eq!(take(), [vec![16, 100], vec![16, 100]]);
        assert_eq!(ctx.get::<usize>(0x12a8), 0xface);
        TLS.set(0);
        IMAGE.set(0);
    });
}

#[test]
fn clear_filters_null_views_preserves_depth_and_finishes_after_commands() {
    fixture(|ctx| {
        let mut storage = vec![0u64; 0xa943ad0 / 8];
        let img = region(&mut storage);
        IMAGE.set(img.0);
        let v = Context(ctx.0 + 128);
        let t = Context(ctx.0 + 256);
        let meta = Context(ctx.0 + 512);
        let ptr = meta.0;
        img.set(0xa943ac0, std::ptr::addr_of!(ptr) as usize);
        img.set(0xa943ab8, 1u16);
        ctx.set(0x1268c, 2u32);
        ctx.set(0x12648, v.0);
        v.set(8, t.0);
        v.set(0x20, 77u64);
        t.set(0x12, 1u16);
        meta.set(0x80, 1u16);
        meta.set(0x84 + 96, 42u64);
        clear::targets(ctx.0, 7, 0, 0);
        assert_eq!(
            take(),
            [
                vec![1, 0],
                vec![9, 77, 42],
                vec![10, 0x10e],
                vec![11, 0x10e]
            ]
        );
        assert_eq!(ctx.get::<u8>(abi::GRAPHICS_ACTIVE), 1);
        ctx.set(0x12680, v.0);
        clear::targets(ctx.0, 0, 0, 1);
        assert!(take().is_empty());
        meta.set(0x84 + 96, 1f32);
        meta.set(0x88 + 96, 8u8);
        t.set(0x3f, 0x14u8);
        clear::targets(ctx.0, 0, 1, 1);
        assert_eq!(
            take(),
            [
                vec![13, 0x11e],
                vec![12, 77, 3, 1f32.to_bits() as u64, 8],
                vec![10, 0x10f],
                vec![11, 0x10f]
            ]
        );
        count();
        assert_eq!(img.get::<u64>(0x6891a00), 1);
        IMAGE.set(0);
    });
}

#[cfg(feature = "bench")]
#[test]
#[ignore = "isolated D3D12 worker with JAXE_NOTED_LISTS and JAXE_NATIVE_BARRIERS enabled"]
fn native_command_barriers_reach_d3d12_worker_and_drain() {
    use super::super::coverage_tests;
    use clap::Parser;

    // Run in its own process. Exercise Play's actual defaults before the
    // worker freezes its options, including explicit command opt-outs.
    let requested = std::env::var("JAXE_NATIVE_COMMANDS").ok();
    let render = std::env::var("JAXE_NATIVE_RENDER").ok();
    let full = render.as_deref().is_none_or(|v| v.trim() == "full");
    let cli = crate::Cli::try_parse_from(["jaxe", "run", "fixture", "--execute"]).unwrap();
    crate::launch_defaults(&cli.command);
    let (allocator, list) = coverage_tests::lists();
    let expected = requested.as_deref().or(full.then_some("auto"));
    assert_eq!(std::env::var("JAXE_NATIVE_COMMANDS").ok().as_deref(), expected);
    let automatic = expected.is_some_and(|v| v.trim() == "auto");
    let enabled = automatic || expected.is_some_and(|v| v.trim() == "1");
    assert_eq!(native::commands_requested(), enabled);
    let mut storage = vec![0u64; 0x48000 / 8];
    let ctx = region(&mut storage);
    LIST.set(list as usize);
    let mut routes = [0; 32];
    let mut release_target = 0;
    if enabled {
        let group = preflight(automatic, true, || true).unwrap().unwrap();
        group.apply(
            |site, _, _, handler| {
                routes[site as usize] = handler;
                Ok(())
            },
            |release| release_target = release,
        ).unwrap();
        INSTALLED.set(group).unwrap();
    }
    let choice = if automatic {
        "all".into()
    } else {
        std::env::var("JAXE_NATIVE_COMMAND_GROUP").unwrap_or_else(|_| "all".into())
    };
    let copies = enabled && matches!(choice.as_str(), "all" | "transfers" | "copies");
    let publication = enabled && matches!(choice.as_str(), "all" | "transfers" | "publication");
    let work = enabled && matches!(choice.as_str(), "all" | "work");
    assert_eq!(shared_active(), publication);
    assert_eq!(release_target != 0, publication);
    let frame_entry = routes[Site::Frame as usize];
    let flags_entry = routes[Site::InstanceFlags as usize];
    assert_eq!(frame_entry != 0, publication);
    assert_eq!(flags_entry != 0, work);
    if publication {
        let mut globals = vec![0u64; 0x77ae400 / 8];
        let img = region(&mut globals);
        IMAGE.set(img.0);
        let hooks = jaxe_game::hooks::hooks(abi::BUILD).unwrap();
        let heaps = &hooks.heap_events.as_ref().unwrap().frame_heaps;
        // Distinct bottom and top cursors expose reading a neighboring cursor.
        for (i, &heap) in heaps.written_back.iter().enumerate() {
            img.set(heaps.base + heap * 8, 0x1000usize * (i + 1));
            img.set(heaps.state + heap * 8, 0x0000_0f00_0000_0010u64 + 0x10 * i as u64);
        }
        img.set(heaps.gpupool, 0x4000usize);
        img.set(heaps.gpupool_size, 0x1_0000_0040usize);
        // SAFETY: the installed frame entry takes no arguments.
        let entry: extern "system" fn() -> u8 = unsafe { std::mem::transmute(frame_entry) };
        assert_eq!(entry(), 1);
        assert_eq!(
            take(),
            [
                vec![28, 0x1000, 0x10],
                vec![28, 0x2000, 0x20],
                vec![28, 0x3000, 0x30],
                vec![28, 0x4000, 0x1_0000_0040],
                vec![27],
            ]
        );
        IMAGE.set(0);
    }
    if work {
        // SAFETY: the installed instance flags entry maps one byte to another.
        let flags: extern "system" fn(u8) -> u8 = unsafe { std::mem::transmute(flags_entry) };
        assert_eq!(flags(6), 9);
    }
    let start = native::recorded_buffer_scopes();
    let mut desc = [0x80_0000_0080u64, 0x10_0000_0010, 0, 0, u64::MAX];
    for (site, offset) in [
        (Site::FlushGraphics, abi::GRAPHICS_BLOCK),
        (Site::FlushAsync, abi::ASYNC_BLOCK),
    ] {
        let block = Context(ctx.0 + offset);
        block.set(0xa0, [0x1_0000_0002u64, desc.as_ptr() as u64]);
        block.set(0x1b1a0, 1u32);
        assert_eq!(routes[site as usize] != 0, copies);
        if copies {
            // SAFETY: both checked entries take one live block pointer.
            let entry: extern "system" fn(usize) = unsafe { std::mem::transmute(routes[site as usize]) };
            entry(block.0);
            assert_eq!(block.get::<u32>(0x1b1a0), 0);
        } else if work {
            Block::new(block.0, site == Site::FlushAsync).flush_for_work();
            assert_eq!(block.get::<u32>(0x1b1a0), 0);
        } else {
            // Equivalent header and record at the existing list entry.
            let target = List(list as usize);
            invoke!(target.slot(146),(usize,u32,usize)->(),target.0,1,block.0+0xa0);
            assert_eq!(block.get::<u32>(0x1b1a0), 1);
        }
        block.set(0xa0, [0u64; 2]);
    }
    // A masked draw still owns the preceding barriers. The test image has
    // no patched entry to forward a trip back through the title.
    let graphics = Context(ctx.0 + abi::GRAPHICS_BLOCK);
    graphics.set(abi::LIST, list as usize);
    graphics.set(0xa0, [0x1_0000_0002u64, desc.as_ptr() as u64]);
    graphics.set(0x1b1a0, 1u32);
    ctx.set(abi::GRAPHICS_PROGRAM, 0usize);
    let queued = native::queued();
    super::super::vertices(ctx.0, 3, 1, 0);
    assert_eq!(native::queued(), queued);
    assert_eq!(graphics.get::<u32>(0x1b1a0), u32::from(!copies));
    graphics.set(0xa0, [0u64; 2]);
    if copies {
        let asynchronous = Context(ctx.0 + abi::ASYNC_BLOCK);
        asynchronous.set(0xa0, [0x1_0000_0002u64, desc.as_ptr() as u64]);
        asynchronous.set(0x1b1a0, 1u32);
        flush_before_draw(ctx, Context(0), true);
        assert_eq!(asynchronous.get::<u32>(0x1b1a0), 0);
        asynchronous.set(0xa0, [0u64; 2]);
    }
    desc.fill(0);
    assert_eq!(
        take(),
        if copies {
            vec![vec![1, 0], vec![1, 1]]
        } else if work {
            vec![vec![29, 0], vec![29, 1]]
        } else {
            vec![]
        }
    );
    for object in [list, allocator] {
        // SAFETY: the allocator and list have the IUnknown prefix.
        let release: extern "system" fn(*const ()) -> u32 =
            unsafe { std::mem::transmute(List(object as usize).slot(2)) };
        assert_eq!(release(object.cast()), 0);
    }
    assert_eq!(native::recorded_buffer_scopes() - start, if copies { 4 } else { 2 });
}

extern "system" fn uav(_: usize, count: u32, at: *const u64) -> u32 {
    log(&[23, count.into(), Context(at as usize).get(0)]);
    0
}

extern "system" fn texture(
    _: usize,
    to: usize,
    x: u32,
    y: u32,
    z: u32,
    from: usize,
    bounds: usize,
    _: u32,
) {
    let dst = Context(to);
    let src = Context(from);
    log(&[
        25,
        dst.get(0),
        dst.get(16),
        x.into(),
        y.into(),
        z.into(),
        src.get(0),
        src.get(16),
        src.get::<u32>(8).into(),
        src.get::<u32>(40).into(),
        u64::from(bounds != 0),
    ]);
}

extern "system" fn done_upload(owner: usize, p: usize) {
    log(&[26, owner as u64, p as u64]);
}
extern "system" fn frame_done() {
    log(&[27]);
}

#[test]
fn texture_upload_keeps_padding_and_uses_the_arena_relative_offset() {
    fixture(|ctx| {
        let mut storage = vec![0u64; 0x75e8000 / 8];
        let img = region(&mut storage);
        IMAGE.set(img.0);
        let mut dst = [0xccu8; 512];
        let p = dst.as_mut_ptr() as usize;
        let bytes = [1u8, 2, 3, 4, 5, 6];
        img.set(0x75df1b8, p - 128);
        img.set(0x75df1cc, 1024u32);
        img.set(abi::ARGUMENT_ARENA, 181usize);
        let src = Context(ctx.0 + 256);
        let target = Context(ctx.0 + 384);
        let resource = Context(ctx.0 + 512);
        target.set(8, resource.0);
        target.set(32, [2u32, 3, 4, 5, 5, 5]);
        target.set(0x38, 7u32);
        resource.set(0x20, 89usize);
        resource.set(0x10, 0x980u16);
        resource.set(0x3f, 1u8);
        src.set(0, 1u32);
        src.set(8, bytes.as_ptr() as usize);
        src.set(24, 3u32);
        transfers::copy(ctx.0 + abi::GRAPHICS_BLOCK, target.0, src.0);
        assert_eq!(&dst[..4], &[1, 2, 3, 0xcc]);
        assert_eq!(&dst[255..260], &[0xcc, 4, 5, 6, 0xcc]);
        assert_eq!(
            take(),
            [
                vec![1, 0],
                vec![15, 0, ctx.0 as u64, 512, 256],
                vec![25, 89, 7, 2, 3, 4, 181, 128, 1, 256, 0],
                vec![26, ctx.0 as u64, p as u64]
            ]
        );
        // Invalid dimensions and a pitch that rounds above u32::MAX must
        // never reach the arena or the copy list.
        src.set(24, u32::MAX);
        transfers::copy(ctx.0 + abi::GRAPHICS_BLOCK, target.0, src.0);
        src.set(24, 3u32);
        target.set(32, [2u32, 3, 4, 1, 5, 5]);
        transfers::copy(ctx.0 + abi::GRAPHICS_BLOCK, target.0, src.0);
        target.set(32, [2u32, 3, 4, 5, 5, 5]);
        resource.set(0x10, 0u16);
        src.set(16, 1u64 << 32);
        transfers::copy(ctx.0 + abi::GRAPHICS_BLOCK, target.0, src.0);
        assert!(take().is_empty());
        resource.set(0x10, 0x980u16);
        src.set(0, 0u32);
        src.set(8, resource.0);
        src.set(0x38, 4u32);
        src.set(32, [1u32, 2, 0, 4, 6, 1]);
        transfers::copy(ctx.0 + abi::GRAPHICS_BLOCK, target.0, src.0);
        assert_eq!(take(), [vec![25, 89, 7, 2, 3, 0, 89, 4, 0, 0, 1]]);
        IMAGE.set(0);
    });
}

#[test]
fn view_release_uses_pool_stride_and_retains_previous_link() {
    let mut storage = vec![0u64; 0x75e8000 / 8];
    let img = region(&mut storage);
    IMAGE.set(img.0);
    let mut slots = [0u64; 16];
    let pool = region(&mut slots);
    pool.set(0x30, 16usize);
    img.set(0x75e74e0, pool.0);
    img.set(0x75e74e8, pool.0);
    img.set(0x75e74f0, 0x1_0000_0007u64);
    assert_eq!(return_view((pool.0 + 32) as u64), 0x1_0000_0007);
    assert_eq!(img.get::<u64>(0x75e74f0), 0x2_0000_0002);
    assert_eq!(slots[4], 7);
    IMAGE.set(0);
}
