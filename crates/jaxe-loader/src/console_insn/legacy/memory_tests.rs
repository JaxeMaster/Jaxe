//! Run both copies on the same buffers in the isolated Windows child.
use super::*;

#[unsafe(naked)]
unsafe extern "system" fn reads_and_math(_in: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "sub rsp,40",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vmovups ymm3,[rcx+16]",
        "vmovups [rsp],ymm2",
        "mov r9,22",
        "mov r11,0x76543210",
        "cmp r9,r11",
        "vfmadd213sd xmm0,xmm1,[rcx+r9*4]",
        "vmovups [rdx],ymm0",
        "vmovups [rdx+32],ymm2",
        "vfmadd132ss xmm1,xmm0,[rip+2f]",
        "vmovups [rdx+64],ymm1",
        "vfnmadd231ss xmm2,xmm2,[rcx+92]",
        "vmovups [rdx+96],ymm2",
        "vfmadd231ps ymm3,ymm1,[rcx+64]",
        "vmovups [rdx+128],ymm3",
        "vfmaddsub132pd xmm0,xmm0,[rcx+80]",
        "vmovups [rdx+160],ymm0",
        "vfmsub213pd ymm3,ymm2,[rsp]",
        "vmovups [rdx+192],ymm3",
        "vpbroadcastb xmm0,byte ptr [rcx+95]",
        "vmovups [rdx+224],ymm0",
        "vpbroadcastd xmm1,dword ptr [rcx+92]",
        "vmovups [rdx+256],ymm1",
        "vpbroadcastq xmm2,qword ptr [rcx+88]",
        "vmovups [rdx+288],ymm2",
        "vpbroadcastb ymm3,byte ptr [rip+2f]",
        "vmovups [rdx+320],ymm3",
        "mov [rdx+352],r11",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+360],rax",
        "add rsp,40",
        "vzeroupper",
        "ret",
        "2:",
        ".long 0x3f800003",
        ".fill 48,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn integer_ops(_in: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "push rsi",
        "sub rsp,64",
        "mov r8,rdx",
        "mov r9,rcx",
        "mov rsi,[r9]",
        "mov rdx,[r9+8]",
        "mov rcx,[r9+16]",
        "mov r11,0x345678",
        "cmp rcx,rdx",
        "mulx rax,rax,rcx",
        "mov [r8],rax",
        "mulx r10,rdx,rdx",
        "mov [r8+16],r10",
        "mov [r8+24],rdx",
        "mulx edx,eax,eax",
        "mov [r8+32],rax",
        "mov [r8+40],rdx",
        "mulx rcx,r10,rcx",
        "mov [r8+48],rcx",
        "mov [r8+56],r10",
        "mov [rsp+32],rsi",
        "shrx r10,[rsp+32],rsi",
        "mov [r8+64],r10",
        "movbe [rsp+44],ecx",
        "mov eax,[rsp+44]",
        "mov [r8+72],rax",
        "mov rcx,r8",
        "mov r10,0",
        "movbe [rcx+r10+8],rsi",
        "mov [r8+80],rsi",
        "mov [r8+88],r11",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [r8+96],rax",
        "mov rax,r9",
        "bzhi rax,[rax+88],rsi",
        "mov [r8+104],rax",
        "pushfq",
        "pop rax",
        "and eax,0x8c1",
        "mov [r8+112],rax",
        "mov r10d,0x1007",
        "mov rdx,84",
        "bextr r11d,[r9+rdx+8],r10d",
        "mov [r8+120],r11",
        "pushfq",
        "pop rax",
        "and eax,0x841",
        "mov [r8+128],rax",
        "bzhi r10,[rip+2f],r10",
        "mov [r8+136],r10",
        "add rsp,64",
        "pop rsi",
        "ret",
        "2:",
        ".quad 0x1234567812345678",
        ".fill 48,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn sums(_in: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "vmovups ymm1,[rcx]",
        "vmovups ymm0,[rcx+32]",
        "lea rax,[rcx+64]",
        "vinsertf128 ymm0,ymm1,xmm0,1",
        "vpaddd ymm0,ymm0,[rax]",
        "vmovups [rdx],ymm0",
        "vpunpcklbw ymm2,ymm0,ymm1",
        "vpunpckhbw ymm3,ymm0,ymm1",
        "vpaddw ymm3,ymm3,ymm2",
        "vpsadbw ymm2,ymm2,ymm1",
        "vpmaddwd ymm0,ymm0,ymm1",
        "vpaddd ymm1,ymm1,ymm2",
        "vmovups [rdx+32],ymm1",
        "vmovups [rdx+64],ymm2",
        "vmovups [rdx+96],ymm3",
        "vmovups [rdx+128],ymm0",
        "vzeroupper",
        "ret",
        ".fill 48,1,0x90"
    )
}

fn translated_sums(base: usize, image: &crate::LoadedImage) -> Probe {
    let source = sums as *const () as usize;
    let at = image.base() + (source - base);
    let mut bytes = [0; 160];
    read_checked(at as u64, &mut bytes).unwrap();
    let instr: Vec<_> = Decoder::new(64, &bytes, DecoderOptions::NONE)
        .into_iter()
        .take_while(|i| i.mnemonic() != Mnemonic::Ret)
        .collect();
    let pair = instr[3].ip() as usize..instr[5].ip() as usize;
    let region = instr[6].ip() as usize..instr[12].ip() as usize;
    let begin = at + pair.start;
    let op = memory::add_pair(&bytes[pair.clone()], begin).unwrap();
    let mut plan = memory::Plan::default();
    plan.record(begin, &bytes[pair], &op);
    // SAFETY: straight-line register pairs in the private test image.
    unsafe {
        assert_eq!(
            vector_native::translate(
                at + region.start,
                &bytes[region.clone()],
                &[0..region.len()]
            ),
            [0, 3]
        );
        assert_eq!(plan.install(), (1, 0));
        std::mem::transmute::<usize, Probe>(at)
    }
}

// Input ends at a guard page. Check exact reads, aliased ANDN flags,
// and upper-lane sources with data chosen independently in every lane.
#[unsafe(naked)]
unsafe extern "system" fn loading_ops(_input: *const u32, _output: *mut u32) {
    std::arch::naked_asm!(
        "push rbp",
        "sub rsp,32",
        "vmovups [rsp],xmm8",
        "mov r11,[rcx+8]",
        "mov r10,[rcx]",
        "mov [rsp+24],r11",
        "mov ebp,[rcx]",
        "andn ebp,ebp,[rcx+48]",
        "mov [rdx],rbp",
        "pushfq",
        "pop rax",
        "and eax,0x8c1",
        "mov [rdx+8],rax",
        "mov r9d,23",
        "andn r11d,r10d,[rcx+r9*4]",
        "mov [rdx+16],r11",
        "mov [rdx+24],r10",
        "andn r10,r11,[rsp+24]",
        "mov [rdx+32],r10",
        "lea rax,[rcx+88]",
        "andn rax,r10,[rax]",
        "mov [rdx+40],rax",
        "pushfq",
        "pop rax",
        "and eax,0x8c1",
        "mov [rdx+48],rax",
        "mov r8,rcx",
        "mov rcx,[r8+16]",
        "lea rax,[rdx+56]",
        "movbe [rax],rcx",
        "mov [rdx+64],rcx",
        "mov [rdx+72],r11",
        "mov rcx,r8",
        "vmovups ymm8,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+16]",
        "vpshufhw ymm8,ymm8,0x84",
        "vmovups [rdx+80],ymm8",
        "vpsrad ymm0,ymm1,16",
        "vmovups [rdx+112],ymm0",
        "vpaddq ymm0,ymm0,[rcx+64]",
        "vmovups [rdx+144],ymm0",
        "vpcmpeqq ymm3,ymm1,[rcx+64]",
        "vmovups [rdx+176],ymm3",
        "vpmovzxbd ymm1,xmm1",
        "vmovups [rdx+208],ymm1",
        "vpmovsxbq ymm4,[rcx+92]",
        "vmovups [rdx+240],ymm4",
        "vpmovsxbq ymm5,[rip+2f]",
        "vmovups [rdx+272],ymm5",
        "vmovups [rdx+304],ymm2",
        "vmovups [rdx+336],ymm0",
        "vmovups xmm8,[rsp]",
        "add rsp,32",
        "pop rbp",
        "vzeroupper",
        "ret",
        "2:",
        ".long 0x80ff7f01",
        ".fill 48,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn loading_pairs(_input: *const u32, _output: *mut u32) {
    std::arch::naked_asm!(
        "push rbp",
        "mov ebp,[rcx]",
        "mov eax,[rcx+8]",
        "mov r8,rcx",
        "tzcnt ecx,ebp",
        "shl eax,4",
        "mov [rdx],rax",
        "mov [rdx+8],rcx",
        "vmovups ymm1,[r8]",
        "vmovups ymm2,[r8+32]",
        "vmovups ymm3,[r8+64]",
        "vpcmpgtq ymm3,ymm3,ymm1",
        "vpackssdw ymm3,ymm3,ymm2",
        "vmovups [rdx+16],ymm3",
        "vmovups [rdx+48],ymm2",
        "pop rbp",
        "vzeroupper",
        "ret",
        ".fill 48,1,0x90"
    )
}

fn translated_pairs(base: usize, image: &crate::LoadedImage) -> Probe {
    let source = loading_pairs as *const () as usize;
    let at = image.base() + (source - base);
    let mut before = [0; 128];
    read_checked(source as u64, &mut before).unwrap();
    let ops: Vec<_> = Decoder::new(64, &before, DecoderOptions::NONE)
        .into_iter()
        .take_while(|i| i.mnemonic() != Mnemonic::Ret)
        .collect();
    for (m, rva) in [
        (Mnemonic::Tzcnt, 0x2b7732c),
        (Mnemonic::Vpcmpgtq, 0x4e5f1a6),
    ] {
        let n = ops.iter().position(|op| op.mnemonic() == m).unwrap();
        let range = ops[n].ip() as usize..ops[n + 1].next_ip() as usize;
        let mut live = vec![0; range.len()];
        let begin = at + range.start;
        read_checked(begin as u64, &mut live).unwrap();
        // SAFETY: two complete operations in the isolated copy. The test
        // selects the verified pair rule without entering the real image.
        unsafe { functions::tests::install_loading_pair(begin, rva, &before[range], &live) };
        read_checked(begin as u64, &mut live).unwrap();
        assert_eq!(live[0], 0xe8);
        assert!(live[5..].iter().all(|v| *v == 0x90));
    }
    // SAFETY: verified test leaf with the native signature.
    unsafe { std::mem::transmute::<usize, Probe>(at) }
}

pub(super) fn verify(base: usize, image: &crate::LoadedImage) {
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, MEM_RESERVE, VirtualAlloc, VirtualFree};
    if !functions::memory_ops() {
        return;
    }
    let mut checks = vec![
        (
            reads_and_math as Probe,
            translated(base, image, reads_and_math, 10),
        ),
        (
            integer_ops as Probe,
            translated(base, image, integer_ops, 10),
        ),
        (sums as Probe, translated_sums(base, image)),
    ];
    if functions::loops() {
        checks.push((
            loading_ops as Probe,
            translated(base, image, loading_ops, 12),
        ));
        checks.push((loading_pairs as Probe, translated_pairs(base, image)));
    }
    if !(std::is_x86_feature_detected!("fma")
        && std::is_x86_feature_detected!("avx2")
        && std::is_x86_feature_detected!("movbe")
        && std::is_x86_feature_detected!("bmi1")
        && std::is_x86_feature_detected!("bmi2"))
    {
        return;
    }
    // SAFETY: exactly 96 readable bytes before the inaccessible page.
    unsafe {
        let pages = VirtualAlloc(std::ptr::null(), 8192, MEM_RESERVE, PAGE_READWRITE);
        assert!(!pages.is_null());
        assert_eq!(VirtualAlloc(pages, 4096, MEM_COMMIT, PAGE_READWRITE), pages);
        let edge = pages.cast::<u32>().add(1024 - 24);
        let mut seed = 1731u32;
        for i in 0..1024 {
            let mut input: [u32; 24] = std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed & 0x807fffff) | ((120 + (seed >> 24) % 14) << 23)
            });
            if i == 0 {
                for (idx, v) in [(0, 1.0 + f64::EPSILON), (8, 1.0 - f64::EPSILON), (22, -1.0)] {
                    input[idx] = v.to_bits() as u32;
                    input[idx + 1] = (v.to_bits() >> 32) as u32;
                }
            }
            if i == 1 {
                // A finite double whose low word becomes a signaling NaN
                // when the next operation consumes it as a single.
                input[0] = 0;
                input[1] = 0;
                input[22] = 0x7f8111ab;
                input[23] = 0x3ff00000;
            }
            if i == 2 {
                input.fill(0);
            }
            std::ptr::copy_nonoverlapping(input.as_ptr(), edge, 24);
            for (n, (native, generated)) in checks.iter().enumerate() {
                let mut expected = [0xababababu32; 128];
                let mut actual = expected;
                native(edge, expected.as_mut_ptr());
                generated(edge, actual.as_mut_ptr());
                assert_eq!(actual, expected, "probe {n} input {i}");
            }
        }
        assert_ne!(VirtualFree(pages, 0, MEM_RELEASE), 0);
    }
    eprintln!(
        "{} memory comparisons with guard page, alias, flags and scratch controls",
        checks.len() * 1024
    );
}

#[test]
fn software_results_quiet_signaling_nans_and_preserve_signed_zero() {
    let mut saved = 0u32;
    let mut status = 0u32;
    let control = 0x1f80u32;
    // SAFETY: use masked traps for this test and restore the caller's
    // control word before assertions.
    let (a, b);
    unsafe {
        std::arch::asm!("stmxcsr [{}]","ldmxcsr [{}]",in(reg)&mut saved,in(reg)&control,options(nostack));
        a = super::super::wide::lane([0xff81_11ab, 0x3f80_0000, 0], 1 << 31, 0, true);
        b = fp::translated::<52, 11>([0x7ff0_0000_0000_2142, 0, 0], true, false);
        std::arch::asm!("stmxcsr [{}]","ldmxcsr [{}]",in(reg)&mut status,in(reg)&saved,options(nostack));
    }
    assert_eq!(a, 0xffc1_11ab);
    assert_eq!(b, 0x7ff8_0000_0000_2142);
    assert_ne!(status & 1, 0);
    assert_eq!(
        super::super::wide::lane([1, 0xbf00_0000, 0], 0, 0, false),
        (-0f32).to_bits()
    );
    assert_eq!(
        fp::translated::<52, 11>([1, (-0.5f64).to_bits(), 0], false, false),
        (-0f64).to_bits()
    );
}
