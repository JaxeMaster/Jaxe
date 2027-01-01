use super::*;

// Independent synthetic kernel. Every store is visible to the test.
// The first product has a near-cancellation case that a split MUL/ADD
// rounds to zero. A second one aliases the multiplier and accumulator.
#[unsafe(naked)]
pub(in crate::console_insn::legacy) unsafe extern "system" fn reference(
    _data: *mut f32,
    _in: *const f32,
) {
    std::arch::naked_asm!(
        "vbroadcastss xmm2,[rdx]",
        "vbroadcastss xmm1,[rdx+8]",
        "vbroadcastss xmm0,[rdx+4]",
        "vbroadcastss xmm3,[rdx+12]",
        "vfmadd231ps xmm0,xmm2,[rcx+64]",
        "vmovaps [rcx],xmm0",
        "vfmadd231ps xmm1,xmm1,[rcx+80]",
        "vmovaps [rcx+16],xmm1",
        "vfmadd231ps xmm3,xmm0,[rcx+160]",
        "vmovlhps xmm2,xmm1,xmm3",
        "vmovaps [rcx+32],xmm2",
        "vmovaps [rcx+48],xmm3",
        "ret",
        ".fill 128,1,0x90"
    )
}

#[repr(align(4096))]
pub(in crate::console_insn::legacy) struct Block(pub(in crate::console_insn::legacy) [f32; 1024]);

pub(in crate::console_insn::legacy) type Math = unsafe extern "system" fn(*mut f32, *const f32);

unsafe extern "system" fn fallback(data: *mut f32, _input: *const f32) {
    // SAFETY: all test buffers include a writable first float.
    unsafe { data.write(123.0) }
}

pub(in crate::console_insn::legacy) fn translated() -> Math {
    let address = reference as *const () as usize;
    let mut orig = [0; 128];
    read_checked(address as u64, &mut orig).unwrap();
    let len = Decoder::new(64, &orig, DecoderOptions::NONE)
        .into_iter()
        .find(|i| i.mnemonic() == iced_x86::Mnemonic::Ret)
        .unwrap()
        .next_ip() as usize;
    let (out, count) = compile(&orig[..len], fallback as *const () as usize).unwrap();
    assert_eq!(count, 3);
    // The last eight bytes hold the absolute fallback address.
    for i in Decoder::new(64, &out[..out.len() - 8], DecoderOptions::NONE) {
        assert!(!i.is_invalid());
        assert!(!i.cpuid_features().iter().any(|f| matches!(
            f,
            iced_x86::CpuidFeature::AVX2 | iced_x86::CpuidFeature::FMA
        )));
    }
    assert!(compile(&orig[..len - 1], address).is_none());
    assert!(compile(&orig[..len + 1], address).is_none());
    orig[0] = 0xc3;
    assert!(compile(&orig[..len], address).is_none());
    // SAFETY: dedicated executable page with a verified self-contained test ABI.
    unsafe { std::mem::transmute::<usize, Math>(publish(address, &out).unwrap()) }
}

#[test]
fn memory_fma_matches_fused_rounding_and_declines_unsupported_controls() {
    if !std::is_x86_feature_detected!("avx") {
        return;
    }
    let target = translated();
    let mut data = Block([0.; 1024]);
    let mut other = Block([0.; 1024]);
    let mut input = Block([0.; 1024]);
    let mut seed = 17u32;
    let mut draw = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f32::from_bits((seed & 0x807f_ffff) | ((115 + (seed >> 24) % 23) << 23))
    };
    let mut saved = 0u32;
    // SAFETY: only the current thread's MXCSR is changed, with a matching restore.
    unsafe { std::arch::asm!("stmxcsr [{}]",in(reg)&mut saved,options(nostack)) };
    let set = |v: u32| unsafe { std::arch::asm!("ldmxcsr [{}]",in(reg)&v,options(nostack)) };
    let status = || {
        let mut v = 0u32;
        unsafe { std::arch::asm!("stmxcsr [{}]",in(reg)&mut v,options(nostack)) };
        v
    };
    for n in 0..4096 {
        for v in input.0[..4].iter_mut().chain(&mut data.0[..48]) {
            *v = draw();
        }
        if n == 0 {
            input.0[0] = 1.0 + f32::EPSILON;
            input.0[1] = -1.0;
            data.0[16] = 1.0 - f32::EPSILON;
        }
        other.0[..48].copy_from_slice(&data.0[..48]);
        let control = if n % 2 == 0 { 0x1f80 } else { 0x9fc0 };
        set(control);
        // SAFETY: aligned, disjoint, fully resident source and output pages.
        unsafe { target(data.0.as_mut_ptr(), input.0.as_ptr()) };
        let got = status();
        set(saved);
        if n == 0 {
            assert_eq!(data.0[0], -f32::EPSILON * f32::EPSILON);
        }
        if std::is_x86_feature_detected!("fma") {
            set(control);
            unsafe { reference(other.0.as_mut_ptr(), input.0.as_ptr()) };
            let want = status();
            set(saved);
            assert_eq!(got, want, "status case {n}");
            assert_eq!(
                data.0[..48].iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                other.0[..48]
                    .iter()
                    .map(|x| x.to_bits())
                    .collect::<Vec<_>>(),
                "case {n}"
            );
        }
    }
    for (offset, source, control) in [
        (0, 0, 0x3f80),
        (0, 0, 0x1f00),
        (1, 0, 0x1f80),
        (1020, 0, 0x1f80),
        (0, 1023, 0x1f80),
    ] {
        data.0[offset] = 0.;
        set(control);
        // SAFETY: these modes must tail-call the one-word fallback.
        unsafe {
            target(
                data.0.as_mut_ptr().add(offset),
                input.0.as_ptr().add(source),
            )
        };
        let got = status();
        set(saved);
        assert_eq!(got, control);
        assert_eq!(data.0[offset], 123.);
    }
    eprintln!("4096 packed fused cases including cancellation and five fallback controls");
}
