//! Only the resource map constructor can accept an empty result here.
//! An unresolved address must never reach the header stores that follow.
//! Leave the general relocation routine and its other callers alone.

const SITE: usize = 0x4DA_63C1;
const DONE: usize = 0x4DA_638B;
const ORIGINAL: [u8; 11] = [
    0x48, 0x8B, 0x09, 0x48, 0x89, 0xF2, 0xE8, 0xD4, 0xFE, 0xFF, 0xFF,
];

fn translate(address: usize, ranges: impl Iterator<Item = [usize; 3]>) -> Option<usize> {
    for [source, destination, length] in ranges {
        if let Some(offset) = address.checked_sub(source).filter(|&n| n < length) {
            return destination.checked_add(offset).filter(|_| destination != 0);
        }
    }
    None
}

// SAFETY: the constructor holds the active map and a writable owner.
// Both counts are bytes and the descriptors are three words each.
// Read lazily so an early match never touches later descriptors.
unsafe extern "system" fn resolve(map: *const u8, owner: *mut usize) -> *mut usize {
    unsafe {
        let field = owner.add(1);
        let result = if map.is_null() {
            None
        } else {
            let count = usize::from(map.read()) + usize::from(map.add(1).read());
            let ranges = map.add(16).cast::<[usize; 3]>();
            translate(field.read_unaligned(), (0..count).map(|i| ranges.add(i).read_unaligned()))
        };
        field.write_unaligned(result.unwrap_or(0));
    }
    owner
}

pub(super) fn install(hash: &str, base: usize) {
    if hash != jaxe_game::KNOWN_BUILDS[0].blake3 {
        return;
    }
    // RCX points to the map pointer. RDI holds the owner and RSI its
    // address field. Tail-call the resolver using the existing call frame.
    let mut stub = vec![0x48, 0x8B, 0x09, 0x48, 0x89, 0xFA, 0x48, 0xB8];
    stub.extend((resolve as *const () as usize).to_le_bytes());
    stub.extend([0xFF, 0xE0]);
    // cmp qword ptr [rsi], 0 / je constructor epilogue. RAX = owner.
    let delta = DONE as isize - (SITE + ORIGINAL.len()) as isize;
    let tail = [0x48, 0x83, 0x3E, 0x00, 0x74, delta as i8 as u8];
    // SAFETY: the exact image is mapped before threads start. Replace
    // the full argument setup and call, preserving the return convention.
    if let Err(e) = unsafe {
        jaxe_loader::call_stub_with_tail(base + SITE, &ORIGINAL, &stub, &tail)
    } {
        tracing::warn!(error = %e, "resource map: could not install missing-range handling");
    }
}

#[test]
fn constructor_clears_an_unresolved_address_and_maps_both_range_groups() {
    let mut map = [0x101usize, 0, 100, 200, 8, 300, 400, 16];
    for (input, output) in [(99, 0), (100, 200), (107, 207), (108, 0), (315, 415), (316, 0)] {
        let mut owner = [7usize, input];
        // SAFETY: two complete ranges and a writable owner.
        let result = unsafe { resolve(map.as_ptr().cast(), owner.as_mut_ptr()) };
        assert_eq!(result, owner.as_mut_ptr());
        assert_eq!(owner, [7, output]);
    }
    map[0] = 0;
    let mut owner = [7, 100];
    // SAFETY: empty range table.
    unsafe { resolve(map.as_ptr().cast(), owner.as_mut_ptr()) };
    assert_eq!(owner, [7, 0]);
}
