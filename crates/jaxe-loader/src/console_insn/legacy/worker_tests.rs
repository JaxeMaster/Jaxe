//! Exercise the test executable's translated copy through ordinary calls.
//! The unmapped originals are the independent native reference.
use super::functions::tests::install_probe;
use super::*;
#[path = "memory_tests.rs"]
mod memory_tests;
#[path = "operand_tests.rs"]
mod operand_tests;
#[path = "scene_tests.rs"]
mod scene_tests;

#[unsafe(naked)]
pub(super) unsafe extern "system" fn math(_data: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "sub rsp,40",
        "vmovups [rsp],xmm10",
        "vmovups [rsp+16],xmm15",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vmovups ymm10,ymm0",
        "vmovups ymm15,ymm1",
        "mov eax,0x80000000",
        "add eax,eax",
        "mov r8,-1",
        "mov r9,42",
        "mov r10,17",
        "mov r11,93",
        "vfmadd231ss xmm0,xmm1,xmm2",
        "vmovups [rdx],ymm0",
        "vfnmadd231ss xmm0,xmm0,xmm15",
        "vmovups [rdx+32],ymm0",
        "vfmsub231ss xmm10,xmm2,xmm0",
        "vmovups [rdx+64],ymm10",
        "vfmadd132ps ymm15,ymm2,ymm1",
        "vmovups [rdx+96],ymm15",
        "vfmadd231ps ymm15,ymm1,ymm2",
        "vmovups [rdx+128],ymm15",
        "vfmadd213ps xmm10,xmm1,xmm2",
        "vmovups [rdx+160],ymm10",
        "vfnmsub132ps ymm15,ymm1,ymm2",
        "vmovups [rdx+192],ymm15",
        "vfmaddsub213ps ymm15,ymm15,ymm2",
        "vmovups [rdx+224],ymm15",
        "vfmsubadd231ps ymm15,ymm2,ymm1",
        "vmovups [rdx+256],ymm15",
        "vmovups [rdx+288],ymm1",
        "vmovups [rdx+320],ymm2",
        "vpermpd ymm15,ymm15,0x4e",
        "vmovups [rdx+352],ymm15",
        "vbroadcastss ymm10,xmm10",
        "vmovups [rdx+384],ymm10",
        "vbroadcastss ymm3,xmm2",
        "vmovups [rdx+416],ymm3",
        "vpbroadcastd ymm5,xmm1",
        "vmovups [rdx+448],ymm5",
        "mov [rdx+480],rax",
        "mov [rdx+488],r8",
        "mov [rdx+496],r9",
        "mov [rdx+504],r10",
        "mov [rdx+512],r11",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+520],rax",
        "vmovups xmm10,[rsp]",
        "vmovups xmm15,[rsp+16]",
        "vzeroupper",
        "add rsp,40",
        "ret",
        ".fill 48,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn bits(_data: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "mov r11,rdx",
        "mov rdx,[rcx]",
        "mov r9d,1",
        "mov r8,[rcx+16]",
        "mov rax,[rcx+24]",
        "shlx rdx,rdx,rax",
        "andn rdx,rdx,[rcx+r9*8]",
        "shlx rax,r8,rax",
        "mov [r11],rdx",
        "mov [r11+8],rax",
        "pushfq",
        "pop rax",
        "and eax,0x8c1",
        "mov [r11+16],rax",
        "ret",
        ".fill 48,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn pairs(_data: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vpsubq ymm3,ymm0,ymm1",
        "vpaddq ymm4,ymm3,ymm2",
        "vmovups [rdx],ymm3",
        "vmovups [rdx+32],ymm4",
        "vpaddq ymm4,ymm1,ymm4",
        "vpcmpgtq ymm3,ymm4,ymm0",
        "vmovups [rdx+64],ymm4",
        "vmovups [rdx+96],ymm3",
        "vpackssdw ymm4,ymm3,ymm4",
        "vextracti128 xmm3,ymm4,1",
        "vmovups [rdx+128],ymm4",
        "vmovups [rdx+160],ymm3",
        "vzeroupper",
        "ret",
        ".fill 48,1,0x90"
    )
}

#[unsafe(naked)]
unsafe extern "system" fn reads(_data: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "vmovups ymm1,[rdx]",
        "vpmaskmovd ymm0,ymm1,[rcx]",
        "vmovups [rdx+32],ymm0",
        "vpmaskmovq ymm2,ymm1,[rcx]",
        "vmovups [rdx+64],ymm2",
        "vzeroupper",
        "ret",
        ".fill 48,1,0x90"
    )
}

pub(super) type Probe = unsafe extern "system" fn(*const u32, *mut u32);

pub(super) fn translated(
    base: usize,
    image: &crate::LoadedImage,
    native: Probe,
    expected_calls: usize,
) -> Probe {
    let source = native as usize;
    let at = image.base() + (source - base);
    let mut before = Vec::new();
    loop {
        let mut bytes = [0u8; 15];
        read_checked((source + before.len()) as u64, &mut bytes).unwrap();
        let step = Decoder::new(64, &bytes, DecoderOptions::NONE).decode();
        assert!(!step.is_invalid() && before.len() < 1024);
        before.extend_from_slice(&bytes[..step.len()]);
        if step.mnemonic() == Mnemonic::Ret {
            break;
        }
    }
    let mut live = vec![0; before.len()];
    read_checked(at as u64, &mut live).unwrap();
    // SAFETY: unstarted mapped copy of this linear assembly probe.
    assert_eq!(unsafe { install_probe(at, &before, &live) }[3], 0);
    read_checked(at as u64, &mut live).unwrap();
    let mut calls = 0;
    for op in Decoder::new(64, &live, DecoderOptions::NONE) {
        assert!(!op.is_invalid());
        assert!(
            !op.cpuid_features().iter().any(|f| matches!(
                f,
                CpuidFeature::AVX2
                    | CpuidFeature::F16C
                    | CpuidFeature::FMA
                    | CpuidFeature::BMI1
                    | CpuidFeature::BMI2
                    | CpuidFeature::MOVBE
            )),
            "{op:?}"
        );
        calls += usize::from(op.is_call_near());
    }
    assert_eq!(calls, expected_calls);
    // SAFETY: checked mapped function with the original ABI.
    unsafe { std::mem::transmute::<usize, Probe>(at) }
}

fn run(op: Probe, input: &[u32; 24], mxcsr: u32) -> ([u32; 132], u32) {
    let mut saved = 0u32;
    let mut flags = 0u32;
    let mut out = [0u32; 132];
    // SAFETY: full length buffers for each test function. Change only the
    // current thread's arithmetic state and restore it before comparing.
    unsafe {
        std::arch::asm!("stmxcsr [{}]","ldmxcsr [{}]",in(reg)&mut saved,in(reg)&mxcsr,options(nostack));
        op(input.as_ptr(), out.as_mut_ptr());
        std::arch::asm!("stmxcsr [{}]","ldmxcsr [{}]",in(reg)&mut flags,in(reg)&saved,options(nostack));
    }
    (out, flags)
}

// Scoped to the isolated Windows test child. Exercise the runtime path
// available to a host without hardware FMA, retaining the native assembly
// instructions as the independent oracle.
#[cfg(target_env = "msvc")]
pub(super) fn software_fma() -> impl Drop {
    unsafe extern "C" {
        fn _get_FMA3_enable() -> i32;
        fn _set_FMA3_enable(v: i32) -> i32;
    }
    struct Restore(i32);
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: restore the test child's original CRT selection.
            unsafe {
                _set_FMA3_enable(self.0);
            }
        }
    }
    // SAFETY: no title runs here. This process is dedicated to this test.
    let old = unsafe { _get_FMA3_enable() };
    let guard = Restore(old);
    unsafe {
        _set_FMA3_enable(0);
        assert_eq!(_get_FMA3_enable(), 0);
    }
    eprintln!("Windows CRT hardware FMA disabled in isolated child");
    guard
}

// Preserve an aliased source, the MXCSR rounding mode, existing sticky
// flags and the complete upper halves across the register bridge.
#[unsafe(naked)]
unsafe extern "system" fn halves(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "sub rsp,40",
        "vmovups [rsp],xmm13",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vmovups ymm13,[rcx+32]",
        "mov r10,0x76543210",
        "cmp r10d,[rcx+4]",
        "vcvtph2ps ymm13,xmm13",
        "vcvtph2ps xmm3,xmm1",
        "vmovups [rdx],ymm13",
        "vmovups [rdx+32],ymm3",
        "stmxcsr [rdx+64]",
        "vcvtps2ph xmm4,ymm0,4",
        "vmovups [rdx+68],ymm4",
        "stmxcsr [rdx+100]",
        "vcvtps2ph xmm3,xmm0,0",
        "vmovups [rdx+104],ymm3",
        "vcvtps2ph xmm3,xmm0,1",
        "vmovups [rdx+136],ymm3",
        "vcvtps2ph xmm3,xmm0,2",
        "vmovups [rdx+168],ymm3",
        "vcvtps2ph xmm0,xmm0,3",
        "vmovups [rdx+200],ymm0",
        "vcvtph2ps xmm0,xmm0",
        "vmovups [rdx+232],ymm0",
        "vmovups [rdx+264],ymm1",
        "vmovups [rdx+296],ymm2",
        "mov [rdx+328],r10",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+336],eax",
        "vmovups xmm13,[rsp]",
        "add rsp,40",
        "vzeroupper",
        "ret",
        ".fill 48,1,0x90"
    )
}

fn verify_halves(base: usize, image: &crate::LoadedImage) {
    let copy = translated(base, image, halves, 8);
    if !std::is_x86_feature_detected!("f16c") {
        return;
    }
    let mut seed = 93u32;
    for n in 0..8192u32 {
        let mut data = std::array::from_fn(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        });
        for i in 0..4 {
            let lo = n * 8 + 2 * i;
            data[8 + i as usize] = lo | ((lo + 1) << 16);
        }
        if n == 0 {
            data[..8].copy_from_slice(&[
                0x80000000, 1, 0xff800001, 0x7f800000, 0x7f7fffff, 0x33000000, 0x387ff000,
                0x477ff000,
            ]);
        }
        for mode in 0..4 {
            let controls = 0x1f84 | (mode << 13) | if n & 1 == 0 { 0 } else { 0x8040 };
            let (got, status) = run(copy, &data, controls);
            let (want, reference) = run(halves, &data, controls);
            if got != want {
                let j = got.iter().zip(want).position(|(a, b)| *a != b).unwrap();
                panic!(
                    "half case {n} controls {controls:x} offset {j} got {:x} want {:x} input {data:x?}",
                    got[j], want[j]
                );
            }
            assert_eq!(
                status, reference,
                "case {n} controls {controls:x} input {data:x?}"
            );
        }
    }
    for bits in [
        1u32, 0x007fffff, 0x387fdfff, 0x387fe000, 0x387fe001, 0x387fefff, 0x387ff000, 0x387ff001,
        0x387fffff, 0x38800000, 0x477fefff, 0x477ff000, 0x7f800001,
    ] {
        for sign in [0, 1 << 31] {
            let mut data = [0; 24];
            data[..8].fill(bits | sign);
            for mode in 0..4 {
                let ctrl = 0x1f80 | (mode << 13);
                let actual = run(copy, &data, ctrl);
                let expected = run(halves, &data, ctrl);
                assert_eq!(
                    actual.0[25],
                    expected.0[25],
                    "half narrowing status {:x} rounding {mode}",
                    bits | sign
                );
                assert_eq!(
                    actual,
                    expected,
                    "half edge {:x} rounding {mode}",
                    bits | sign
                );
            }
        }
    }
    eprintln!(
        "32768 native conversion comparisons including every half payload and four rounding modes"
    );
}

// Preserve volatile inputs across scratch allocation. Include overlapping
// sources, both packed halves and independent counts above the lane width.
#[unsafe(naked)]
unsafe extern "system" fn simd_ops(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "push r15",
        "lea r15,[rdx+1]",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        // The optimizer can allocate a different output buffer for each
        // run. Seed flags from the shared input, never a buffer address.
        "mov eax,[rcx]",
        "cmp eax,[rcx+4]",
        "vpcmpeqd ymm5,ymm5,ymm5",
        "lea rdx,[r15-1]",
        "vmovups [rdx],ymm5",
        "vpermpd ymm0,ymm0,0x50",
        "vmovups [rdx+32],ymm0",
        "vpermq ymm3,ymm1,0x1b",
        "vmovups [rdx+64],ymm3",
        "vpermpd ymm3,ymm3,0xd8",
        "vmovups [rdx+96],ymm3",
        "vpsllvq ymm4,ymm0,ymm2",
        "vmovups [rdx+128],ymm4",
        "vpsllvq ymm0,ymm0,ymm2",
        "vmovups [rdx+160],ymm0",
        "vpsllvq ymm2,ymm1,ymm2",
        "vmovups [rdx+192],ymm2",
        "vpmovsxwd ymm5,xmm5",
        "vmovups [rdx+224],ymm5",
        "vpmovsxbd ymm1,xmm1",
        "vmovups [rdx+256],ymm1",
        "vpmovsxwd ymm4,[rcx+1]",
        "vmovups [rdx+288],ymm4",
        "vpmovsxbd ymm3,qword ptr [rcx+88]",
        "vmovups [rdx+320],ymm3",
        "vpaddd ymm2,ymm2,[rcx+32]",
        "vmovups [rdx+352],ymm2",
        "vpsubd ymm4,ymm4,ymm1",
        "vpsllw ymm1,ymm1,3",
        "vpaddb ymm1,ymm1,ymm4",
        "vpaddb ymm4,ymm4,ymm3",
        "vmovups [rdx+384],ymm1",
        "vmovups [rdx+416],ymm4",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vfmadd213pd ymm0,ymm1,ymm2",
        "vmovups [rdx+448],ymm0",
        "movbe ecx,[rcx+8]",
        "mov [rdx+480],rcx",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+488],eax",
        "vzeroupper",
        "pop r15",
        "ret",
        ".fill 48,1,0x90"
    )
}

fn verify_simd(base: usize, image: &crate::LoadedImage) {
    let copy = translated(base, image, simd_ops, 15);
    if !std::is_x86_feature_detected!("avx2")
        || !std::is_x86_feature_detected!("fma")
        || !std::is_x86_feature_detected!("movbe")
    {
        return;
    }
    let mut seed = 0x9fe5u32;
    for n in 0..16384 {
        let mut data = std::array::from_fn(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        });
        let counts = [0u64, 1, 3, 7, 31, 32, 63, 64, 255, 1 << 32, u64::MAX];
        for j in 0..4 {
            let k = counts[(n + j * 3) % counts.len()];
            data[16 + 2 * j] = k as u32;
            data[17 + 2 * j] = (k >> 32) as u32;
        }
        let control = 0x1f80 | ((n as u32 & 3) << 13);
        assert_eq!(
            run(copy, &data, control),
            run(simd_ops, &data, control),
            "simd {n}"
        );
    }
    eprintln!("16384 native SIMD comparisons with register aliases and independent shift counts");
}

// The last scalar operation before the two permutations supplies the
// branch flags. Exercise aliasing, repeated indices and both source lanes.
#[unsafe(naked)]
unsafe extern "system" fn intro_ops(_input: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "push rdi",
        "sub rsp,80",
        "vmovups [rsp],xmm8",
        "vmovups [rsp+16],xmm9",
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vmovups ymm3,[rcx+32]",
        "vmovups ymm4,[rcx+64]",
        "vmovups ymm5,[rcx]",
        "mov r10,[rcx]",
        "mov edi,[rcx+20]",
        "vpcmpgtd ymm8,ymm3,ymm4",
        "add r10,32",
        "vmovups [rdx],ymm8",
        "mov [rdx+32],r10",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+40],eax",
        "vpaddd ymm4,ymm4,ymm5",
        "popcnt eax,edi",
        "mov [rdx+44],eax",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+48],eax",
        "vmovups ymm8,[rcx]",
        "vmovups ymm9,[rcx+32]",
        "dec edi",
        "vpermps ymm9,ymm8,ymm9",
        "vpermps ymm4,ymm8,ymm4",
        "pushfq",
        "pop rax",
        "and eax,0x8d5",
        "mov [rdx+52],eax",
        "vmovups [rdx+56],ymm9",
        "vmovups [rdx+88],ymm4",
        "vpermps ymm8,ymm8,ymm2",
        "vpermps ymm3,ymm3,ymm3",
        "vpermps ymm5,ymm0,ymm1",
        "vmovups [rdx+120],ymm8",
        "vmovups [rdx+152],ymm3",
        "vmovups [rdx+184],ymm5",
        "vmovups [rdx+216],ymm0",
        "vmovups [rdx+248],ymm1",
        "vmovups [rdx+280],ymm2",
        "vpunpckhwd ymm8,ymm1,ymm1",
        "vpunpcklwd ymm1,ymm1,ymm1",
        "vmovups [rdx+312],ymm8",
        "vmovups [rdx+344],ymm1",
        "vpcmpeqd ymm4,ymm4,ymm4",
        "lea eax,[rcx+7]",
        "mov [rdx+376],eax",
        "vmovups [rdx+380],ymm4",
        "vbroadcastsd ymm3,xmm3",
        "vmovups [rdx+412],ymm3",
        "mov r11,0x12345678",
        "movbe [rsp+44],eax",
        "mov eax,[rsp+44]",
        "mov [rdx+444],eax",
        "mov [rdx+448],r11",
        "vmovups xmm8,[rsp]",
        "vmovups xmm9,[rsp+16]",
        "vzeroupper",
        "add rsp,80",
        "pop rdi",
        "ret",
        ".fill 48,1,0x90"
    )
}

fn verify_intro(base: usize, image: &crate::LoadedImage) {
    if !functions::intro() || !std::is_x86_feature_detected!("popcnt") {
        return;
    }
    let copy = translated(base, image, intro_ops, 11);
    if !std::is_x86_feature_detected!("avx2") || !std::is_x86_feature_detected!("movbe") {
        return;
    }
    let mut seed = 0x7245u32;
    for n in 0..2048 {
        let mut data = std::array::from_fn(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        });
        if n < 256 {
            for j in 0..8 {
                data[j] = (data[j] & !7) | ((7 - j as u32) & 3) | (((n >> j) & 1) << 2);
            }
        }
        if n == 256 {
            data.fill(u32::MAX);
        }
        if n == 257 {
            data.fill(0);
            data[5] = 1;
        }
        assert_eq!(
            run(copy, &data, 0x1f80),
            run(intro_ops, &data, 0x1f80),
            "intro {n}"
        );
    }
    eprintln!("2048 native intro comparisons including all 256 lane masks");
}

pub(super) fn verify(base: usize, image: &crate::LoadedImage) {
    if !functions::workers() {
        return;
    }
    #[cfg(target_env = "msvc")]
    let _mode = software_fma();
    if super::super::wide::enabled() {
        verify_fused_rounding(base, image);
    }
    memory_tests::verify(base, image);
    verify_intro(base, image);
    if functions::operands() {
        operand_tests::verify(base, image);
        if functions::scene() {
            scene_tests::verify(base, image);
        }
    }
    if functions::simd() {
        verify_halves(base, image);
        verify_simd(base, image);
    }
    let work = translated(base, image, math, 13);
    let mask = translated(base, image, bits, 2);
    let pair = translated(base, image, pairs, 3);
    let read = translated(base, image, reads, 0);
    let native = std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma");
    std::thread::scope(|scope| {
        for id in 0..8 {
            scope.spawn(move || {
                let mut seed = 17u32 + id;
                for i in 0..512 {
                    let mut data = std::array::from_fn(|_| {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        (seed & 0x807f_ffff) | ((120 + (seed >> 24) % 14) << 23)
                    });
                    if i == 0 {
                        data[0] = (-1f32).to_bits();
                        data[8] = (1. + f32::EPSILON).to_bits();
                        data[16] = (1. - f32::EPSILON).to_bits();
                    }
                    let control = if i % 2 == 0 { 0x1f80 } else { 0x9fc0 };
                    let result = run(work, &data, control);
                    if i == 0 {
                        assert_eq!(result.0[0], (-f32::EPSILON * f32::EPSILON).to_bits());
                    }
                    if native {
                        assert_eq!(result, run(math, &data, control), "worker {id} input {i}");
                        assert_eq!(run(pair, &data, control), run(pairs, &data, control));
                    }
                    if std::is_x86_feature_detected!("bmi1")
                        && std::is_x86_feature_detected!("bmi2")
                    {
                        data[6] = i;
                        assert_eq!(run(mask, &data, control), run(bits, &data, control));
                    }
                }
            });
        }
    });
    let input = [u32::MAX, 0, 1, 2, 3, 4, 0x80000000, 7];
    for mask in 0..256 {
        let mut out = [0u32; 24];
        for i in 0..8 {
            out[i] = if mask & (1 << i) != 0 { u32::MAX } else { 0 };
        }
        // SAFETY: eight input lanes and two result vectors after the mask.
        unsafe { read(input.as_ptr(), out.as_mut_ptr()) };
        for i in 0..8 {
            assert_eq!(out[8 + i], input[i] & out[i]);
            assert_eq!(out[16 + i], input[i] & out[i | 1]);
        }
    }
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, MEM_RESERVE, VirtualAlloc, VirtualFree};
    // SAFETY: disabled lanes may extend into the uncommitted second page.
    unsafe {
        let pages = VirtualAlloc(std::ptr::null(), 8192, MEM_RESERVE, PAGE_READWRITE);
        assert!(!pages.is_null());
        assert_eq!(VirtualAlloc(pages, 4096, MEM_COMMIT, PAGE_READWRITE), pages);
        let edge = pages.cast::<u32>().add(1024);
        for n in 0..=8 {
            let mut out = [0u32; 24];
            out[..n].fill(u32::MAX);
            std::ptr::copy_nonoverlapping(input.as_ptr(), edge.sub(n), n);
            read(edge.sub(n), out.as_mut_ptr());
            assert_eq!(&out[8..8 + n], &input[..n]);
            assert_eq!(&out[16..16 + n / 2 * 2], &input[..n / 2 * 2]);
        }
        assert_ne!(VirtualFree(pages, 0, MEM_RELEASE), 0);
    }
    eprintln!("4096 worker cases on 8 threads, 256 load masks and 9 protected boundaries");
}

// Execute the translated instruction in a mapped copy. Compare result
// bits and MXCSR with a hardware FMA, including cancellation, exact
// midpoints and a tiny addend on either side of a rounded midpoint.
#[unsafe(naked)]
unsafe extern "system" fn round_probe(_in: *const u32, _out: *mut u32) {
    std::arch::naked_asm!(
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vmovups ymm2,[rcx+64]",
        "vmovups ymm3,ymm0",
        "vfmadd231ps ymm0,ymm1,ymm2",
        "vmovups [rdx],ymm0",
        "stmxcsr [rdx+32]",
        "vfmadd231ss xmm3,xmm1,xmm2",
        "vmovups [rdx+36],ymm3",
        "vmovups [rdx+68],ymm1",
        "vmovups [rdx+100],ymm2",
        "vzeroupper",
        "ret",
    )
}

fn verify_fused_rounding(base: usize, image: &crate::LoadedImage) {
    if !std::is_x86_feature_detected!("fma") {
        return;
    }
    let copy = translated(base, image, round_probe, 2);
    // Inspect the actual register call in the mapped image, including
    // the rollback path, before comparing arithmetic to hardware.
    let at = copy as usize as u64;
    let mut code = [0; 24];
    read_checked(at, &mut code).unwrap();
    let call = Decoder::with_ip(64, &code, at, DecoderOptions::NONE)
        .into_iter()
        .find(|i| i.is_call_near())
        .unwrap();
    let mut prologue = [0; 1];
    read_checked(call.near_branch_target(), &mut prologue).unwrap();
    assert_eq!(
        prologue[0],
        if super::super::direct_fma::enabled() {
            0x51
        } else {
            0x50
        }
    );
    let mut seed = 0x5bad123u32;
    for n in 0..4096 {
        let mut data = [0u32; 24];
        for v in &mut data {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            // Finite operands throughout the normal exponent range.
            *v = (seed & 0x807fffff) | (1 + ((seed >> 23) % 254)) << 23;
        }
        let tiny = 2.0_f32.powi(-90).to_bits();
        match n % 8 {
            0 | 1 => {
                // (1+2^-23)*1.5 lies halfway between successive floats.
                data[0] = if n % 8 == 0 { tiny } else { tiny | 1 << 31 };
                data[8] = 0x3f800001;
                data[16] = 0x3fc00000;
            }
            2 => {
                data[0] = 0xbf800000;
                data[8] = 0x3f800001;
                data[16] = 0x3f7ffffe;
            }
            3 => {
                data[0] = 0;
                data[8] = 1;
                data[16] = 0xbf000000;
            }
            4 => {
                data[0] = 0x80000000;
                data[8] = 0x80000000;
                data[16] = 0x3f800000;
            }
            5 => {
                data[0] = 0;
                data[8] = 0x00800000;
                data[16] = 0x3f7fffff;
            }
            6 => {
                data[0] = 0xff7fffff;
                data[8] = 0x7f7fffff;
                data[16] = 0x40000000;
            }
            _ => {}
        }
        // Isolate each case's sticky exception bits from unrelated lanes.
        if n & 128 != 0 {
            for start in [0, 8, 16] {
                let value = data[start];
                data[start..start + 8].fill(value);
            }
        }
        // Force a cold upper lane after a regular low half. The call
        // must not commit the first result before the second check.
        if n & 384 == 256 {
            for start in [0, 8, 16] {
                data.swap(start, start + 7);
            }
        }
        let control = 0x1f80
            | (((n >> 3) as u32 & 3) << 13)
            | (if n & 32 != 0 { 0x8000 } else { 0 })
            | (if n & 64 != 0 { 0x40 } else { 0 });
        let got = run(copy, &data, control);
        let reference = run(round_probe, &data, control);
        assert!(
            got == reference,
            "fused case {n} mxcsr {control:x}, got {:x?} {:x}, expected {:x?} {:x}",
            &got.0[..17],
            got.1,
            &reference.0[..17],
            reference.1
        );
    }
    eprintln!("4096 native FMA rounding and status comparisons");
    // Different exceptional lanes in each half. The ordinary lanes must
    // keep the result and MXCSR bits of one correctly rounded operation.
    for mask in 0..256 {
        for mode in 0..16 {
            let mut input = [0u32; 24];
            for j in 0..8 {
                let (z, x, y) = if mask & (1 << j) == 0 {
                    (0xbf800000, 0x3f800001, 0x3f7ffffe)
                } else {
                    match (mode + j) % 4 {
                        0 => (1, 0x3f800001, 0x3fc00000),
                        1 => (0, 1, 0xbf000000),
                        2 => (0x7f800123, 0x3f800000, 0x3f800000),
                        _ => (0x80000001, 0x3f800001, 0x3fc00000),
                    }
                };
                input[j] = z;
                input[j + 8] = x;
                input[j + 16] = y;
            }
            let control = 0x1f80
                | ((mode as u32 & 3) << 13)
                | (if mode & 4 != 0 { 0x8000 } else { 0 })
                | (if mode & 8 != 0 { 0x40 } else { 0 });
            assert_eq!(
                run(copy, &input, control),
                run(round_probe, &input, control),
                "mixed lanes {mask:#x} control {control:#x}"
            );
        }
    }
    // A quiet NaN suppresses invalid from 0 * infinity and denormal
    // exceptions from another operand in the same fused instruction.
    // Check both the scalar call and the low and high packed lanes.
    for (z, x, y) in [
        (0x7fc0_0042, 0, 0x7f80_0000),
        (0x7fc0_0042, 1, 0x3f80_0000),
        (1, 0x7fc0_0042, 0x3f80_0000),
        (0x7f80_0042, 0x7fc0_0031, 1),
        (0x7fc0_0042, 0x7fc0_0031, 0xffc0_0002),
        (0xff80_0000, 0x7f80_0000, 0x3f80_0000),
    ] {
        for lane in [0, 3, 4, 7] {
            for control in [0x1f80, 0x1fa0, 0x9fc0] {
                let mut input = [0x3f80_0000u32; 24];
                input[lane] = z;
                input[lane + 8] = x;
                input[lane + 16] = y;
                let expected = run(round_probe, &input, control);
                let actual = run(copy, &input, control);
                assert!(
                    actual == expected,
                    "fused z={z:x} x={x:x} y={y:x} lane={lane} ctrl={control:x} flags={:x}/{:x} bits={:x}/{:x}",
                    actual.1,
                    expected.1,
                    actual.0[lane],
                    expected.0[lane]
                );
            }
        }
    }
    eprintln!("72 nonfinite FMA comparisons including masked status and sticky flags");
    eprintln!("4096 mixed-lane FMA rounding and status comparisons");
}
