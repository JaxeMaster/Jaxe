//! Graphics and asynchronous compute use the same BVH descriptions.
//! Keep batches local to the call. Jaxe copies inputs before returning.
use super::transfers::Resource;
use super::*;

const BATCH: usize = 16;
const STATS: usize = 0x75e7628;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Build {
    dest: u64,
    inputs: [u64; 3],
    source: u64,
    scratch: u64,
    post_count: u64,
    post: usize,
    reserved: [u64; 2],
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Restore {
    dest: u64,
    inputs: [u64; 3],
    source: u64,
    reserved: u64,
}
const _: () = assert!(size_of::<Build>() == 80 && size_of::<Restore>() == 48);

impl List {
    fn uav(self) {
        let barrier = [2u64, 0, 0, 0];
        invoke!(self.slot(26),(usize,u32,*const u64)->u32,self.0,1,barrier.as_ptr());
    }
}

impl Block {
    // At a batch boundary the engine may roll the command list. Consult
    // the same job status word as the draw callbacks before requesting it.
    fn after_batch(self) {
        let ctx = Context(self.owner());
        let status = || ctx.get::<*const std::sync::atomic::AtomicU32>(abi::CALLBACK_COUNTER);
        let load = |p: *const std::sync::atomic::AtomicU32| {
            // SAFETY: active recorder's aligned command status word.
            unsafe { (*p).load(Ordering::Acquire) }
        };
        if load(status()) & 0xc00_0000 != 0 {
            return;
        }
        let (check, rotate) = if self.compute {
            (0x4f25d00, 0x56a4940)
        } else {
            (0x4e88f60, 0x56cb0)
        };
        if invoke!(helper(check),(usize)->u8,ctx.0) == 0 {
            return;
        }
        let p = status();
        while load(p) & 0xe00_0000 != 0x200_0000 {
            invoke!(helper(0x37a50),(*const std::sync::atomic::AtomicU32,u32,u8)->(),p,0,1);
        }
        invoke!(helper(rotate),(usize)->(),ctx.0);
    }

    fn stats_state(self, from: u32, to: u32) {
        let change = if self.compute { 0x4dc0070 } else { 0x4dbf3c0 };
        let mut range = [u16::MAX; 3];
        invoke!(helper(change),(usize,usize,u32,u32,*mut u16)->(),self.base.0,image().get(STATS),from,to,range.as_mut_ptr());
    }
}

pub(super) extern "system" fn instance_flags(flags: u8) -> u8 {
    record(Site::InstanceFlags);
    let common = (flags & 2) << 2;
    if flags & 0x11 != 0 {
        common
    } else if flags & 4 != 0 {
        common | 1
    } else {
        common | ((flags & 8) >> 2)
    }
}

fn special_mode(on: u8) {
    // This builder mode import is independent of the four that Jaxe
    // supplies. The loader binds it before the recorder is installed.
    let img = image();
    invoke!(img.get(0x6793fa8),(usize,u8)->(),img.get(0x75df0a8),on);
}

fn submit(block: Block, list: List, descs: &[Build], reuse: bool) {
    if !descs.is_empty() {
        #[cfg(test)]
        tests::build(list, descs);
        #[cfg(not(test))]
        jaxe_gpu::bvh::build(0, list.0, descs.len() as u32, descs.as_ptr().cast());
    }
    if reuse {
        list.uav();
    }
    block.after_batch();
}

fn post_copy(block: Block, list: List, items: Context, updates: Context, n: usize) {
    block.stats_state(5, 0x18);
    block.flush_for_work();
    list.uav();
    let stats = Resource(Context(image().get(STATS)));
    let stride = u64::from(stats.0.get::<u16>(12) & 0xfff);
    let mut offset = 0;
    for i in 0..n {
        let item = Context(items.get(i * 8));
        if item.get::<u8>(0x2c) & 2 == 0 || updates.get::<u8>(i) != 0 {
            continue;
        }
        let target = Resource(Context(item.get(0x20)));
        list.buffer(
            target.handle(),
            target.base(),
            stats.handle(),
            offset,
            stride,
        );
        offset += stride;
    }
    block.stats_state(0x18, 5);
}

fn scratch_len(item: Context, update: u8) -> u64 {
    item.get::<u64>(8 + usize::from(update) * 8)
        .wrapping_add(255)
        & !255
}

pub(super) extern "system" fn build<const ASYNC: bool>(
    base: usize,
    items: usize,
    dest: usize,
    updates: usize,
    count: u32,
    scratch: u64,
    capacity: u64,
    individual: u8,
) {
    record(if ASYNC { Site::BuildAsync } else { Site::Build });
    if count == 0 {
        return;
    }
    let block = Block::new(base, ASYNC);
    block.flush_for_work();
    let separate = individual != 0;
    let img = image();
    if separate {
        block.list().uav();
    } else {
        let slot = (!img.get::<u32>(0x75a4824)) & 1;
        img.set(0x75a4824, slot);
        img.set(0x75a4810 + slot as usize * 8, 0u64);
    }
    let mut list = block.list();
    if !separate {
        special_mode(1);
    }
    let (items, updates, dest) = (Context(items), Context(updates), Context(dest));
    let mut batch = [Build::default(); BATCH];
    let mut posts = [[0u64; 2]; BATCH];
    let (mut offset, mut used, mut post_count) = (0u64, 0usize, 0u32);
    for i in 0..count as usize {
        let item = Context(items.get(i * 8));
        let update = if separate { updates.get::<u8>(i) } else { 0 };
        let bytes = scratch_len(item, update);
        let reuse = separate && bytes > capacity.saturating_sub(offset);
        if used == BATCH || reuse {
            submit(block, list, &batch[..used], reuse);
            if reuse {
                offset = 0;
            }
            list = block.list();
            used = 0;
        }
        let target = dest.get::<u64>(i * 8);
        let mut job = Build {
            dest: target,
            inputs: item.get(0x28),
            source: if update == 0 { 0 } else { target },
            scratch: scratch + offset,
            ..Build::default()
        };
        job.inputs[0] |= u64::from(update) << 37;
        if separate && update == 0 && item.get::<u8>(0x2c) & 2 != 0 {
            let resource = Context(img.get(STATS));
            let stride = u32::from(resource.get::<u16>(12) & 0xfff);
            posts[used][0] = resource.get::<u64>(0x18) + u64::from(stride.wrapping_mul(post_count));
            job.post_count = 1;
            job.post = posts[used].as_ptr() as usize;
            post_count += 1;
        }
        batch[used] = job;
        used += 1;
        offset += bytes;
    }
    submit(block, list, &batch[..used], false);
    let list = block.list();
    if post_count > 0 {
        post_copy(block, list, items, updates, count as usize);
    }
    list.uav();
    if !separate {
        special_mode(0);
    }
}

pub(super) extern "system" fn compact<const ASYNC: bool>(
    base: usize,
    src: usize,
    dst: usize,
    count: u32,
) {
    record(if ASYNC {
        Site::CompactAsync
    } else {
        Site::Compact
    });
    if count == 0 {
        return;
    }
    let block = Block::new(base, ASYNC);
    for i in 0..count as usize {
        let source = Context(src).get(i * 8);
        let target = Context(dst).get(i * 8);
        #[cfg(test)]
        tests::copy(block.list(), target, source);
        #[cfg(not(test))]
        jaxe_gpu::bvh::copy(0, block.list().0, target, source, 1);
        block.after_batch();
    }
    block.list().uav();
}

fn address_for_read(img: Context, addr: usize) -> usize {
    let delta = addr.wrapping_sub(img.get(0x9e1dad0));
    if delta < img.get::<usize>(0x9e1dac8) {
        img.get::<usize>(0x9e1dac0) + delta
    } else {
        addr
    }
}

fn rehydrate(block: Block, list: List, jobs: &[Restore], cpu: &[u64; BATCH]) {
    #[cfg(test)]
    tests::restore(list, jobs, cpu);
    #[cfg(not(test))]
    jaxe_gpu::bvh::rehydrate(
        0,
        list.0,
        jobs.len() as u32,
        jobs.as_ptr().cast(),
        cpu.as_ptr(),
    );
    block.after_batch();
}

pub(super) extern "system" fn restore<const ASYNC: bool>(
    base: usize,
    src: usize,
    dst: usize,
    items: usize,
    count: u32,
) {
    record(if ASYNC {
        Site::RestoreAsync
    } else {
        Site::Restore
    });
    if count == 0 {
        return;
    }
    let block = Block::new(base, ASYNC);
    let mut list = block.list();
    let mut jobs = [Restore::default(); BATCH];
    let mut cpu = [0u64; BATCH];
    let mut used = 0;
    for i in 0..count as usize {
        let source = Context(src).get::<usize>(i * 8);
        if source == 0 || Context(dst).get::<u64>(i * 8) == 0 {
            continue;
        }
        let header = Context(address_for_read(image(), source));
        let start = header
            .get::<usize>(0x20)
            .checked_sub(header.get(0x28))
            .unwrap_or(0x38);
        if header.get::<u8>(start + 3) & 1 == 0 {
            continue;
        }
        if used == BATCH {
            rehydrate(block, list, &jobs, &cpu);
            list = block.list();
            used = 0;
        }
        let item = Context(Context(items).get(i * 8));
        cpu[used] = (header.0 + start) as u64;
        jobs[used] = Restore {
            dest: Context(dst).get(i * 8),
            inputs: item.get(0x28),
            source: (source + start) as u64,
            reserved: 0,
        };
        used += 1;
    }
    if used != 0 {
        rehydrate(block, list, &jobs[..used], &cpu);
        block.list().uav();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{IMAGE, fixture, log, region, take};
    use super::*;
    use std::cell::RefCell;

    enum Call {
        Build(Vec<Build>),
        Restore(Vec<Restore>, Vec<u64>),
        Copy(u64, u64),
    }
    thread_local! {
        static CALLS:RefCell<Vec<Call>>=const{RefCell::new(Vec::new())};
    }
    pub(super) fn build(_: List, items: &[Build]) {
        CALLS.with_borrow_mut(|q| q.push(Call::Build(items.to_vec())));
    }
    pub(super) fn restore(_: List, items: &[Restore], cpu: &[u64]) {
        CALLS.with_borrow_mut(|q| {
            q.push(Call::Restore(items.to_vec(), cpu[..items.len()].to_vec()))
        });
    }
    pub(super) fn copy(_: List, target: u64, src: u64) {
        CALLS.with_borrow_mut(|q| q.push(Call::Copy(target, src)));
    }

    extern "system" fn mode(_: usize, enable: u8) {
        log(&[24, u64::from(enable)]);
    }

    #[test]
    fn flags_respect_opaque_priority_and_culling() {
        for (f, want) in [
            (0, 0),
            (2, 8),
            (4, 1),
            (8, 2),
            (12, 1),
            (14, 9),
            (15, 8),
            (24, 0),
            (26, 8),
        ] {
            assert_eq!(instance_flags(f), want);
        }
    }

    #[test]
    fn build_splits_at_sixteen_and_reuses_scratch_only_after_ordering() {
        fixture(|ctx| {
            let mut storage = vec![0u64; 0x75e8000 / 8];
            let img = region(&mut storage);
            IMAGE.set(img.0);
            img.set(0x6793fa8, mode as *const () as usize);
            let block = ctx.0 + abi::GRAPHICS_BLOCK;
            let status = std::sync::atomic::AtomicU32::new(0x4000000);
            ctx.set(abi::CALLBACK_COUNTER, std::ptr::addr_of!(status) as usize);
            let item = Context(ctx.0 + 64);
            item.set(8, 17u64);
            item.set(16, 257u64);
            let items = [item.0; 17];
            let targets = [18000u64; 17];
            let updates = [0u8, 1, 0];
            super::build::<false>(
                block,
                items.as_ptr() as usize,
                targets.as_ptr() as usize,
                0,
                17,
                4096,
                8192,
                0,
            );
            let batches = CALLS.take();
            let [Call::Build(first), Call::Build(second)] = batches.as_slice() else {
                panic!()
            };
            assert_eq!((first.len(), second.len()), (16, 1));
            assert_eq!(first[15].scratch, 4096 + 256 * 15);
            assert_eq!(second[0].scratch, 8192);
            assert_eq!(
                take(),
                [vec![1, 0], vec![24, 1], vec![23, 1, 2], vec![24, 0]]
            );
            super::build::<true>(
                ctx.0 + abi::ASYNC_BLOCK,
                items.as_ptr() as usize,
                targets.as_ptr() as usize,
                updates.as_ptr() as usize,
                3,
                2000,
                768,
                1,
            );
            let batches = CALLS.take();
            let [Call::Build(first), Call::Build(second)] = batches.as_slice() else {
                panic!()
            };
            assert_eq!((first.len(), second.len()), (2, 1));
            assert_eq!(first[1].source, 18000);
            assert_eq!(first[1].inputs[0], 1 << 37);
            assert_eq!(first[1].scratch, 2256);
            assert_eq!(second[0].scratch, 2000);
            assert_eq!(
                take(),
                [vec![1, 1], vec![23, 1, 2], vec![23, 1, 2], vec![23, 1, 2]]
            );
            IMAGE.set(0);
        });
    }

    #[test]
    fn compact_and_restore_keep_distinct_cpu_and_gpu_addresses() {
        fixture(|ctx| {
            let mut storage = vec![0u64; 0x9e1db00 / 8];
            let img = region(&mut storage);
            IMAGE.set(img.0);
            let status = std::sync::atomic::AtomicU32::new(0x4000000);
            ctx.set(abi::CALLBACK_COUNTER, std::ptr::addr_of!(status) as usize);
            let header = Context(ctx.0 + 512);
            img.set(0x9e1dac0, header.0);
            img.set(0x9e1dac8, 128usize);
            img.set(0x9e1dad0, 8000usize);
            header.set(0x20, 0x78usize);
            header.set(0x28, 0x40usize);
            header.set(0x3b, 1u8);
            let src = [8000u64, 0];
            let dst = [9000u64, 9300];
            let items = [ctx.0 + 128, 0];
            let block = ctx.0 + abi::ASYNC_BLOCK;
            super::compact::<true>(block, src.as_ptr() as usize, dst.as_ptr() as usize, 1);
            super::restore::<true>(
                block,
                src.as_ptr() as usize,
                dst.as_ptr() as usize,
                items.as_ptr() as usize,
                2,
            );
            let calls = CALLS.take();
            let [Call::Copy(9000, 8000), Call::Restore(descs, cpu)] = calls.as_slice() else {
                panic!()
            };
            assert_eq!(descs.len(), 1);
            assert_eq!(descs[0].dest, 9000);
            assert_eq!(descs[0].source, 8000 + 0x38);
            assert_eq!(cpu, &[(header.0 + 0x38) as u64]);
            assert_eq!(take(), [vec![1, 1], vec![23, 1, 2], vec![23, 1, 2]]);
            IMAGE.set(0);
        });
    }
}
