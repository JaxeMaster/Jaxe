//! A readiness poll skips absent objects but can observe a populated
//! slot before its dispatch table is available. Report not ready for
//! this poll. The caller resets its consecutive success count and polls
//! again, just as when the method itself returns false.

const LOOKUP: usize = 0x4E5_9848;
const NOT_READY: usize = 0x4E5_9862;
const ORIGINAL: [u8; 7] = [0x48, 0x8B, 0x01, 0x48, 0x8B, 0x40, 0x40];

// Leaf, RCX is the non-null object. Return the method in RAX, with ZF
// set if the table or method is absent. RET leaves the flags unchanged.
const METHOD: &[u8] = &[
    0x48, 0x8B, 0x01,       // mov rax, [rcx]
    0x48, 0x85, 0xC0,       // test rax, rax
    0x74, 0x07,             // jz return
    0x48, 0x8B, 0x40, 0x40, // mov rax, [rax + 0x40]
    0x48, 0x85, 0xC0,       // test rax, rax
    0xC3,                   // return
];

const TAIL: [u8; 2] = [0x74, (NOT_READY - (LOOKUP + ORIGINAL.len())) as u8];

pub(crate) fn install(hash: &str, base: usize) {
    if hash != jaxe_game::KNOWN_BUILDS[0].blake3 {
        return;
    }
    // SAFETY: the mapped image is identified above and has no running
    // threads. Require the original false result and epilogue branch.
    let reject = unsafe { std::slice::from_raw_parts((base + NOT_READY) as *const u8, 4) };
    if reject != [0x31, 0xC0, 0xEB, 0x02] {
        tracing::warn!("readiness: missing false return, keeping the original lookup");
        return;
    }
    // SAFETY: two complete loads with a single entry. The leaf uses
    // only RAX and flags, which the following method comparison sets
    // again. The caller already provides a call frame.
    if let Err(e) = unsafe {
        jaxe_loader::call_stub_with_tail(base + LOOKUP, &ORIGINAL, METHOD, &TAIL)
    } {
        tracing::warn!(error = %e, "readiness: could not guard the method lookup");
    }
}

#[test]
fn missing_table_or_method_uses_the_false_return_and_valid_methods_are_preserved() {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
    };
    // SAFETY: isolated test function with caller space, returning the
    // selected pointer or zero. No game code or real objects are needed.
    unsafe {
        let page = VirtualAlloc(std::ptr::null(), 4096, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE);
        assert!(!page.is_null());
        let code = std::slice::from_raw_parts_mut(page.cast::<u8>(), 4096);
        code[..4].copy_from_slice(&[0x48, 0x83, 0xEC, 0x28]);
        code[4..11].copy_from_slice(&ORIGINAL);
        code[11..15].copy_from_slice(&[0x48, 0xFF, 0xC0, 0x90]); // success adds one
        let end = [0x48, 0x83, 0xC4, 0x28, 0xC3];
        code[15..20].copy_from_slice(&end);
        let miss = 4 + NOT_READY - LOOKUP;
        code[miss..miss + 2].copy_from_slice(&[0x31, 0xC0]);
        code[miss + 2..miss + 7].copy_from_slice(&end);
        jaxe_loader::call_stub_with_tail(page as usize + 4, &ORIGINAL, METHOD, &TAIL).unwrap();
        let poll: extern "system" fn(&usize) -> usize = std::mem::transmute(page);
        let mut table = [0usize; 9];
        let object = table.as_ptr() as usize;
        assert_eq!(poll(&0), 0);
        assert_eq!(poll(&object), 0);
        table[8] = 77;
        std::hint::black_box(&table);
        assert_eq!(poll(&object), 78);
        VirtualFree(page, 0, MEM_RELEASE);
    }
}
