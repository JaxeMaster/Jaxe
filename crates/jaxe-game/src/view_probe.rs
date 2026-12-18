//! Bound the view finish job's instance lookup (#99). A preflight of the
//! view list cannot protect a key that changes before the job uses it.
//! Count groups in the lookup itself, including when a group has matching
//! tags but none of the keys match. A miss takes the existing no-item exit.
//!
//! The supported build saves r13 in the prologue and first assigns it
//! after a hit. It can hold the remaining group count during the probe.
//! Keep the title's hash, mask, full key comparison and hit path.

use jaxe_loader::DetourError;

const STEP: usize = 0x50E_B9C6 - 0x50E_B7FB;
const EXIT: usize = 0x50E_B910 - 0x50E_B7FB;
const LEN: usize = STEP + 18;

const ORIGINAL: [u8; 72] = [
    0x41, 0x89, 0xc3, 0xc1, 0xe8, 0x07, 0x41, 0x80, 0xe3, 0x7f, 0xc4, 0xc1, 0x79, 0x6e, 0xc3, 0xc4,
    0xe2, 0x79, 0x78, 0xc0, 0x44, 0x21, 0xd0, 0x48, 0x8d, 0x1c, 0xc0, 0x48, 0xc1, 0xe3, 0x04, 0xc5,
    0xf9, 0x74, 0x0c, 0x1a, 0xc5, 0x79, 0xd7, 0xd9, 0x45, 0x85, 0xdb, 0x0f, 0x84, 0xa5, 0x01, 0x00,
    0x00, 0x48, 0x01, 0xd3, 0x45, 0x0f, 0xb7, 0xf3, 0xf3, 0x45, 0x0f, 0xbc, 0xde, 0x42, 0x39, 0x4c,
    0xdb, 0x10, 0x0f, 0x85, 0x83, 0x01, 0x00, 0x00,
];
const ORIGINAL_STEP: [u8; 18] = [
    0xc4, 0xc2, 0x08, 0xf3, 0xce, 0x0f, 0x85, 0x62, 0xfe, 0xff, 0xff, 0xff, 0xc0, 0xe9, 0x37, 0xfe,
    0xff, 0xff,
];
const EPILOGUE: [u8; 17] = [
    0x48, 0x83, 0xc4, 0x28, 0x5b, 0x5d, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5d, 0x41, 0x5e, 0x41, 0x5f,
    0xc3,
];

#[rustfmt::skip]
const PROBE: [u8; ORIGINAL.len()] = [
    0x45, 0x8d, 0x6a, 0x01,                   // lea r13d,[r10+1] (mask + 1)
    0x89, 0xc3, 0x83, 0xe3, 0x7f,             // mov ebx,eax / and ebx,127
    0xc5, 0xf9, 0x6e, 0xc3,                   // vmovd xmm0,ebx
    0xc4, 0xe2, 0x79, 0x78, 0xc0,             // vpbroadcastb xmm0,xmm0
    0xc1, 0xe8, 0x07,                         // shr eax,7
    0xe9, 0xb3, 0x01, 0x00, 0x00,             // jmp check
    0x44, 0x21, 0xd0,                         // group: and eax,r10d
    0x48, 0x69, 0xd8, 0x90, 0x00, 0x00, 0x00, // imul rbx,rax,144
    0x48, 0x01, 0xd3,                         // add rbx,rdx
    0xc5, 0xf9, 0x74, 0x0b,                   // vpcmpeqb xmm1,xmm0,[rbx]
    0xc5, 0x79, 0xd7, 0xf1,                   // vpmovmskb r14d,xmm1
    0xf3, 0x45, 0x0f, 0xbc, 0xde,             // tag: tzcnt r11d,r14d
    0x0f, 0x82, 0x91, 0x01, 0x00, 0x00,       // jc next (no tags left)
    0x42, 0x39, 0x4c, 0xdb, 0x10,             // cmp [rbx+r11*8+16],ecx
    0x74, 0x07,                               // je original hit (eax group, r11d slot)
    0xc4, 0xc2, 0x08, 0xf3, 0xce,             // blsr r14d,r14d
    0xeb, 0xe7,                               // jmp tag
];

#[rustfmt::skip]
const NEXT: [u8; ORIGINAL_STEP.len()] = [
    0xff, 0xc0,                         // next: inc eax
    0x41, 0xff, 0xcd,                   // check: dec r13d
    0x0f, 0x88, 0x3f, 0xff, 0xff, 0xff, // js original epilogue (also covers zero groups)
    0xe9, 0x3f, 0xfe, 0xff, 0xff,       // jmp group
    0x90, 0x90,
];

/// # Safety
/// `at` is the supported build's view probe in the mapped image, before
/// the title starts. Both blocks and the intervening code share one page.
pub unsafe fn install(at: usize) -> Result<(), DetourError> {
    // SAFETY: the build table identifies this whole range.
    let old = unsafe { (at as *const [u8; LEN]).read() };
    if old[..ORIGINAL.len()] != ORIGINAL
        || old[STEP..] != ORIGINAL_STEP
        || old[EXIT..EXIT + EPILOGUE.len()] != EPILOGUE
    {
        return Err(DetourError::OtherCode(at));
    }
    // Both branches must change together. Preserve all intervening bytes
    // and let patch recheck the complete snapshot before a single write.
    let mut new = old;
    new[..PROBE.len()].copy_from_slice(&PROBE);
    new[STEP..].copy_from_slice(&NEXT);
    // SAFETY: both blocks are whole instructions and no thread runs them yet.
    unsafe { jaxe_loader::patch(at, &old, &new) }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc,
        VirtualFree, VirtualProtect,
    };

    fn fixture() -> [u8; LEN] {
        let mut bytes = [0xcc; LEN];
        bytes[..ORIGINAL.len()].copy_from_slice(&ORIGINAL);
        bytes[STEP..].copy_from_slice(&ORIGINAL_STEP);
        bytes[EXIT..EXIT + EPILOGUE.len()].copy_from_slice(&EPILOGUE);
        bytes
    }

    #[test]
    fn rejects_either_changed_block_or_a_changed_exit_before_writing() {
        for offset in [0, EXIT, LEN - 1] {
            let mut bytes = fixture();
            bytes[offset] ^= 1;
            let before = bytes;
            // SAFETY: private fixture with the full extent. The mismatch
            // must be detected before the loader changes page protection.
            let result = unsafe { install(bytes.as_mut_ptr() as usize) };
            assert!(matches!(result, Err(DetourError::OtherCode(_))));
            assert_eq!(bytes, before);
        }
    }

    #[test]
    fn native_probe_checks_collisions_wraps_and_terminates_on_a_full_miss() {
        if !is_x86_feature_detected!("avx2") || !is_x86_feature_detected!("bmi1") {
            return;
        }
        // Run the two installed blocks with synthetic groups and two leaf
        // returns in place of the title's hit and miss paths. The hit returns
        // group * 16 + slot, consuming the same registers as the title.
        let mut code = fixture();
        let hit = [0xc1, 0xe0, 4, 0x44, 0x09, 0xd8, 0xc3]; // shl eax,4 / or eax,r11d / ret
        code[PROBE.len()..PROBE.len() + hit.len()].copy_from_slice(&hit);
        // SAFETY: one private allocation, written before execution and
        // released only after the last call. Never execute the stock loop.
        unsafe {
            let page = VirtualAlloc(
                std::ptr::null(),
                LEN,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            assert!(!page.is_null());
            std::ptr::copy_nonoverlapping(code.as_ptr(), page.cast(), LEN);
            let mut old = 0;
            assert_ne!(VirtualProtect(page, LEN, PAGE_EXECUTE_READ, &mut old), 0);
            install(page as usize).unwrap();
            let miss = [0x83, 0xc8, 0xff, 0xc3]; // or eax,-1 / ret
            jaxe_loader::patch(page as usize + EXIT, &EPILOGUE[..miss.len()], &miss).unwrap();
            let probe = |groups: &[[u8; 144]], hash: u32, key: u32| {
                let mut result = hash;
                // The two leaf returns use no stack space. Save rbx, which
                // LLVM reserves, and declare the remaining scratch registers.
                std::arch::asm!(
                    "push rbx", "call r8", "pop rbx",
                    in("r8") page, in("rdx") groups.as_ptr(), in("ecx") key,
                    in("r10d") (groups.len() as u32).wrapping_sub(1),
                    inout("eax") result, out("r11") _, out("r13") _, out("r14") _,
                    out("xmm0") _, out("xmm1") _,
                );
                result
            };
            let mut groups = [[0x80; 144]; 4];
            let key = 0x1234_5678u32;
            let hash = (3 << 7) | 42;
            assert_eq!(probe(&[], hash, key), u32::MAX);
            assert_eq!(probe(&groups, hash, key), u32::MAX);
            groups[0][0] = 42;
            groups[0][16..20].copy_from_slice(&key.to_le_bytes());
            assert_eq!(probe(&groups[..1], hash, key), 0);
            assert_eq!(probe(&groups[..1], hash, key ^ (1 << 22)), u32::MAX);
            groups[0].fill(0x80);
            groups[3][0] = 42;
            groups[3][15] = 42;
            groups[3][136..140].copy_from_slice(&key.to_le_bytes());
            assert_eq!(probe(&groups, hash, key), 63);
            for group in &mut groups {
                group[..16].fill(42);
            }
            groups[3][136..140].fill(0);
            assert_eq!(probe(&groups, hash, key), u32::MAX);
            groups[2][16..20].copy_from_slice(&key.to_le_bytes());
            assert_eq!(probe(&groups, hash, key), 32);
            assert_ne!(VirtualFree(page, 0, MEM_RELEASE), 0);
        }
    }
}
