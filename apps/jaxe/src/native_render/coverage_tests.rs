//! Isolated fixture. Real device, allocator, list, target validation and
//! worker recording. Only the title helpers and original entry are stand-ins.
use super::*;
use jaxe_gpu::{
    device,
    object::{Iid, S_OK, guid},
};
use std::ptr::null;
use std::sync::atomic::AtomicU64;

type Ptr = *const jaxe_gpu::object::Object;
static LIST: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_CALLS: AtomicUsize = AtomicUsize::new(0);
static EVENTS: AtomicU64 = AtomicU64::new(0);
static BOUND: AtomicUsize = AtomicUsize::new(0);

fn event(n: u64) {
    EVENTS.store(EVENTS.load(Ordering::Relaxed) * 10 + n, Ordering::Relaxed);
}

extern "system" fn original(_: usize, _: u32, _: u32, _: u32) {
    ORIGINAL_CALLS.fetch_add(1, Ordering::Relaxed);
}

extern "system" fn acquire(block: usize) {
    event(1);
    Context(block).set(abi::LIST, LIST.load(Ordering::Relaxed));
}

extern "system" fn acquire_async(block: usize) {
    event(5);
    Context(block).set(abi::LIST, LIST.load(Ordering::Relaxed));
}

extern "system" fn bind(ctx: usize, bits: u64) {
    event(if bits & (abi::INDEX_DIRTY) != 0 { 2 } else { 9 });
    BOUND.store(Context(ctx).get(abi::INDEX_BUFFER), Ordering::Relaxed);
}

extern "system" fn flush(_: usize) {
    event(3);
}
extern "system" fn compute(_: usize) {
    event(4);
}

pub(super) fn helper(rva: usize) -> usize {
    match rva {
        abi::ACQUIRE_GRAPHICS => acquire as *const () as usize,
        abi::ACQUIRE_ASYNC => acquire_async as *const () as usize,
        abi::BIND_GRAPHICS => bind as *const () as usize,
        abi::FLUSH_BARRIERS => flush as *const () as usize,
        abi::BIND_ASYNC | abi::BIND_COMPUTE => compute as *const () as usize,
        _ => panic!("unexpected title helper"),
    }
}

pub(super) fn lists() -> (Ptr, Ptr) {
    let mut device_ptr = null();
    let iid = guid(
        0x5405c344,
        0xd457,
        0x444e,
        [0xb4, 0xdd, 0x23, 0x66, 0xe4, 0x5a, 0xee, 0x39],
    );
    assert_eq!(
        device::create(null(), &device::CHECKED_VERSION, &iid, &mut device_ptr),
        S_OK
    );
    jaxe_gpu::require_gameplay_device().unwrap();
    assert!(native::select(Mode::WorkerCallbacks));
    let alloc_iid = guid(
        0x6102dee4,
        0xaf59,
        0x4b09,
        [0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24],
    );
    let list_iid = guid(
        0x7116d91c,
        0xe7e4,
        0x47ce,
        [0xb8, 0xc6, 0xec, 0x81, 0x68, 0xf4, 0x37, 0xe5],
    );
    let (mut allocator, mut list) = (null(), null());
    // SAFETY: the live device exposes these two creation methods.
    unsafe {
        let v = device_ptr.cast::<*const *const ()>().read();
        let create_allocator: extern "system" fn(Ptr, u32, *const Iid, *mut Ptr) -> i32 =
            std::mem::transmute(*v.add(9));
        let create_list: extern "system" fn(Ptr, u32, u32, Ptr, Ptr, *const Iid, *mut Ptr) -> i32 =
            std::mem::transmute(*v.add(12));
        assert_eq!(
            create_allocator(device_ptr, 0, &alloc_iid, &mut allocator),
            S_OK
        );
        assert_eq!(
            create_list(device_ptr, 0, 0, allocator, null(), &list_iid, &mut list),
            S_OK
        );
        assert!(native::target(list as usize).is_some());
    }
    (allocator, list)
}

#[test]
#[ignore = "isolated native worker mode and D3D12 device"]
fn native_draw_reaches_worker_after_acquisition_and_restores_index() {
    let enabled = std::env::var("JAXE_NATIVE_DRAWS")
        .or_else(|_| std::env::var("JAXE_NATIVE_TRIALS"))
        .is_ok_and(|v| v.trim() == "1");
    let (allocator, list) = lists();
    let mut storage = vec![0u64; 0x33000 / 8];
    let mut globals = vec![0u64; (abi::FAN_INDICES + 8) / 8];
    let ctx = Context(storage.as_mut_ptr() as usize);
    let image = Context(globals.as_mut_ptr() as usize);
    BASE.store(image.0, Ordering::Release);
    ORIGINAL[0].store(original as *const () as usize, Ordering::Release);
    LIST.store(list as usize, Ordering::Relaxed);
    let at = abi::GRAPHICS_BLOCK + abi::LIST;
    image.set(abi::QUAD_INDICES, 101usize);
    image.set(abi::FAN_INDICES, 102usize);
    ctx.set(abi::GRAPHICS_PROGRAM, 1usize);
    ctx.set(abi::INDEX_BUFFER, 55usize);
    ctx.set(abi::TOPOLOGY, 19u8);
    // SAFETY: entry zero is the non-indexed, instanced vertex routine.
    let entry: extern "system" fn(usize, u32, u32, u32) =
        unsafe { std::mem::transmute(handlers()[0]) };
    entry(ctx.0, 8, 2, 7);
    assert_eq!(
        ORIGINAL_CALLS.load(Ordering::Relaxed),
        usize::from(!enabled)
    );
    assert_eq!(
        EVENTS.swap(0, Ordering::Relaxed),
        if enabled { 123 } else { 0 }
    );
    assert_eq!(
        ctx.get::<usize>(at),
        if enabled { list as usize } else { 0 }
    );
    assert_eq!(ctx.get::<usize>(abi::INDEX_BUFFER), 55);
    assert_eq!(BOUND.load(Ordering::Relaxed), if enabled { 101 } else { 0 });
    assert_eq!(
        ctx.get::<u64>(abi::GRAPHICS_DIRTY),
        if enabled { abi::INDEX_DIRTY } else { 0 }
    );
    ctx.set(at, list as usize);
    ctx.set(abi::TOPOLOGY, 6u8);
    ctx.set(abi::GRAPHICS_PROGRAM, 0usize);
    entry(ctx.0, 5, 3, 7);
    assert_eq!(
        ORIGINAL_CALLS.load(Ordering::Relaxed),
        if enabled { 0 } else { 2 }
    );
    assert_eq!(
        EVENTS.swap(0, Ordering::Relaxed),
        if enabled { 23 } else { 0 }
    );
    assert_eq!(BOUND.load(Ordering::Relaxed), if enabled { 102 } else { 0 });
    assert_eq!(ctx.get::<usize>(abi::INDEX_BUFFER), 55);
    // A normal draw always uses the same native worker. It must see the
    // old index binding after conversion, even if the fan was masked.
    ctx.set(abi::TOPOLOGY, 4u8);
    ctx.set(abi::GRAPHICS_PROGRAM, 1usize);
    entry(ctx.0, 3, 1, 0);
    assert_eq!(native::queued(), if enabled { 2 } else { 1 });
    assert_eq!(
        EVENTS.swap(0, Ordering::Relaxed),
        if enabled { 23 } else { 3 }
    );
    assert_eq!(BOUND.load(Ordering::Relaxed), if enabled { 55 } else { 0 });
    if enabled {
        // A foreign callback cannot be executed. Leave both dirty masks
        // and the caller's index intact before delegating the original.
        ctx.set(abi::TOPOLOGY, 6u8);
        ctx.set(abi::PENDING, abi::NEEDS_CALLBACK);
        ctx.set(abi::GRAPHICS_DIRTY, 8u64);
        ctx.set(abi::CALLBACK, 1usize);
        entry(ctx.0, 5, 1, 0);
        assert_eq!(ORIGINAL_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(ctx.get::<usize>(abi::INDEX_BUFFER), 55);
        assert_eq!(ctx.get::<u64>(abi::PENDING), abi::NEEDS_CALLBACK);
        assert_eq!(ctx.get::<u64>(abi::GRAPHICS_DIRTY), 8);
        assert_eq!(EVENTS.load(Ordering::Relaxed), 0);
        ctx.set(abi::CALLBACK, 0usize);
        ctx.set(abi::PENDING, 0u64);
        ctx.set(abi::GRAPHICS_DIRTY, 0u64);
        // Missing conversion data cannot produce a native indexed draw.
        image.set(abi::FAN_INDICES, 0usize);
        entry(ctx.0, 5, 1, 0);
        assert_eq!(ORIGINAL_CALLS.load(Ordering::Relaxed), 2);
        assert_eq!(native::queued(), 2);
        image.set(abi::FAN_INDICES, 102usize);
        entry(ctx.0, 5, 1, 0);
        assert_eq!(EVENTS.swap(0, Ordering::Relaxed), 23);
        assert_eq!(native::queued(), 3);
        // No program means the flush must not allocate a mesh list.
        ctx.set(at, 0usize);
        ctx.set(abi::GRAPHICS_PROGRAM, 0usize);
        assert_eq!(ctx.issue(Queue::Draw, Call::Mesh(1), 3), Ok(()));
        assert_eq!(EVENTS.swap(0, Ordering::Relaxed), 23);
        assert_eq!(ctx.get::<usize>(at), 0);
        assert_eq!(native::queued(), 3);
        ctx.set(at, 0usize);
        ctx.set(abi::GRAPHICS_DIRTY, 0u64);
        ctx.set(abi::GRAPHICS_PROGRAM, 1usize);
        assert_eq!(ctx.issue(Queue::Draw, Call::Mesh(1), 3), Ok(()));
        assert_eq!(EVENTS.swap(0, Ordering::Relaxed), 31);
        ctx.set(abi::PENDING, 1u64);
        assert_eq!(ctx.issue(Queue::Async, Call::Groups(1, 1, 1), 13), Ok(()));
        assert_eq!(EVENTS.swap(0, Ordering::Relaxed), 54);
        assert_eq!(
            ctx.get::<usize>(abi::ASYNC_BLOCK + abi::LIST),
            list as usize
        );
        // Reject foreign objects before consuming any pending work.
        ctx.set(at, 0usize);
        LIST.store(allocator as usize, Ordering::Relaxed);
        assert_eq!(
            ctx.issue(Queue::Compute, Call::Groups(1, 1, 1), 10),
            Err(Fallback::UnsupportedList)
        );
        assert_eq!(ctx.get::<u64>(abi::PENDING), 1);
        assert_eq!(EVENTS.swap(0, Ordering::Relaxed), 1);
        ctx.set(at, 0usize);
        LIST.store(list as usize, Ordering::Relaxed);
        assert_eq!(ctx.issue(Queue::Compute, Call::Groups(1, 1, 1), 10), Ok(()));
        assert_eq!(EVENTS.swap(0, Ordering::Relaxed), 14);
    }
    assert_eq!(native::queued(), if enabled { 6 } else { 1 });
    // SAFETY: the list's release drains recorded work before destruction.
    for object in [list, allocator] {
        unsafe {
            let v = object.cast::<*const *const ()>().read();
            let release: extern "system" fn(Ptr) -> u32 = std::mem::transmute(*v.add(2));
            assert_eq!(release(object), 0);
        }
    }
}
