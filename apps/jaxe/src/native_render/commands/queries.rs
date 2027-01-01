//! The active query chains belong to the recording context. Starting a
//! new segment allocates fresh indices while keeping the logical IDs.
use super::*;
use std::sync::atomic::AtomicU32;

const CHAINS: usize = 0x12210;
const CLOCK: u8 = 2;

fn issue(list: List, q: Context, start: bool, index: u32) {
    let slot = if start { 28 } else { 29 };
    invoke!(list.slot(slot), (usize,usize,u32,u32)->(), list.0,q.get(0x58),q.get(0x68),index);
}

pub(super) extern "system" fn begin(ctx: usize, heap: usize, id: u32) {
    record(Site::BeginQuery);
    let q = Context(heap);
    if q.get::<u8>(0x3a) == CLOCK {
        return;
    }
    let index = invoke!(helper(0x4f550c0),(usize,u32,usize)->u32,q.get(0x40),id,ctx+CHAINS);
    issue(Block::graphics(ctx).list(), q, true, index);
}

pub(super) extern "system" fn end(ctx: usize, heap: usize, id: u32) {
    record(Site::EndQuery);
    let q = Context(heap);
    let finish = if q.get::<u8>(0x3a) == CLOCK {
        let list = Block::graphics(ctx).list();
        let addr = q.get::<u64>(0x58) + u64::from(id) * 8;
        invoke!(list.slot(72),(usize,u64,u64,u32,u32)->(),list.0,addr,0,0,1);
        0x1f77e50
    } else {
        let index = invoke!(helper(0x55acd50),(usize,u32,usize)->u32,q.get(0x40),id,ctx+CHAINS);
        issue(Block::graphics(ctx).list(), q, false, index);
        0x4f3db50
    };
    invoke!(helper(finish),(usize,usize,u32)->(), Context(ctx).get(0x121f0),ctx+0x121b0,id);
}

fn range(list: List, q: Context, first: u32, count: u32) {
    invoke!(list.slot(30),(usize,usize,u32,u32,u32,usize,u64)->(), list.0,q.get(0x58),q.get(0x68),first,count,q.get(0x60),u64::from(first)*8);
}

pub(super) extern "system" fn resolve(ctx: usize, heap: usize) {
    record(Site::ResolveQueries);
    let q = Context(heap);
    if q.get::<u8>(0x3a) == CLOCK {
        return;
    }
    let chain = Context(q.get(0x40));
    let block = Block::graphics(ctx);
    if chain.0 != 0 {
        // SAFETY: this is the same aligned allocation cursor used by restart.
        let cursor = unsafe { &*((chain.0 + 0x30) as *const AtomicU32) };
        let count = cursor.load(Ordering::Acquire);
        if count > 0 {
            range(block.list(), q, 0, count);
        }
        return;
    }
    let list = block.list();
    let used = Context(q.get(0x48));
    let mut first = 0;
    // The last byte is the sentinel. Only closed runs are ready to resolve.
    for i in 0..q.get::<u32>(8) {
        if used.get::<u8>(i as usize) == 0 {
            if i > first {
                range(list, q, first, i - first);
            }
            first = i + 1;
        }
    }
}

fn segment(ctx: usize, start: bool, img: Context) {
    let list = Block::graphics(ctx).list();
    for slot in 0..32 {
        let q = Context(img.get(0x75e7c60 + slot * 8));
        if q.0 == 0 {
            continue;
        }
        let mut id = Context(ctx).get::<u32>(CHAINS + slot * 4);
        let chain = Context(img.get(0x75e7d60 + slot * 8));
        while id != u32::MAX {
            let at = id as usize * 4;
            let ids = Context(chain.get(8));
            let mut index = ids.get::<u32>(at);
            if start {
                // SAFETY: shared aligned allocation cursor in this active
                // chain. The context owns the entries claimed below.
                let cursor = unsafe { &*((chain.0 + 0x30) as *const AtomicU32) };
                let fresh = cursor.fetch_add(1, Ordering::SeqCst);
                ids.set(at, fresh);
                Context(chain.get(0x18)).set(fresh as usize * 4, index);
                index = fresh;
            }
            issue(list, q, start, index);
            id = Context(chain.get(0x10)).get(at);
        }
    }
}

pub(super) extern "system" fn start(ctx: usize) {
    record(Site::BeginSegment);
    segment(ctx, true, image());
}
pub(super) extern "system" fn stop(ctx: usize) {
    record(Site::EndSegment);
    segment(ctx, false, image());
}
