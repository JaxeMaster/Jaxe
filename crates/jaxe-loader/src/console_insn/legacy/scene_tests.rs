//! Execute the normal Windows installer on a separate mapping, with
//! native instructions in the original executable as the reference.
use super::*;

#[path = "play_tests.rs"]
mod play_tests;

// Include aliases, both register halves, the final eight bytes of a
// committed page and the full source of a packed byte mask.
#[unsafe(naked)]
unsafe extern "system" fn block_ops(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "mov eax,[rcx+12]",
        "vpaddq ymm3,ymm0,ymm1",
        "add eax,1",
        "vpcmpeqd ymm4,ymm2,ymm0",
        "vpxor xmm0,xmm0,xmm0",
        "vpsadbw ymm5,ymm1,ymm2",
        "vpackuswb ymm5,ymm5,ymm4",
        "vpsubq ymm2,ymm3,[rcx+64]",
        "vpmovsxwq ymm1,qword ptr [rcx+88]",
        "sarx eax,dword ptr [rcx+92],eax",
        "vpmaxud ymm0,ymm5,ymm2",
        "vmovups [rdx],ymm0",
        "vmovups [rdx+32],ymm1",
        "vmovups [rdx+64],ymm2",
        "vmovups [rdx+96],ymm3",
        "vmovups [rdx+128],ymm4",
        "vmovups [rdx+160],ymm5",
        "mov [rdx+192],rax",
        "mov r8,rdx",
        "vmovups ymm1,[rcx+32]",
        "vpmovmskb eax,ymm1",
        "popcnt edx,eax",
        "mov [r8+200],rax",
        "mov [r8+208],rdx",
        "vmovups [r8+216],ymm1",
        "vzeroupper",
        "ret",
    )
}

#[unsafe(naked)]
unsafe extern "system" fn block_counts(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "mov eax,[rcx]",
        "mov r9d,1",
        "tzcnt eax,eax",
        "cmovb r9d,eax",
        "mov [rdx],rax",
        "mov [rdx+8],r9",
        "tzcnt eax,dword ptr [rcx+92]",
        "mov [rdx+16],rax",
        "pushfq",
        "pop rax",
        "and eax,0x41",
        "mov [rdx+24],rax",
        "ret",
    )
}

fn translated_counts(base: usize, image: &crate::LoadedImage) -> Probe {
    let source = block_counts as *const () as usize;
    let at = image.base() + (source - base);
    let mut before = [0; 64];
    read_checked(source as u64, &mut before).unwrap();
    let ops = Decoder::new(64, &before, DecoderOptions::NONE)
        .into_iter()
        .take_while(|i| i.mnemonic() != Mnemonic::Ret)
        .collect::<Vec<_>>();
    let mut seen = 0;
    for ab in ops
        .windows(2)
        .filter(|ab| ab[0].mnemonic() == Mnemonic::Tzcnt)
    {
        let start = ab[0].ip() as usize;
        let end = if ab[0].len() == 4 {
            ab[1].next_ip()
        } else {
            ab[0].next_ip()
        } as usize;
        let mut live = vec![0; end - start];
        read_checked((at + start) as u64, &mut live).unwrap();
        assert_eq!(&live[..2], &[15, 11]);
        // SAFETY: complete, marked operations in the unstarted copy.
        unsafe {
            functions::tests::install_loading_pair(at + start, 0, &before[start..end], &live)
        };
        read_checked((at + start) as u64, &mut live).unwrap();
        assert_eq!(live[0], 0xe8);
        seen += 1;
    }
    assert_eq!(seen, 2);
    // SAFETY: private copy with identical calling convention.
    unsafe { std::mem::transmute::<usize, Probe>(at) }
}

// Exercise the new memory widths at the end of the committed input,
// register aliasing and both kinds of repeated signed pack sequences.
#[unsafe(naked)]
unsafe extern "system" fn stream_ops(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "lea rax,[rcx+94]",
        "mov r8d,[rcx+8]",
        "cmp r8d,17",
        "movbe ax,word ptr [rax]",
        "mov [rdx],rax",
        "shlx r8d,dword ptr [rcx+92],r8d",
        "mov [rdx+8],r8",
        "vpermpd ymm3,[rcx+64],0xd0",
        "vmovups [rdx+16],ymm3",
        "vpsllvd ymm3,ymm3,[rcx+64]",
        "vmovups [rdx+48],ymm3",
        "vpsrlvd ymm4,ymm0,[rcx+64]",
        "vmovups [rdx+80],ymm4",
        "vpackssdw ymm1,ymm1,ymm0",
        "vextracti128 xmm1,ymm1,1",
        "vmovups [rdx+112],ymm1",
        "vpackssdw ymm0,ymm0,ymm2",
        "vpacksswb ymm0,ymm1,ymm0",
        "vmovups [rdx+144],ymm0",
        "vpacksswb ymm0,ymm0,ymm2",
        "vextracti128 xmm1,ymm0,1",
        "vmovups [rdx+176],ymm1",
        "vmovups [rdx+208],ymm0",
        "vmovups [rdx+240],ymm2",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+272],rax",
        "vzeroupper",
        "ret",
        ".fill 48,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn scene(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "sub rsp,72",
        "vmovups [rsp],xmm8",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vmovups [rsp+32],ymm2",
        "mov r11,0xdeadbeef12345678",
        "cmp r11,3",
        // An aliased pack following the comparison must consume both
        // new comparison lanes and the original destination.
        "vpcmpgtq ymm3,ymm0,ymm1",
        "vpackssdw ymm1,ymm3,ymm1",
        "vmovups [rdx],ymm1",
        "vmovups [rdx+32],ymm3",
        "vpunpckhdq ymm1,ymm3,ymm1",
        "vpunpckldq ymm4,ymm3,ymm0",
        "vmovups [rdx+64],ymm1",
        "vmovups [rdx+96],ymm4",
        "vpermps ymm4,ymm0,[rsp+32]",
        "vmovups [rdx+128],ymm4",
        "vpcmpeqd ymm4,ymm0,[rcx+64]",
        "vmovups [rdx+160],ymm4",
        "vpshufb ymm4,ymm0,[rcx+64]",
        "vmovups [rdx+192],ymm4",
        "vpshufd ymm1,ymm1,0x93",
        "vpshuflw ymm1,ymm1,0xe8",
        "vpslldq ymm1,ymm1,4",
        "vmovups [rdx+224],ymm1",
        "vpsllq ymm5,ymm0,32",
        "vmovups [rdx+256],ymm5",
        "vpsllvq xmm2,xmm0,xmm2",
        "vmovups [rdx+288],ymm2",
        "vmovups ymm8,[rcx+64]",
        "vpslld ymm8,ymm0,xmm8",
        "vmovups [rdx+320],ymm8",
        "vmovups ymm8,[rcx+64]",
        "vpsrld ymm8,ymm0,xmm8",
        "vmovups [rdx+352],ymm8",
        "vmovups [rdx+384],ymm0",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+416],eax",
        "mov r8,rdx",
        "mov rdx,[rcx]",
        "mulx rax,rax,[rsp+32]",
        "mov [r8+424],rax",
        "mov [r8+432],rdx",
        "mov eax,10",
        "lzcnt rax,[rcx+rax*8+8]",
        "mov [r8+440],rax",
        "mov [r8+448],r11",
        "pushfq",
        "pop rax",
        "and eax,0x41",
        "mov [r8+456],eax",
        // Only the first 0..4 lanes may touch the committed pages.
        "mov eax,[rcx+48]",
        "shl eax,2",
        "lea r9,[rcx+96]",
        "sub r9,rax",
        "lea r10,[r8+528]",
        "sub r10,rax",
        "vmovups xmm2,[rcx+32]",
        "vpmaskmovd xmm1,xmm2,[r9]",
        "vmovups [r8+464],ymm1",
        "vpmaskmovd [r10],xmm2,xmm0",
        "vmovups xmm8,[rsp]",
        "add rsp,72",
        "vzeroupper",
        "ret",
        ".fill 48,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn tails(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "mov r8,rcx",
        "vmovups ymm2,[rcx]",
        "vmovups ymm3,[rcx+32]",
        "vpcmpgtd ymm0,ymm2,ymm3",
        "vtestps ymm0,ymm0",
        "pushfq",
        "pop rax",
        "and eax,0x41",
        "mov [rdx],eax",
        "vmovups [rdx+8],ymm0",
        "vpcmpeqd ymm0,ymm0,ymm0",
        "vpcmpeqw ymm1,ymm0,[rcx+64]",
        "vmovups [rdx+40],ymm1",
        "vpcmpeqd ymm0,ymm0,ymm0",
        "vmovsd xmm2,[rip+2f]",
        "vmovups [rdx+72],ymm2",
        "vpslld ymm3,ymm3,23",
        "vpaddd ymm3,ymm3,ymm0",
        "vmovups [rdx+104],ymm3",
        "mov ecx,[r8]",
        "mov r8d,31",
        "lzcnt ecx,ecx",
        "sub r8d,ecx",
        "mov [rdx+136],ecx",
        "mov [rdx+140],r8d",
        "mov eax,r8d",
        "and eax,31",
        "tzcnt eax,eax",
        "mov [rdx+144],eax",
        "pushfq",
        "pop rax",
        "and eax,0x41",
        "mov [rdx+148],eax",
        "vzeroupper",
        "ret",
        "2:",
        ".quad 0x7ff0000012345678",
        ".fill 48,1,0x90"
    )
}

fn translated_tails(base: usize, image: &crate::LoadedImage) -> Probe {
    let source = tails as *const () as usize;
    let at = image.base() + (source - base);
    let mut before = [0u8; 192];
    read_checked(source as u64, &mut before).unwrap();
    let ops: Vec<_> = Decoder::new(64, &before, DecoderOptions::NONE)
        .into_iter()
        .take_while(|i| i.mnemonic() != Mnemonic::Ret)
        .collect();
    let mut seen = 0;
    for ab in ops.windows(2) {
        use Mnemonic::*;
        let rva = match (ab[0].mnemonic(), ab[1].mnemonic()) {
            (Vpcmpgtd, Vtestps) => 0x4296013,
            (Vpcmpeqd, Vpcmpeqw) => 0x5006235,
            (Vpcmpeqd, Vmovsd) => 0x50c175a,
            (Vpslld, Vpaddd) => 0x514bd89,
            (Lzcnt, Sub) => 0x12266f,
            (And, Tzcnt) => 0x139dc6 - ab[0].len() as u32,
            _ => continue,
        };
        let start = ab[0].ip() as usize;
        let end = ab[1].next_ip() as usize;
        let mut bytes = vec![0; end - start];
        read_checked((at + start) as u64, &mut bytes).unwrap();
        // SAFETY: private mapping with one complete, unentered pair.
        unsafe {
            functions::tests::install_loading_pair(at + start, rva, &before[start..end], &bytes)
        };
        read_checked((at + start) as u64, &mut bytes).unwrap();
        assert_eq!(bytes[0], 0xe8);
        assert!(bytes[5..].iter().all(|&b| b == 0x90));
        seen += 1;
    }
    assert_eq!(seen, 6);
    // SAFETY: copy of the complete leaf with the original Windows ABI.
    unsafe { std::mem::transmute::<usize, Probe>(at) }
}

pub(super) fn verify(base: usize, image: &crate::LoadedImage) {
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, MEM_RESERVE, VirtualAlloc, VirtualFree};
    let mut copies = vec![
        (scene as Probe, translated(base, image, scene, 13)),
        (tails as Probe, translated_tails(base, image)),
    ];
    if functions::blocks() && std::is_x86_feature_detected!("popcnt") {
        copies.push((block_counts, translated_counts(base, image)));
        copies.push((block_ops, translated(base, image, block_ops, 8)));
    }
    if functions::playback() {
        copies.extend(play_tests::playback_copies(base, image));
    }
    if functions::play() && std::is_x86_feature_detected!("movbe") {
        copies.extend(play_tests::copies(base, image));
        if functions::stream() {
            copies.push((stream_ops, translated(base, image, stream_ops, 8)));
        }
    }
    if !(std::is_x86_feature_detected!("avx2")
        && std::is_x86_feature_detected!("bmi1")
        && std::is_x86_feature_detected!("bmi2")
        && std::is_x86_feature_detected!("lzcnt"))
    {
        return;
    }
    // SAFETY: committed buffers end exactly at two uncommitted pages.
    // The mask permits reads and writes only within those buffers.
    unsafe {
        let pages = VirtualAlloc(std::ptr::null(), 16384, MEM_RESERVE, PAGE_READWRITE);
        assert!(!pages.is_null());
        let target = pages.cast::<u8>().add(8192).cast();
        for p in [pages, target] {
            assert_eq!(VirtualAlloc(p, 4096, MEM_COMMIT, PAGE_READWRITE), p);
        }
        let input = pages.cast::<u32>().add(1024 - 24);
        let edge = target.cast::<u32>().add(1024 - 132);
        let mut seed = 4567u32;
        for n in 0..2048 {
            let mut data: [u32; 24] = std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed
            });
            let len = n % 5;
            data[12] = len as u32;
            for k in 0..4 {
                if k >= len || n & (1 << (k + 3)) == 0 {
                    data[8 + k] &= 0x7fff_ffff;
                } else {
                    data[8 + k] |= 0x8000_0000;
                }
            }
            for k in 0..2 {
                let count = [0, 1, 15, 31, 32, 63, 64, 65, u64::MAX][(n + k) % 9];
                data[16 + 2 * k] = count as u32;
                data[17 + 2 * k] = (count >> 32) as u32;
            }
            if n % 8 == 0 {
                data[0] = 0;
                data[22] = 0;
                data[23] = 0;
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), input, 24);
            for &(native, copy) in &copies {
                let ctrl = 0x1f80 | ((n as u32 & 3) << 13);
                assert_eq!(
                    run(copy, &data, ctrl),
                    run(native, &data, ctrl),
                    "scene {n}"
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
    let n = copies.len() * 2048;
    eprintln!("{n} native scene comparisons plus {n} protected-boundary comparisons");
}
