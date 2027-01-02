//! The optional flag contributes one bit to an index. A missing object
//! already contributes zero. Reject addresses outside the Windows x64
//! application range before reading that bit.

const SITE: usize = 0x4F4_D3A8;
const ORIGINAL: [u8; 13] = [
    0x48, 0x85, 0xC0, 0x0F, 0x84, 0xE7, 0x06, 0, 0, 0x48, 0x8B, 0x40, 0x08,
];

// RCX held the consumed index and is overwritten before its next use.
// RAX must be the full flag word on return. The following shift and
// mask are identical for the empty and populated cases.
const READ: &[u8] = &[
    0x48, 0x3D, 0, 0, 1, 0, // cmp rax, 0x10000
    0x72, 0x14,             // jb absent
    0x48, 0xB9, 0xF0, 0xFF, 0xFE, 0xFF, 0xFF, 0x7F, 0, 0, // last base for a 16-byte span
    0x48, 0x39, 0xC8,       // cmp rax, rcx
    0x77, 0x05,             // ja absent
    0x48, 0x8B, 0x40, 0x08, // mov rax, [rax + 8]
    0xC3,                   // ret
    0x31, 0xC0,             // absent: xor eax, eax
    0xC3,
];

pub(crate) fn install(hash: &str, base: usize) {
    if hash != jaxe_game::KNOWN_BUILDS[0].blake3 {
        return;
    }
    // SAFETY: one complete null check and load before execution. Both
    // results feed the same shift. The leaf uses only volatile registers.
    if let Err(e) = unsafe {
        jaxe_loader::call_stub_with_tail(base + SITE, &ORIGINAL, READ, &[])
    } {
        tracing::warn!(error = %e, "optional flags: could not install address bounds");
    }
}

#[test]
fn out_of_range_flags_contribute_zero_and_a_valid_word_is_preserved() {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
    };
    // SAFETY: private leaf with one valid local object. Other inputs
    // are outside the accepted span.
    unsafe {
        let page = VirtualAlloc(
            std::ptr::null(), 4096, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE,
        );
        assert!(!page.is_null());
        let code = std::slice::from_raw_parts_mut(page.cast::<u8>(), 4096);
        code[..3].copy_from_slice(&[0x48, 0x89, 0xC8]); // mov rax, rcx
        code[3..3 + READ.len()].copy_from_slice(READ);
        let flags: extern "system" fn(usize) -> u64 = std::mem::transmute(page);
        for bad in [0, 0xFFFF, 0x7FFF_FFFE_FFF1, 0x8000_0000_0000, usize::MAX] {
            assert_eq!(flags(bad), 0);
        }
        let object = [1u64, (1 << 39) | 3];
        assert_eq!(flags(object.as_ptr() as usize), object[1]);
        VirtualFree(page, 0, MEM_RELEASE);
    }
}
