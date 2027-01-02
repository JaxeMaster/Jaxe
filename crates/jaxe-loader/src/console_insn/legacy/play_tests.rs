//! Native reference for the Windows loader's gameplay rewrites.
//! The parent supplies protected pages immediately after both buffers.
use super::*;

#[unsafe(naked)]
unsafe extern "system" fn play(_input: *const u32, _output: *mut u32) {
    std::arch::naked_asm!(
        "push r12",
        "push r13",
        "sub rsp,24",
        "vmovups [rsp],xmm8",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "mov rax,[rcx]",
        "cmp rax,23",
        "rorx rax,qword ptr [rcx+88],33",
        "mov [rdx],rax",
        "mov r9,rcx",
        "rorx r9d,dword ptr [r9+92],15",
        "mov [rdx+8],r9",
        "vpmovsxdq ymm8,xmm0",
        "vmovups [rdx+16],ymm8",
        "vpmovsxbw ymm8,xmm1",
        "vmovups [rdx+48],ymm8",
        "vpminsd ymm8,ymm8,ymm0",
        "vmovups [rdx+80],ymm8",
        "vpmaxsd ymm8,ymm1,ymm8",
        "vmovups [rdx+112],ymm8",
        "vpblendw ymm8,ymm8,[rcx+64],0xa5",
        "vmovups [rdx+144],ymm8",
        "vpblendw ymm1,ymm0,ymm1,0x33",
        "vmovups [rdx+176],ymm1",
        "vpackusdw ymm8,ymm1,ymm8",
        "vmovups [rdx+208],ymm8",
        "vpackuswb ymm8,ymm0,ymm8",
        "vmovups [rdx+240],ymm8",
        "vpsrlvd ymm8,ymm1,ymm2",
        "vmovups [rdx+272],ymm8",
        "vpsllvd ymm2,ymm0,ymm2",
        "vmovups [rdx+304],ymm2",
        "vmovups ymm2,[rcx+64]",
        "vpsrlvq ymm0,ymm0,ymm2",
        "vmovups [rdx+336],ymm0",
        "vpsllvq xmm1,xmm1,[rcx+80]",
        "vmovups [rdx+368],ymm1",
        "vmovups [rdx+400],ymm2",
        "vmovups [rdx+432],ymm8",
        "mov r9,0x1234abcd1234abcd",
        "mov r11,[rcx]",
        "mov r10,[rcx+8]",
        "lea rax,[rdx+512]",
        "movbe [rax],r11",
        "movbe [rax+8],r10",
        "mov r13d,[rcx+16]",
        "lea r12,[rdx+508]",
        "movbe [r12],r13d",
        "mov [rdx+464],r9",
        "mov [rdx+472],r10",
        "mov [rdx+480],r11",
        "mov [rdx+488],r13",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+496],eax",
        "vmovups xmm8,[rsp]",
        "add rsp,24",
        "pop r13",
        "pop r12",
        "vzeroupper",
        "ret",
        ".fill 48,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn pairs(_input: *const u32, _output: *mut u32) {
    std::arch::naked_asm!(
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "mov r8,[rcx+64]",
        "vpcmpeqd ymm4,ymm4,ymm4",
        "vmovq xmm0,r8",
        "vmovups [rdx],ymm4",
        "vmovups [rdx+32],ymm0",
        "vpcmpeqd ymm2,ymm2,ymm2",
        "vtestps ymm0,ymm2",
        "pushfq",
        "pop rax",
        "and eax,0x41",
        "mov [rdx+64],eax",
        "vpbroadcastd xmm1,[rip+2f]",
        "vpcmpeqd ymm5,ymm5,ymm5",
        "vmovups [rdx+72],ymm1",
        "vmovups [rdx+104],ymm5",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm0,[rcx]",
        "vpackssdw ymm1,ymm1,ymm0",
        "vextracti128 xmm1,ymm1,1",
        "vmovups [rdx+136],ymm1",
        "vpxor ymm2,ymm1,ymm0",
        "vpsubq ymm3,ymm2,ymm0",
        "vmovups [rdx+168],ymm2",
        "vmovups [rdx+200],ymm3",
        "mov eax,[rcx]",
        "and eax,31",
        "tzcnt r9d,eax",
        "mov [rdx+232],r9d",
        "vzeroupper",
        "ret",
        "2:",
        ".long 0xff800123",
        ".fill 48,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn playback(_input: *const u32, _output: *mut u32) {
    std::arch::naked_asm!(
        "push rsi",
        "sub rsp,48",
        "mov r11,[rcx+8]",
        "mov eax,[rcx]",
        "mov [rsp+32],eax",
        "blsr eax,[rsp+32]",
        "mov [rdx],rax",
        "pushfq",
        "pop rax",
        "and eax,0x8c1",
        "mov [rdx+8],eax",
        "mov [rdx+16],r11",
        "mov r8,rdx",
        "mov eax,[rcx]",
        "and eax,31",
        "tzcnt edx,eax",
        "mov eax,edx",
        "mov rdx,r8",
        "mov [rdx+24],eax",
        "vmovups ymm2,[rcx]",
        // The last byte of this load borders the uncommitted page.
        "lea rsi,[rcx-116]",
        "vpcmpeqd ymm0,ymm0,ymm0",
        "vpcmpeqw ymm1,ymm0,[rsi+180]",
        "vmovups [rdx+32],ymm0",
        "vmovups [rdx+64],ymm1",
        "vmovups [rdx+96],ymm2",
        "pushfq",
        "pop rax",
        "and eax,0x41",
        "mov [rdx+128],eax",
        "vzeroupper",
        "add rsp,48",
        "pop rsi",
        "ret",
        ".fill 48,1,0x90"
    )
}

// The parent varies the shared shift count through zero, 63, 64 and
// larger values. The mask and second source alias destinations in turn.
#[unsafe(naked)]
unsafe extern "system" fn blends(_input: *const u32, _output: *mut u32) {
    std::arch::naked_asm!(
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vmovups ymm3,ymm1",
        "vmovups ymm4,ymm2",
        "vmovups ymm5,ymm0",
        "mov eax,0x80000000",
        "add eax,eax",
        "vpblendvb ymm1,ymm2,ymm1,ymm0",
        "vmovups [rdx],ymm1",
        "vpblendvb ymm0,ymm1,ymm2,ymm0",
        "vmovups [rdx+32],ymm0",
        "vpblendvb ymm2,ymm2,ymm0,ymm1",
        "vmovups [rdx+64],ymm2",
        "vpblendvb ymm3,ymm0,ymm1,ymm2",
        "vmovups [rdx+96],ymm3",
        "vmovups [rdx+128],ymm4",
        "vmovups [rdx+160],ymm5",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+192],eax",
        "vzeroupper",
        "ret"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn masks(_input: *const u32, _output: *mut u32) {
    std::arch::naked_asm!(
        "push rdi",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm4,[rcx+64]",
        "mov eax,0x80000000",
        "add eax,eax",
        "vpsllq ymm5,ymm1,xmm4",
        "vpmovsxbq ymm1,dword ptr [rip+2f]",
        "vmovups [rdx],ymm5",
        "vmovups [rdx+32],ymm1",
        "vpandn ymm5,ymm5,ymm0",
        "vpsllq ymm4,ymm1,xmm4",
        "vmovups [rdx+64],ymm5",
        "vmovups [rdx+96],ymm4",
        "vpaddb ymm1,ymm1,ymm0",
        "vpunpckhdq ymm0,ymm1,ymm5",
        "vmovups [rdx+128],ymm0",
        "vmovups [rdx+160],ymm1",
        "lea rdi,[rcx-116]",
        "vpcmpeqd ymm0,ymm0,ymm0",
        "vpcmpeqw ymm1,ymm0,[rdi+180]",
        "vmovups [rdx+192],ymm0",
        "vmovups [rdx+224],ymm1",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+256],eax",
        "pop rdi",
        "vzeroupper",
        "ret",
        "2:",
        ".byte 0x7f,0x00,0x80,0xff",
        ".fill 256,1,0x90"
    )
}

fn translated_pairs(base: usize, image: &crate::LoadedImage, probe: Probe, count: usize) -> Probe {
    let source = probe as usize;
    let at = image.base() + (source - base);
    let mut before = [0u8; 256];
    read_checked(source as u64, &mut before).unwrap();
    let ops: Vec<_> = Decoder::new(64, &before, DecoderOptions::NONE)
        .into_iter()
        .take_while(|i| i.mnemonic() != Mnemonic::Ret)
        .collect();
    let mut seen = 0;
    for ab in ops.windows(2) {
        use Mnemonic::*;
        let rva = match (ab[0].mnemonic(), ab[1].mnemonic()) {
            (Vpcmpeqd, Vmovq) => 0x4f893ba,
            (Vpcmpeqd, Vtestps) => 0x514ec13,
            (Vpbroadcastd, Vpcmpeqd) => 0x5250d50,
            (Vpackssdw, Vextracti128) => 0x4ef26f6,
            (Vpxor, Vpsubq) => 0x189600e - ab[0].len() as u32,
            (And, Tzcnt) if ab[1].op0_register() == iced_x86::Register::EDX => 0x7f0c01,
            (And, Tzcnt) => 0x50932c5 - ab[0].len() as u32,
            (Vpsllq, Vpmovsxbq) => 0x5018015,
            (Vpandn, Vpsllq) => 0x5018022,
            (Vpaddb, Vpunpckhdq) => 0x1355335,
            (Vpcmpeqd, Vpcmpeqw) if ab[1].memory_base() == iced_x86::Register::RDI => 0x5768de,
            (Vpcmpeqd, Vpcmpeqw) => 0x545033f,
            (Blsr, Mov) => 0x28f7358,
            _ => continue,
        };
        let start = ab[0].ip() as usize;
        let end = if ab[0].mnemonic() == Blsr {
            ab[0].next_ip()
        } else {
            ab[1].next_ip()
        } as usize;
        let mut bytes = vec![0; end - start];
        read_checked((at + start) as u64, &mut bytes).unwrap();
        // SAFETY: this test owns a fresh mapping of the complete pair.
        unsafe {
            functions::tests::install_loading_pair(at + start, rva, &before[start..end], &bytes)
        };
        read_checked((at + start) as u64, &mut bytes).unwrap();
        assert_eq!(bytes[0], 0xe8);
        assert!(bytes[5..].iter().all(|&b| b == 0x90));
        seen += 1;
    }
    assert_eq!(seen, count);
    // SAFETY: complete, ABI-identical copy in the isolated test image.
    unsafe { std::mem::transmute::<usize, Probe>(at) }
}

pub(super) fn playback_copies(base: usize, image: &crate::LoadedImage) -> [(Probe, Probe); 3] {
    [
        (playback, translated_pairs(base, image, playback, 3)),
        (blends, translated(base, image, blends, 4)),
        (masks, translated_pairs(base, image, masks, 4)),
    ]
}

pub(super) fn copies(base: usize, image: &crate::LoadedImage) -> [(Probe, Probe); 2] {
    [
        (play, translated(base, image, play, 17)),
        (pairs, translated_pairs(base, image, pairs, 6)),
    ]
}
