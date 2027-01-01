//! Dispatch only the private prefix already claimed by this worker. The
//! original queue and the unclaimed tail remain entirely native.

use super::{Queue, Runtime};
use std::sync::atomic::Ordering::Relaxed;

pub(super) const STRIDE: usize = 32;

// The checked drain passes the component, its entity, a zero-extended
// 32-bit argument, and the upper 56 bits of the entry's packed word.
type Callback = unsafe extern "system" fn(*mut u8, *mut u8, u64, u64);

pub(super) struct Call {
    component: *mut u8,
    pub(super) entity: *mut u8,
    pub(super) target: usize,
    argument: u32,
    payload: u64,
}

impl Call {
    // SAFETY: the caller holds the exclusive claim to this live entry
    // and calls immediately, on the same thread, before claiming another.
    #[inline]
    pub(super) unsafe fn invoke(self) {
        // SAFETY: read from the same component slot as the verified drain.
        let f: Callback = unsafe { std::mem::transmute(self.target) };
        unsafe {
            f(
                self.component,
                self.entity,
                u64::from(self.argument),
                self.payload,
            )
        };
    }
}

// SAFETY: the title published the entries before dispatching workers. The
// native caller keeps each entity, component and vtable alive until its call.
// Never form a reference to the entire table or inspect another worker's item.
#[inline]
unsafe fn read_call(entry: *const u8, argument: u32) -> Option<Call> {
    unsafe {
        if entry.add(12).read() & 1 == 0 {
            return None;
        }
        let entity = entry.cast::<*mut u8>().read_unaligned();
        if entity.is_null() {
            return None;
        }
        let component = entity.add(0x28).cast::<*mut u8>().read_unaligned();
        if component.is_null() {
            return None;
        }
        let vt = component.cast::<*const u8>().read_unaligned();
        if vt.is_null() {
            return None;
        }
        let target = vt.add(0x10).cast::<usize>().read_unaligned();
        let payload = entry.add(16).cast::<u64>().read_unaligned() >> 8;
        Some(Call {
            component,
            entity,
            target,
            argument,
            payload,
        })
    }
}

// SAFETY: private, bounded batch. Hand back the *unprocessed* suffix on
// any unfamiliar layout. Native code is still responsible for that suffix.
// The public cursor is never rewound and callbacks already run cannot repeat.
#[inline]
pub(super) unsafe fn claimed(rt: &Runtime, batch: &Queue, mut invoke: impl FnMut(Call)) -> u32 {
    let first = batch.next.load(Relaxed);
    let s = &rt.sites;
    if batch.end > s.entry_count {
        return first;
    }
    // SAFETY: all global addresses and the full fixed table fit the
    // identified mapping. Snapshot both globals once per native-sized batch.
    let argument = unsafe { ((rt.base + s.worker_argument) as *const u32).read() };
    let table = unsafe { ((rt.base + s.entries_ptr) as *const usize).read() };
    if table != rt.base + s.entries {
        return first;
    }
    for i in first..batch.end {
        // SAFETY: i is inside this claim and the fixed table. Read lazily:
        // an earlier callback can modify the following entry.
        let entry = (table + i as usize * STRIDE) as *const u8;
        let Some(call) = (unsafe { read_call(entry, argument) }) else {
            return i;
        };
        let rva = call.target.wrapping_sub(rt.base);
        if !(s.text_start..s.text_end).contains(&rva) {
            return i;
        }
        invoke(call);
    }
    batch.end
}
