use super::*;

// Isolated assembly functions. Only their unstarted test image copies
// receive patches. All input and output buffers are private to the test.
#[unsafe(naked)]
unsafe extern "system" fn lanes(_input: *const u32, _out: *mut u8) {
    std::arch::naked_asm!(
        "sub rsp,40",
        "vmovups [rsp],xmm8",
        "vmovups [rsp+16],xmm9",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vmovups ymm8,ymm0",
        "vmovups ymm9,ymm1",
        "mov eax,0x80000000",
        "add eax,eax",
        "vpcmpeqq ymm8,ymm8,ymm9",
        "vmovups [rdx],ymm8",
        "vpcmpgtq ymm9,ymm0,ymm9",
        "vmovups [rdx+32],ymm9",
        "vpbroadcastq ymm8,xmm8",
        "vmovups [rdx+64],ymm8",
        "vpbroadcastq xmm9,xmm2",
        "vmovups [rdx+96],ymm9",
        "vpackssdw ymm8,ymm2,ymm8",
        "vmovups [rdx+128],ymm8",
        "vmovups ymm3,ymm0",
        "vpackssdw ymm3,ymm3,ymm1",
        "vxorpd ymm3,ymm3,ymm2",
        "vmovups [rdx+160],ymm3",
        "vpmovzxwd ymm3,xmm3",
        "vmovups [rdx+192],ymm3",
        "vpslld ymm3,ymm3,31",
        "vmovups [rdx+224],ymm3",
        "vpsubq ymm8,ymm1,ymm0",
        "vmovd eax,xmm3",
        "vmovups [rdx+256],ymm8",
        "mov [rdx+288],rax",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+296],rax",
        "mov rax,2",
        "vpaddq ymm0,ymm0,ymm1",
        "add rax,-4",
        "mov [rdx+304],rax",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+312],rax",
        "vmovups [rdx+320],ymm0",
        "vmovups [rdx+352],ymm1",
        "vmovups [rdx+384],ymm2",
        "vmovups xmm8,[rsp]",
        "vmovups xmm9,[rsp+16]",
        "vzeroupper",
        "add rsp,40",
        "ret",
        ".fill 320,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn masked(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vpmaskmovd [rdx],ymm1,ymm0",
        "vzeroupper",
        "ret",
        ".fill 320,1,0x90"
    )
}

// Short pack before and after translated instructions, a register-based
// LEA before a pack, and a cross-lane shuffle with both alias patterns.
#[unsafe(naked)]
unsafe extern "system" fn packed(_input: *const u32, _out: *mut u8) {
    std::arch::naked_asm!(
        "sub rsp,24",
        "vmovups [rsp],xmm12",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "mov r9d,7",
        "mov r10d,3",
        "cmp r10d,r9d",
        "vpermq ymm12,ymm0,0xd8",
        "vmovups [rdx],ymm12",
        "vpermq ymm12,ymm12,0xd8",
        "vmovups [rdx+32],ymm12",
        "vpackssdw ymm4,ymm0,ymm1",
        "vpcmpeqq ymm3,ymm0,ymm2",
        "vmovups [rdx+64],ymm4",
        "vmovups [rdx+96],ymm3",
        "vpcmpgtq ymm3,ymm1,ymm0",
        "vpackssdw ymm3,ymm4,ymm3",
        "vmovups [rdx+128],ymm3",
        "vpacksswb ymm0,ymm1,ymm0",
        "vpermq ymm5,ymm0,0xd8",
        "vmovups [rdx+160],ymm0",
        "vmovups [rdx+192],ymm5",
        "lea rax,[r9+r10+0x1f]",
        "vpackssdw ymm4,ymm4,ymm1",
        "vmovups [rdx+224],ymm4",
        "mov [rdx+256],rax",
        "vxorpd ymm3,ymm0,ymm1",
        "vpacksswb ymm2,ymm3,ymm2",
        "vmovups [rdx+264],ymm2",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+296],rax",
        "vmovups [rdx+304],ymm1",
        "vmovups [rdx+336],ymm12",
        "vmovups xmm12,[rsp]",
        "vzeroupper",
        "add rsp,24",
        "ret",
        ".fill 320,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn masked_qword(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "mov eax,1",
        "vpmaskmovq [rdx+rax*8-8],ymm1,ymm0",
        "vzeroupper",
        "ret",
        ".fill 320,1,0x90"
    )
}

// Never executed. One short operation has a branch into its proposed
// successor. The next one has a memory operand. Neither may be moved.
#[unsafe(naked)]
unsafe extern "system" fn unsupported() {
    std::arch::naked_asm!(
        "jmp 2f",
        "vpaddq ymm0,ymm0,ymm1",
        "2:",
        "add rax,-4",
        "vpcmpeqq ymm2,ymm1,[rcx]",
        "vpermq ymm0,[rdx],0x1b",
        "vpermq ymm0,[rcx],0xd8",
        "lea rax,[rsp+24]",
        "vpackssdw ymm2,ymm0,ymm1",
        "vmovups [rdx],ymm2",
        "jmp 3f",
        "lea rax,[r9+r10+0x1f]",
        "3:",
        "vpackssdw ymm2,ymm0,ymm1",
        "vmovups [rdx],ymm2",
        "ret",
        ".fill 320,1,0x90"
    )
}

fn install_copy(ip: usize, expected: [usize; 2]) {
    let mut buffer = [0; 320];
    read_checked(ip as u64, &mut buffer).unwrap();
    let end = Decoder::new(64, &buffer, DecoderOptions::NONE)
        .into_iter()
        .find(|i| i.mnemonic() == Mnemonic::Ret)
        .unwrap()
        .next_ip() as usize;
    let code = &buffer[..end];
    let mut wrong = code.to_vec();
    wrong[end - 1] ^= 1;
    // SAFETY: private mapping of the self-contained functions above.
    unsafe {
        assert_eq!(vector_native::translate(ip, &wrong, &[0..end]), [0, 0]);
        assert_eq!(vector_native::translate(ip, code, &[0..end]), expected);
        assert_eq!(vector_native::translate(ip, code, &[0..end]), [0, 0]);
    }
    if expected == [0, 0] {
        let mut unchanged = vec![0; end];
        read_checked(ip as u64, &mut unchanged).unwrap();
        assert_eq!(unchanged, code);
        return;
    }
    read_checked(ip as u64, &mut buffer).unwrap();
    for op in Decoder::new(64, &buffer[..end], DecoderOptions::NONE) {
        assert!(
            !op.is_invalid() && !op.cpuid_features().contains(&CpuidFeature::AVX2),
            "{op:?}"
        );
        if op.is_call_near() {
            let target = ip.wrapping_add(op.near_branch_target() as usize);
            let mut slot = vec![0; 144.min(4096 - target % 4096)];
            read_checked(target as u64, &mut slot).unwrap();
            let mut returned = false;
            for step in Decoder::new(64, &slot, DecoderOptions::NONE) {
                assert!(
                    !step.is_invalid() && !step.cpuid_features().contains(&CpuidFeature::AVX2),
                    "{step:?}"
                );
                if step.mnemonic() == Mnemonic::Ret {
                    returned = true;
                    break;
                }
            }
            assert!(returned);
        }
    }
}

pub(super) fn verify(base: usize, image: &crate::LoadedImage) {
    let copy = |ptr: usize| image.base() + (ptr - base);
    let at = copy(lanes as *const () as usize);
    let store = copy(masked as *const () as usize);
    install_copy(copy(unsupported as *const () as usize), [0, 0]);
    install_copy(at, [0, 10]);
    install_copy(store, [1, 0]);
    let extra = copy(packed as *const () as usize);
    let qwords = copy(masked_qword as *const () as usize);
    install_copy(extra, [0, 7]);
    install_copy(qwords, [1, 0]);
    // SAFETY: verified test leaves with their original ABI.
    let translated: unsafe extern "system" fn(*const u32, *mut u8) =
        unsafe { std::mem::transmute(at) };
    let write: unsafe extern "system" fn(*const u32, *mut u32) =
        unsafe { std::mem::transmute(store) };
    let expanded: unsafe extern "system" fn(*const u32, *mut u8) =
        unsafe { std::mem::transmute(extra) };
    let write_qword: unsafe extern "system" fn(*const u32, *mut u32) =
        unsafe { std::mem::transmute(qwords) };
    let mut input = [0u32; 24];
    let mut seed = 31u32;
    for bits in 0..256 {
        for v in &mut input {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = seed;
        }
        for i in 0..8 {
            input[i + 8] = (input[i + 8] & 0x7fff_ffff) | (((bits >> i) & 1) << 31);
        }
        let mut out = [0x1234_5678; 10];
        // SAFETY: one sentinel on either side of the eight store lanes.
        unsafe { write(input.as_ptr(), out.as_mut_ptr().add(1)) };
        assert_eq!(out[0], 0x1234_5678);
        assert_eq!(out[9], 0x1234_5678);
        for i in 0..8 {
            assert_eq!(
                out[1 + i],
                if bits & (1 << i) != 0 {
                    input[i]
                } else {
                    0x1234_5678
                }
            );
        }
        // The high bit of the upper dword chooses both halves. Vary
        // the lower sign bit independently to catch a dword store.
        out.fill(0x1234_5678);
        unsafe { write_qword(input.as_ptr(), out.as_mut_ptr().add(1)) };
        assert_eq!(out[0], 0x1234_5678);
        assert_eq!(out[9], 0x1234_5678);
        for i in 0..8 {
            assert_eq!(
                out[i + 1],
                if bits & (1 << (i | 1)) != 0 {
                    input[i]
                } else {
                    0x1234_5678
                }
            );
        }
        if bits % 2 == 0 {
            input.copy_within(0..4, 8);
        }
        let mut values = [0u8; 368];
        // SAFETY: packed writes 368 bytes, reads 96 and uses no imports.
        unsafe { expanded(input.as_ptr(), values.as_mut_ptr()) };
        for (i, j) in [0, 2, 1, 3].into_iter().enumerate() {
            assert_eq!(&values[8 * i..8 * i + 8], &values[32 + 8 * j..40 + 8 * j]);
        }
        assert_eq!(u64::from_le_bytes(values[256..264].try_into().unwrap()), 41);
        if std::is_x86_feature_detected!("avx2") {
            let mut reference = [0u8; 368];
            unsafe { packed(input.as_ptr(), reference.as_mut_ptr()) };
            assert_eq!(values, reference, "packed case {bits}");
        }
        let mut actual = [0u8; 416];
        // SAFETY: the assembly writes precisely within the 416-byte result.
        unsafe { translated(input.as_ptr(), actual.as_mut_ptr()) };
        if std::is_x86_feature_detected!("avx2") {
            let mut reference = [0u8; 416];
            unsafe { lanes(input.as_ptr(), reference.as_mut_ptr()) };
            assert_eq!(actual, reference, "case {bits}");
        }
    }
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, MEM_RESERVE, VirtualAlloc, VirtualFree};
    // SAFETY: commit only the first page. All selected lanes fit. The
    // uncommitted second page must remain untouched, even for an empty mask.
    unsafe {
        let pages = VirtualAlloc(std::ptr::null(), 8192, MEM_RESERVE, PAGE_READWRITE);
        assert!(!pages.is_null());
        assert_eq!(VirtualAlloc(pages, 4096, MEM_COMMIT, PAGE_READWRITE), pages);
        let edge = pages.cast::<u32>().add(1024);
        for n in 0..=8 {
            input[8..16].fill(0);
            input[8..8 + n].fill(u32::MAX);
            write(input.as_ptr(), edge.sub(n));
            assert_eq!(std::slice::from_raw_parts(edge.sub(n), n), &input[..n]);
        }
        for n in 0..=4 {
            input[8..16].fill(0);
            input[8..8 + 2 * n].fill(u32::MAX);
            write_qword(input.as_ptr(), edge.sub(2 * n));
            assert_eq!(
                std::slice::from_raw_parts(edge.sub(2 * n), 2 * n),
                &input[..2 * n]
            );
        }
        assert_ne!(VirtualFree(pages, 0, MEM_RELEASE), 0);
    }
    eprintln!("256 vector and packed cases, 256 dword and qword masks, 14 page boundaries");
}
