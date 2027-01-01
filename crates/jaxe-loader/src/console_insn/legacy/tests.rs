use super::*;
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, EXCEPTION_POINTERS, RemoveVectoredExceptionHandler,
};
pub(super) const ALL: Missing = Missing {
    bmi: bmi::Missing {
        bmi1: true,
        bmi2: true,
    },
    lzcnt: true,
    tzcnt: true,
    adx: true,
    movbe: true,
    fma: true,
    f16c: true,
};

#[unsafe(naked)]
unsafe extern "system" fn counts_leaf(_value: u64) -> u64 {
    std::arch::naked_asm!(
        "tzcnt rax,rcx",
        "lzcnt rdx,rcx",
        "shl rdx,32",
        "or rax,rdx",
        "ret"
    )
}

// Each test marker induces a real Windows exception on modern hardware.
// The first test-only handler presents the following instruction as the
// faulting one. The production handler must handle it and advance RIP.
#[unsafe(naked)]
unsafe extern "system" fn probe(_input: *const f32, _output: *mut u8) {
    std::arch::naked_asm!(
        "vmovups ymm0,[rcx]",
        "mov r11,rdx",
        "mov eax,0x98",
        "ud2",
        "blsr eax,eax",
        "mov [rdx+160],eax",
        "mov eax,7",
        "mov r8d,4",
        "ud2",
        "shlx eax,eax,r8d",
        "mov [rdx+164],eax",
        "ud2",
        "vcvtps2ph xmmword ptr [r11],ymm0,0",
        "ud2",
        "vcvtph2ps ymm1,xmmword ptr [r11]",
        "vmovups [rdx+16],ymm1",
        "ud2",
        "vpaddd ymm2,ymm1,ymm0",
        "vmovups [rdx+48],ymm2",
        "ud2",
        "vfmadd231ps ymm0,ymm1,ymm1",
        "vmovups [rdx+80],ymm0",
        "ud2",
        "vpbroadcastb xmm0,xmm1",
        "vmovups [rdx+112],ymm0",
        "mov r8d,0x76543210",
        "ud2",
        "movbe [rdx+144],r8d",
        "ud2",
        "movbe r9d,[rdx+144]",
        "mov [rdx+148],r9d",
        "xor r8d,r8d",
        "stc",
        "ud2",
        "adcx r8d,r9d",
        "mov [rdx+152],r8d",
        "ud2",
        "adox r8d,r9d",
        "mov [rdx+156],r8d",
        "vzeroupper",
        "ret",
        ".fill 64,1,0x90"
    )
}

static SAW: AtomicUsize = AtomicUsize::new(0);
static FLAGS: AtomicUsize = AtomicUsize::new(0);
unsafe extern "system" fn simulate_missing(p: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: the OS supplies both records. Only our test leaf's annotated
    // instructions are eligible, never other exceptions in this process.
    unsafe {
        let record = &mut *(*p).ExceptionRecord;
        let c = &mut *(*p).ContextRecord;
        let start = probe as *const () as u64;
        let other = ORACLE.load(Ordering::Relaxed) as u64;
        if record.ExceptionCode == windows_sys::Win32::Foundation::EXCEPTION_ILLEGAL_INSTRUCTION
            && ((start..start + 184).contains(&c.Rip)
                || (other != 0 && (other..other + 48).contains(&c.Rip)))
            && (c.Rip as *const u16).read_unaligned() == 0x0b0f
        {
            SAW.fetch_add(1, Ordering::Relaxed);
            FLAGS.store(c.ContextFlags as usize, Ordering::Relaxed);
            c.Rip += 2;
            record.ExceptionAddress = c.Rip as *mut _;
        }
    }
    0
}

#[test]
#[ignore = "uses native Windows AVX state and an isolated copy of the test executable"]
fn real_windows_delivery_and_loader() {
    assert!(std::is_x86_feature_detected!("avx") && std::is_x86_feature_detected!("sse4.2"));
    let exe = std::env::current_exe().unwrap();
    if std::env::var_os("LEGACY_AVX_TEST_CHILD").is_none() {
        let r = std::process::Command::new(exe)
            .args([
                "--ignored",
                "--exact",
                "console_insn::legacy::tests::real_windows_delivery_and_loader",
                "--nocapture",
            ])
            .env("LEGACY_AVX_TEST_CHILD", "1")
            .env_remove("JAXE_LEGACY_AVX")
            .env_remove("JAXE_LEGACY_BMI")
            .output()
            .unwrap();
        eprintln!("{}", String::from_utf8_lossy(&r.stderr));
        assert!(
            r.status.success() && String::from_utf8_lossy(&r.stdout).contains("1 passed"),
            "{:?}",
            r.status
        );
        return;
    }
    let bytes = std::fs::read(&exe).unwrap();
    let mut p = crate::prepare(&bytes).unwrap();
    p.info.characteristics |= jaxe_pe::layout::file_flags::DLL;
    assert!(prepare_legacy(&p).unwrap().is_none());
    let before = blake3::hash(&p.bytes);
    // Only the feature probe is simulated. The actual automatic selector,
    // preparation, registration and exception routing run without switches.
    select(Host {
        avx: true,
        sse42: true,
        ..Host::default()
    });
    assert_eq!(CHOSEN.get(), Some(&Some(ALL)));
    let base = query(probe as *const () as u64).unwrap().AllocationBase as usize;
    let own = crate::LoadedImage::test_image(base);
    crate::threads::mapped(&own).unwrap();
    crate::report_crashes().unwrap();
    assert_eq!(ACTIVE.get(), Some(&ALL));
    // SAFETY: register and remove a test-only handler around the static leaf.
    let token = unsafe { AddVectoredExceptionHandler(1, Some(simulate_missing)) };
    // A real unrelated trap in a registered module must remain unowned.
    let mut unrelated = CONTEXT {
        Rip: probe as *const () as u64,
        ..Default::default()
    };
    let record = EXCEPTION_RECORD {
        ExceptionCode: windows_sys::Win32::Foundation::EXCEPTION_ILLEGAL_INSTRUCTION,
        ExceptionAddress: unrelated.Rip as *mut _,
        ..Default::default()
    };
    assert!(!unsafe { resume(&mut unrelated, &record, &[0x0f, 0x0b]) });
    assert_eq!(unrelated.Rip, probe as *const () as u64);
    assert!(!token.is_null());
    let input = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
    let mut output = [0xccu8; 172];
    unsafe { probe(input.as_ptr(), output.as_mut_ptr()) };
    eprintln!(
        "Windows context flags {:x}, {} markers, {} vector or scalar, {} BMI",
        FLAGS.load(Ordering::Relaxed),
        SAW.load(Ordering::Relaxed),
        HANDLED.load(Ordering::Relaxed),
        bmi::HANDLED.load(Ordering::Relaxed)
    );
    assert_eq!(SAW.load(Ordering::Relaxed), 11);
    assert_eq!(bmi::HANDLED.load(Ordering::Relaxed), 2);
    assert_eq!(HANDLED.load(Ordering::Relaxed), 9);
    let at = |i: usize| u32::from_le_bytes(output[i..i + 4].try_into().unwrap());
    for (i, x) in input.into_iter().enumerate() {
        assert_eq!(at(16 + 4 * i), x.to_bits());
        assert_eq!(at(48 + 4 * i), x.to_bits().wrapping_mul(2));
        assert_eq!(at(80 + 4 * i), (x + x * x).to_bits());
    }
    assert_eq!(output[112..144], [0; 32]);
    assert_eq!(at(144), 0x10325476);
    assert_eq!(at(148), 0x76543210);
    assert_eq!(at(152), 0x76543211);
    assert_eq!(at(156), 0xeca86421);
    assert_eq!(at(160), 0x90);
    assert_eq!(at(164), 112);
    assert_eq!(at(168), 0xcccccccc);
    oracle();
    unsafe { RemoveVectoredExceptionHandler(token) };
    let pre = HANDLED.load(Ordering::Relaxed);
    crate::threads::unmapped(base);
    let dir = std::env::temp_dir().join(format!("jaxe-test-avx-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let offset = counts_leaf as *const () as usize - base;
    let image = crate::load(&p, &dir).unwrap();
    verify_bit_leaf(base, &image);
    let ip = image.base() + offset;
    assert_eq!(blake3::hash(&p.bytes), before);
    assert_eq!(
        counts::original(ip as u64).unwrap().mnemonic(),
        Mnemonic::Tzcnt
    );
    // SAFETY: only the self-contained assembly leaf above is invoked. It
    // needs no imports, TLS or initialization, and uses the same Windows ABI.
    let leaf: unsafe extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(ip) };
    for x in [0u64, 1, 3, 8, 1 << 63, u64::MAX] {
        assert_eq!(
            unsafe { leaf(x) },
            u64::from(x.leading_zeros()) << 32 | u64::from(x.trailing_zeros())
        );
    }
    assert_eq!(HANDLED.load(Ordering::Relaxed), pre + 12);
    unsafe { image.unload() };
    assert!(counts::original(ip as u64).is_none());
    let mut files = std::fs::read_dir(&dir).unwrap();
    let file = files.next().unwrap().unwrap().path();
    assert!(
        files.next().is_none()
            && file
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("jaxe-image-")
    );
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[path = "oracle.rs"]
mod reference;
use reference::{ORACLE, oracle};

// Evaluate the same leaf in the original executable and its prepared copy.
// Different operand registers and a memory destination exercise the
// re-decoder. All accesses stay inside the two private buffers.
#[unsafe(naked)]
unsafe extern "system" fn bit_leaf(_data: *const u8, _out: *mut u8) {
    std::arch::naked_asm!(
        "vmovups ymm0,[rcx]",
        "vmovups ymm1,[rcx+32]",
        "vpand ymm2,ymm0,ymm1",
        "vpandn ymm3,ymm0,[rcx+32]",
        "vpor ymm4,ymm2,ymm3",
        "vpxor ymm5,ymm4,ymm0",
        "vpblendd ymm2,ymm4,ymm5,0xa5",
        "vmovups [rdx],ymm2",
        "vpblendd xmm0,xmm3,xmm1,7",
        "vmovups [rdx+32],xmm0",
        "vperm2i128 ymm3,ymm2,ymm4,0x21",
        "vinserti128 ymm1,ymm3,xmm0,1",
        "vextracti128 [rdx+48],ymm1,1",
        "vbroadcasti128 ymm1,[rcx]",
        "vmovups [rdx+64],ymm1",
        "vpbroadcastd ymm2,dword ptr [rcx+8]",
        "vmovups [rdx+96],ymm2",
        "vpbroadcastq ymm3,qword ptr [rcx+20]",
        "vmovups [rdx+128],ymm3",
        "vbroadcastss xmm2,xmm1",
        "vmovups [rdx+160],xmm2",
        "vpbroadcastd xmm4,xmm3",
        "vmovups [rdx+176],xmm4",
        "vzeroupper",
        "ret"
    )
}
fn verify_bit_leaf(base: usize, image: &crate::LoadedImage) {
    let start = bit_leaf as *const () as usize;
    let copy = image.base() + (start - base);
    // SAFETY: only this leaf's instructions through its final ret are
    // inspected in both module mappings. Windows bounds all reads.
    let mut at = 0;
    let mut changed = 0;
    while at < 240 {
        let mut a = [0u8; 15];
        let mut b = [0u8; 15];
        read((start + at) as u64, &mut a).unwrap();
        read((copy + at) as u64, &mut b).unwrap();
        let original = Decoder::new(64, &a, DecoderOptions::NONE).decode();
        let new = Decoder::new(64, &b, DecoderOptions::NONE).decode();
        assert_eq!(original.len(), new.len());
        if original.mnemonic() == Mnemonic::Ret {
            break;
        }
        if original.cpuid_features() == [CpuidFeature::AVX2] {
            assert_eq!(new.cpuid_features(), [CpuidFeature::AVX], "{original:?}");
            changed += 1;
        } else {
            assert_eq!(original, new)
        }
        at += original.len();
    }
    assert_eq!(changed, 14);
    if !std::is_x86_feature_detected!("avx2") {
        return;
    }
    let mut input = [0u8; 64];
    for (i, b) in input.iter_mut().enumerate() {
        *b = (i * 173 + 18) as u8
    }
    let mut expected = [0u8; 192];
    let mut actual = [0u8; 192];
    // SAFETY: verified instructions in copies of the above self-contained
    // leaf, identical ABI. Reference execution requires native AVX2.
    unsafe {
        bit_leaf(input.as_ptr(), expected.as_mut_ptr());
        let translated: unsafe extern "system" fn(*const u8, *mut u8) = std::mem::transmute(copy);
        translated(input.as_ptr(), actual.as_mut_ptr());
    }
    assert_eq!(actual, expected);
}
