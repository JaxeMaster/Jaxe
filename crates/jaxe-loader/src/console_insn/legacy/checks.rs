use super::tests::ALL;
use super::*;

// Independent comparisons include float format boundaries and every half
// bit pattern. Only the reference instruction needs native F16C.
#[test]
#[ignore = "uses native F16C as an independent reference"]
fn half_rounding_and_nan_payloads() {
    assert!(std::is_x86_feature_detected!("f16c") && std::is_x86_feature_detected!("avx"));
    let mut random = 1u32;
    for h in 0..=u16::MAX {
        let f: u32;
        // SAFETY: F16C checked, register-only conversion.
        unsafe {
            std::arch::asm!("vmovd xmm0,{h:e}","vcvtph2ps xmm0,xmm0","vmovd {f:e},xmm0",
            h=in(reg) u32::from(h),f=out(reg) f,out("xmm0") _,options(nostack))
        };
        assert_eq!(fp::expand(h, &mut 0x1f80), f, "expand {h:x}");
        random = random.wrapping_mul(1664525).wrapping_add(1013904223);
        for x in [random, f, f.wrapping_add(0x1000)] {
            macro_rules! reference {
                ($rc:literal)=>{{
                    let out:u32;
                    // SAFETY: F16C checked above. A low dword is returned.
                    unsafe {std::arch::asm!("vmovd xmm0,{x:e}",concat!("vcvtps2ph xmm0,xmm0,",$rc),"vmovd {y:e},xmm0",
                        x=in(reg)x,y=out(reg)out,out("xmm0") _,options(nostack))}
                    assert_eq!(fp::narrow(x,$rc,&mut 0x1f80),out as u16,"narrow {x:x} mode {}",$rc);
                }}
            }
            reference!(0);
            reference!(1);
            reference!(2);
            reference!(3);
        }
    }
}

fn decode(bytes: &[u8]) -> Instruction {
    Decoder::with_ip(64, bytes, 0x1000, DecoderOptions::NONE).decode()
}

#[test]
fn scalar_width_carry_overflow_and_zero() {
    let mut ctx = CONTEXT::default();
    for (prefix, flag) in [(0x66, CF), (0xf3, OF)] {
        for wide in [false, true] {
            let ins = decode(&[
                prefix,
                if wide { 0x48 } else { 0x40 },
                0x0f,
                0x38,
                0xf6,
                0xc1,
            ]);
            assert!(eligible(&ins, ALL));
            assert!(!eligible(&ins, Missing::default()));
            let max = if wide { u64::MAX } else { u64::from(u32::MAX) };
            for a in [0, 1, max - 1, max] {
                for b in [0, 1, max - 1, max] {
                    for cin in [0, 1] {
                        ctx.Rax = a;
                        ctx.Rcx = b;
                        ctx.EFlags = (0xad7 & !flag) | (flag * cin);
                        let expected = u128::from(a) + u128::from(b) + u128::from(cin);
                        scalar(&mut ctx, &ins).unwrap();
                        assert_eq!(ctx.Rax, expected as u64 & max);
                        assert_eq!(
                            ctx.EFlags,
                            (0xad7 & !flag) | (flag * u32::from(expected > u128::from(max)))
                        );
                    }
                }
            }
        }
    }
    for (prefix, width) in [
        (&[0x66, 0xf3][..], 16u32),
        (&[0xf3][..], 32),
        (&[0xf3, 0x48][..], 64),
    ] {
        for code in [0xbc, 0xbd] {
            let ins = decode(&[prefix, &[0xf, code, 0xc1]].concat());
            for value in [0u64, 1, 1 << (width - 1), 3] {
                ctx.Rax = u64::MAX;
                ctx.Rcx = value;
                ctx.EFlags = 0xad7;
                scalar(&mut ctx, &ins).unwrap();
                let n = if code == 0xbc {
                    value.trailing_zeros().min(width)
                } else {
                    (value << (64 - width)).leading_zeros().min(width)
                };
                assert_eq!(
                    ctx.Rax,
                    u64::from(n) | if width == 16 { !0xffff } else { 0 }
                );
                assert_eq!(
                    ctx.EFlags & (CF | ZF),
                    (CF * u32::from(value == 0)) | (ZF * u32::from(n == 0))
                );
            }
        }
    }
}

#[test]
fn movbe_uses_original_address_and_refuses_code_pages() {
    let mut bytes = [0x55u8; 16];
    let mut ctx = CONTEXT::default();
    for (prefix, len) in [(&[0x66][..], 2), (&[][..], 4), (&[0x48][..], 8)] {
        let put = decode(&[prefix, &[0xf, 0x38, 0xf1, 0x08]].concat());
        let get = decode(&[prefix, &[0xf, 0x38, 0xf0, 0x00]].concat());
        bytes.fill(0x55);
        ctx.Rcx = 0x0102_0304_0506_0708;
        let old = bytes.as_mut_ptr() as u64;
        ctx.Rax = old;
        scalar(&mut ctx, &put).unwrap();
        assert_eq!(&bytes[..len], &ctx.Rcx.to_be_bytes()[8 - len..]);
        assert!(bytes[len..].iter().all(|&b| b == 0x55));
        scalar(&mut ctx, &get).unwrap();
        let mask = u64::MAX >> ((8 - len) * 8);
        assert_eq!(
            ctx.Rax,
            (ctx.Rcx & mask) | if len == 2 { old & !mask } else { 0 }
        );
    }
    assert!(!accessible(decode as *const () as u64, 4, true));
    assert!(!accessible(0, 4, true));
    assert!(!accessible(bytes.as_ptr() as u64, 33, true));
}

#[test]
fn unsupported_faults_and_missing_extended_state_are_declined() {
    let mut c = CONTEXT::default();
    let ins = decode(&[0xc5, 0xfd, 0xef, 0xc0]);
    assert!(eligible(&ins, ALL));
    // SAFETY: no XState flag, so no extended storage may be accessed.
    assert!(unsafe { vector::execute(&mut c, &ins) }.is_none());
    for bytes in [
        &[0x0f, 0x0b][..],
        &[0xc5, 0xf8, 0x77],
        &[0x90],
        &[0xc4, 0xe2],
    ] {
        assert!(!eligible(&decode(bytes), ALL));
    }
}

#[test]
fn automatic_selection_covers_each_combination_and_respects_rollback() {
    // All ten input bits vary independently, including mixed-feature CPUs
    // and guests with selected extensions hidden by a hypervisor.
    for bits in 0..1024u32 {
        let has = |n: u32| bits & (1u32 << n) != 0;
        let host = Host {
            avx: has(0),
            sse42: has(1),
            avx2: has(2),
            bmi1: has(3),
            bmi2: has(4),
            fma: has(5),
            f16c: has(6),
            movbe: has(7),
            adx: has(8),
            lzcnt: has(9),
        };
        let auto = host.automatic(None, None);
        assert!(host.automatic(Some(" 0 "), None).is_none());
        assert_eq!(host.automatic(Some("1"), Some("1")), auto);
        if bits & 7 != 3 {
            assert_eq!(auto, None);
            continue;
        }
        let m = auto.unwrap();
        assert_eq!(m.bmi.bmi1, !has(3));
        assert_eq!(m.bmi.bmi2, !has(4));
        assert_eq!(m.tzcnt, !has(3));
        assert_eq!(m.fma, !has(5));
        assert_eq!(m.f16c, !has(6));
        assert_eq!(m.movbe, !has(7));
        assert_eq!(m.adx, !has(8));
        assert_eq!(m.lzcnt, !has(9));
        assert_eq!(
            host.automatic(None, Some("0")),
            Some(Missing {
                bmi: bmi::Missing::default(),
                ..m
            })
        );
    }
}

#[test]
fn detected_avx2_or_disabled_means_no_image_preparation() {
    let host = Host::detect();
    select_legacy_cpu();
    let disabled = std::env::var("JAXE_LEGACY_AVX").is_ok_and(|v| v.trim() == "0");
    assert_eq!(
        selected(),
        host.avx && host.sse42 && !host.avx2 && !disabled
    );
    if !selected() {
        assert!(!legacy_translation_enabled());
        let bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let image = crate::prepare(&bytes).unwrap();
        assert!(prepare_legacy(&image).unwrap().is_none());
        activate();
        assert!(ACTIVE.get().is_none());
        let main = std::thread::spawn(|| 7);
        startup::observe_legacy_startup(&main, || panic!("watching a native launch"));
        assert_eq!(main.join().unwrap(), 7);
    }
}
