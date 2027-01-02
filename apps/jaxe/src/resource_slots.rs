//! A temporary resource can be absent, in which case its caller keeps
//! an empty result. Never claim a slot without backing or try to release
//! a resource we could not allocate.

const CHECK: usize = 0xD3_BB47;
const RETURN: usize = 0xD3_BC04;
const ORIGINAL: [u8; 11] = [
    0x3D, 0xFE, 0xFF, 0xFF, 0x00, 0x0F, 0x84, 0x9D, 0, 0, 0,
];

// RCX holds the pool, RAX the complete tagged head for cmpxchg.
// On a miss return zero with ZF set, otherwise preserve the whole head.
// The compare-exchange retry enters at CHECK too.
const AVAILABLE: &[u8] = &[
    0x3D, 0xFE, 0xFF, 0xFF, 0x00, // cmp eax, empty
    0x74, 0x06,                   // je miss
    0x48, 0x83, 0x39, 0x00,       // cmp qword ptr [rcx], 0
    0x75, 0x02,                   // jne return
    0x31, 0xC0,                   // miss: xor eax, eax
    0xC3,                         // return
];

pub(crate) fn install(hash: &str, base: usize) {
    if hash != jaxe_game::KNOWN_BUILDS[0].blake3 {
        return;
    }
    let mut tail = [0x0F, 0x84, 0, 0, 0, 0];
    tail[2..].copy_from_slice(&((RETURN - CHECK - ORIGINAL.len()) as u32).to_le_bytes());
    // SAFETY: matching image, before execution. An unavailable pool
    // returns through the existing register restores before any mutation.
    if let Err(e) = unsafe {
        jaxe_loader::call_stub_with_tail(base + CHECK, &ORIGINAL, AVAILABLE, &tail)
    } {
        tracing::warn!(error = %e, "resource slots: could not install empty result");
    }
}

#[test]
fn empty_or_unbacked_pool_returns_zero_and_a_live_head_keeps_its_generation() {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
    };
    // SAFETY: isolated function for the two inputs and result of the
    // leaf, using a local pointer as the first field of the pool.
    unsafe {
        let page = VirtualAlloc(
            std::ptr::null(), 4096, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE,
        );
        assert!(!page.is_null());
        let code = std::slice::from_raw_parts_mut(page.cast::<u8>(), 4096);
        code[..3].copy_from_slice(&[0x48, 0x89, 0xD0]); // mov rax, rdx
        code[3..3 + AVAILABLE.len()].copy_from_slice(AVAILABLE);
        let head: extern "system" fn(&usize, u64) -> u64 = std::mem::transmute(page);
        assert_eq!(head(&1, 0x1234_5678_00FF_FFFE), 0);
        assert_eq!(head(&0, 0x1234_5678_0000_0007), 0);
        assert_eq!(head(&1, 0x1234_5678_0000_0007), 0x1234_5678_0000_0007);
        VirtualFree(page, 0, MEM_RELEASE);
    }
}
