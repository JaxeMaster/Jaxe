//! Native operations are the oracle. Execute the checked, translated
//! copy through the Windows ABI and compare all stored bytes and MXCSR.
use super::*;

#[unsafe(naked)]
unsafe extern "system" fn halves(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "sub rsp,72",
        "mov r11,0x76543210",
        "mov r9,rcx",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm0,[rcx]",
        "vmovups [rsp+32],ymm1",
        "mov r8d,2",
        "cmp r8d,r11d",
        "vcvtph2ps ymm0,[r9+80]",
        "vmovups [rdx],ymm0",
        "vcvtph2ps xmm2,qword ptr [rcx+88]",
        "vmovups [rdx+32],ymm2",
        "vcvtph2ps xmm3,qword ptr [rcx+r8*4+1]",
        "vmovups [rdx+64],ymm3",
        "vcvtph2ps ymm4,[rsp+32]",
        "vmovups [rdx+96],ymm4",
        "vcvtph2ps ymm5,[rip+2f]",
        "vmovups [rdx+128],ymm5",
        "vcvtps2ph [rdx+160],ymm0,3",
        "vcvtps2ph [rdx+177],ymm1,4",
        "vcvtps2ph [rdx+r8*2+191],xmm1,0",
        "vcvtps2ph [rsp+32],ymm1,1",
        "vmovups ymm4,[rsp+32]",
        "vmovups [rdx+208],ymm4",
        "vcvtps2ph [rdx+512],ymm1,2",
        "vmovups xmm3,[rdx+512]",
        "vmovups [rdx+240],ymm3",
        "vcvtps2ph [rdx+520],xmm1,4",
        "vmovups [rdx+272],ymm0",
        "vmovups [rdx+304],ymm1",
        "mov [rdx+336],r11",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+344],eax",
        "add rsp,72",
        "vzeroupper",
        "ret",
        "2:",
        ".quad 0x7d00800138003c00,0x7c00ffff00008000",
        ".fill 48,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn lanes(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "sub rsp,72",
        "mov r11,0x23456789",
        "mov r9,rcx",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vmovups [rsp+32],ymm2",
        "mov eax,5",
        "cmp eax,r11d",
        "vpbroadcastw xmm3,word ptr [rcx+94]",
        "vmovups [rdx],ymm3",
        "vpbroadcastw ymm4,word ptr [rsp+56]",
        "vmovups [rdx+32],ymm4",
        "vpermd ymm0,ymm1,ymm0",
        "vmovups [rdx+64],ymm0",
        "vpmovzxdq ymm4,xmm4",
        "vmovups [rdx+96],ymm4",
        "vpmovzxdq ymm3,[rcx+80]",
        "vmovups [rdx+128],ymm3",
        "vpsrld ymm3,ymm3,23",
        "vmovups [rdx+160],ymm3",
        "vpsrlw ymm4,ymm4,4",
        "vmovups [rdx+192],ymm4",
        "vpsllvd xmm0,xmm0,xmm2",
        "vmovups [rdx+224],ymm0",
        "vpsrlvd xmm2,xmm1,xmm2",
        "vmovups [rdx+256],ymm2",
        "vpsllvd xmm1,xmm1,[rcx+80]",
        "vmovups [rdx+288],ymm1",
        "vpminud ymm4,ymm4,[rcx+64]",
        "vmovups [rdx+320],ymm4",
        "vpsrlvd xmm5,xmm3,[rip+2f]",
        "vmovups [rdx+352],ymm5",
        "movbe r10,[rcx+88]",
        "mov [rdx+384],r10",
        "movbe r9d,[r9]",
        "mov [rdx+392],r9",
        "movbe [rdx+526],ax",
        "mov [rdx+400],r11",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+408],eax",
        "mov r8,rcx",
        "mov ecx,5",
        "cmp rcx,5",
        "ja 3f",
        "vmovss xmm0,[r8]",
        "vmovss xmm1,[r8+4]",
        "vfmadd213ss xmm1,xmm0,[rsp+rcx*4+32]",
        "3:",
        "vmovups [rdx+416],ymm1",
        "add rsp,72",
        "vzeroupper",
        "ret",
        "2:",
        ".long 0,1,31,32",
        ".fill 48,1,0x90"
    )
}

pub(super) fn verify(base: usize, image: &crate::LoadedImage) {
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, MEM_RESERVE, VirtualAlloc, VirtualFree};
    verify_pairs(base, image);
    let copies = [
        (halves as Probe, translated(base, image, halves, 11)),
        (lanes as Probe, translated(base, image, lanes, 16)),
    ];
    if !(std::is_x86_feature_detected!("avx2")
        && std::is_x86_feature_detected!("f16c")
        && std::is_x86_feature_detected!("fma")
        && std::is_x86_feature_detected!("movbe"))
    {
        return;
    }
    // SAFETY: the two separate ranges end exactly at uncommitted pages.
    // Refuse the run if either committed page is unavailable.
    unsafe {
        let pages = VirtualAlloc(std::ptr::null(), 16384, MEM_RESERVE, PAGE_READWRITE);
        assert!(!pages.is_null());
        let target = pages.cast::<u8>().add(8192).cast();
        for p in [pages, target] {
            assert_eq!(VirtualAlloc(p, 4096, MEM_COMMIT, PAGE_READWRITE), p);
        }
        let input = pages.cast::<u32>().add(1024 - 24);
        let edge = target.cast::<u32>().add(1024 - 132);
        let mut seed = 0x4513u32;
        for n in 0..2048 {
            let mut data: [u32; 24] = std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed
            });
            for k in 0..2 {
                data[k] = (data[k] & 0x807fffff) | 0x3f800000;
            }
            let counts = [0u32, 1, 7, 15, 16, 30, 31, 32, 33, 255, 1 << 31, u32::MAX];
            for j in 0..8 {
                data[16 + j] = counts[(n + j) % counts.len()];
            }
            if n % 4 == 0 {
                data[16..].copy_from_slice(&[
                    0x80000001, 0x7fff7c00, 0xfc007c01, 0x038003ff, 0xffff8000, 0x7d007bff,
                    0x3c00bc00, 0x04008001,
                ]);
            }
            data[21] = 0x3f800123;
            std::ptr::copy_nonoverlapping(data.as_ptr(), input, 24);
            for (native, copy) in copies {
                let ctrl = 0x1f84 | ((n as u32 & 3) << 13) | if n & 4 == 0 { 0 } else { 0x8040 };
                assert_eq!(
                    run(copy, &data, ctrl),
                    run(native, &data, ctrl),
                    "operands {n}"
                );
                let mut reference = [0xababababu32; 132];
                native(input, reference.as_mut_ptr());
                edge.write_bytes(0xab, 132);
                copy(input, edge);
                assert_eq!(
                    std::slice::from_raw_parts(edge, 132),
                    reference,
                    "guard {n}"
                );
                assert_eq!(std::slice::from_raw_parts(input, 24), data);
            }
        }
        assert_ne!(VirtualFree(pages, 0, MEM_RELEASE), 0);
    }
    eprintln!(
        "4096 native operand comparisons plus 4096 checks at protected input and output boundaries"
    );
}

// Branch target after the short comparison must remain an entry.
// Include a real AVX store immediately following a second packed add.
#[unsafe(naked)]
unsafe extern "system" fn pairs(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "push rdi",
        "push rsi",
        "push r12",
        "mov rdi,rdx",
        "lea rsi,[rdi-448]",
        "mov r8,rcx",
        "vmovups ymm0,[rcx]",
        "vmovups ymm3,[rcx+32]",
        "xor ecx,ecx",
        "vpcmpeqd ymm5,ymm5,ymm5",
        "vmovups [rdi],ymm5",
        "mov [rdi+32],ecx",
        "pushfq",
        "pop rax",
        "and eax,0x8c5",
        "mov [rdi+36],eax",
        "mov edx,16",
        "vpaddd ymm1,ymm0,ymm3",
        "vmovdqu [rdi+rdx*4],ymm0",
        "vmovups [rdi+96],ymm1",
        "vpcmpeqd ymm0,ymm0,ymm0",
        "vmovdqu [rsi+704],ymm0",
        "mov r12d,[r8+4]",
        "mov edx,[r8]",
        "lea r12d,[r12+rdx+16]",
        "lzcnt edx,edx",
        "mov [rdi+128],r12d",
        "mov [rdi+132],edx",
        "pushfq",
        "pop rax",
        "and eax,0x41",
        "mov [rdi+136],eax",
        "mov rcx,r8",
        "vpcmpeqd ymm0,ymm0,ymm0",
        "vpxor ymm1,ymm0,[rcx+16]",
        "vmovups [rdi+144],ymm1",
        "pop r12",
        "pop rsi",
        "pop rdi",
        "vzeroupper",
        "ret",
        ".fill 48,1,0x90"
    )
}

fn verify_pairs(base: usize, image: &crate::LoadedImage) {
    let source = pairs as *const () as usize;
    let at = image.base() + (source - base);
    let mut before = [0u8; 192];
    read_checked(source as u64, &mut before).unwrap();
    let ops: Vec<_> = Decoder::new(64, &before, DecoderOptions::NONE)
        .into_iter()
        .take_while(|op| op.mnemonic() != Mnemonic::Ret)
        .collect();
    let mut seen = 0;
    for ab in ops.windows(2) {
        use Mnemonic::*;
        let (rva, short) = match (ab[0].mnemonic(), ab[1].mnemonic()) {
            (Xor, Vpcmpeqd) => (0x4d9fedc, 1),
            (Vpaddd, Vmovdqu) => (0x537b668, 0),
            (Vpcmpeqd, Vmovdqu) => (0x4fb102, 0),
            (Lea, Lzcnt) => (0x1886e, 1),
            (Vpcmpeqd, Vpxor) => (0x4e4cb00, 0),
            _ => continue,
        };
        let start = ab[0].ip() as usize;
        let end = ab[1].next_ip() as usize;
        let mut live = vec![0; end - start];
        read_checked((at + start) as u64, &mut live).unwrap();
        let delta = ab[short].ip() as u32 - start as u32;
        // SAFETY: private unstarted copy, exact pair bounds and no interior entry.
        unsafe {
            functions::tests::install_loading_pair(
                at + start,
                rva - delta,
                &before[start..end],
                &live,
            )
        };
        read_checked((at + start) as u64, &mut live).unwrap();
        assert_eq!(live[0], 0xe8);
        assert!(live[5..].iter().all(|&x| x == 0x90));
        seen += 1;
    }
    assert_eq!(seen, 5);
    if !std::is_x86_feature_detected!("avx2") || !std::is_x86_feature_detected!("lzcnt") {
        return;
    }
    // SAFETY: only complete pairs changed, original ABI preserved.
    let translated = unsafe { std::mem::transmute::<usize, Probe>(at) };
    for n in 0..256u32 {
        let data = std::array::from_fn(|k| (n.wrapping_mul(65537) + k as u32).rotate_left(n));
        assert_eq!(run(translated, &data, 0x1f80), run(pairs, &data, 0x1f80));
    }
    eprintln!("256 native comparisons over five checked instruction pairs");
}
