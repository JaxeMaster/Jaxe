//! Validate the active chains before the table reset recycles their nodes.
//! Only the link slot that contains an invalid address is cleared. The
//! original reset still owns the free list, counters and owner state.

use crate::rain::MappedCache;
use std::sync::OnceLock;

const RESET: usize = 0x55A_E100;
const CALL: usize = 0x257_8369;
static ORIGINAL: OnceLock<unsafe extern "system" fn(usize)> = OnceLock::new();

// SAFETY: the owner holds its bucket array and live nodes exclusively
// through the reset. Never cache mapping permissions across calls.
unsafe fn trim(heads: *mut usize, buckets: usize, mut remaining: usize) {
    let mut memory = MappedCache::new();
    for index in 0..buckets {
        if remaining == 0 {
            break;
        }
        // SAFETY: index is within the owner's bucket array. Each later
        // slot is the link field in the preceding validated node.
        unsafe {
            let mut slot = heads.add(index);
            loop {
                let node = slot.read();
                if node == 0 {
                    break;
                }
                if remaining == 0 || node % 8 != 0 || !memory.check(node, 0x28, true) {
                    slot.write(0);
                    break;
                }
                remaining -= 1;
                slot = (node + 0x20) as *mut usize;
            }
        }
    }
}

unsafe extern "system" fn reset(owner: usize) {
    // SAFETY: same owner, table and count fields as the original call.
    unsafe {
        let table = *((owner + 0xF0010) as *const usize);
        let buckets = *((table + 8) as *const u32) as usize;
        let live = *((table + 0x10) as *const u32) as usize;
        if buckets != 0 && live != 0 {
            trim(*(table as *const *mut usize), buckets, live);
        }
        ORIGINAL.get().expect("installed reset")(owner);
    }
}

pub(crate) fn install(hash: &str, base: usize) {
    if hash != jaxe_game::KNOWN_BUILDS[0].blake3 {
        return;
    }
    // SAFETY: before execution, on the identified image at the sole
    // selected call. The original function is left in place.
    unsafe {
        let original: unsafe extern "system" fn(usize) = std::mem::transmute(base + RESET);
        if ORIGINAL.set(original).is_err() {
            return;
        }
        let call = [0xE8, 0x92, 0x5D, 0x03, 0x03];
        if let Err(e) = jaxe_loader::call_site(base + CALL, &call, reset as *const () as usize) {
            tracing::warn!(error = %e, "table reset: could not install link checks");
        }
    }
}

#[test]
fn reset_trims_bad_heads_and_tails_and_preserves_a_valid_chain() {
    let mut last = [0usize; 5];
    let mut first = [0usize; 5];
    let mut other = [0usize; 5];
    first[4] = last.as_mut_ptr() as usize;
    last[4] = 0xF809;
    let mut heads = [0x10, first.as_mut_ptr() as usize, other.as_mut_ptr() as usize];
    let before = heads;
    // SAFETY: the three live nodes and bucket array are local to the test.
    unsafe { trim(heads.as_mut_ptr(), heads.len(), 5) };
    assert_eq!(heads, [0, before[1], before[2]]);
    assert_eq!(first[4], last.as_ptr() as usize);
    assert_eq!(last[4], 0);
    assert_eq!(other, [0; 5]);
}
