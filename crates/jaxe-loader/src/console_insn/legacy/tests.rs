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
    let trial = !std::env::var("JAXE_LEGACY_TRANSLATION").is_ok_and(|v| v.trim() == "0");
    assert_eq!(legacy_translation_enabled(), trial);
    let base = query(probe as *const () as u64).unwrap().AllocationBase as usize;
    let own = crate::LoadedImage::test_image(base);
    crate::threads::mapped(&own).unwrap();
    crate::report_crashes().unwrap();
    assert_eq!(ACTIVE.get(), Some(&ALL));
    if !trial {
        assert!(!bmi::page_query_available());
    }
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
    let trap = Decoder::with_ip(64, &[0x0f, 0x0b], unrelated.Rip, DecoderOptions::NONE).decode();
    assert!(!unsafe { resume(&mut unrelated, &record, trap) });
    assert_eq!(unrelated.Rip, probe as *const () as u64);
    assert!(!token.is_null());
    let input = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
    let mut output = [0xccu8; 172];
    // SAFETY: the probe only accesses the fixed-size buffers above.
    startup::check_dispatch(|| unsafe { probe(input.as_ptr(), output.as_mut_ptr()) });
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
    verify_bmi_leaf(base, &image);
    functions::tests::verify(base, &image);
    vector_tests::verify(base, &image);
    worker_tests::verify(base, &image);
    let ip = image.base() + offset;
    assert_eq!(blake3::hash(&p.bytes), before);
    assert_eq!(
        counts::original(ip as u64).unwrap().mnemonic(),
        Mnemonic::Tzcnt
    );
    // SAFETY: only the self-contained assembly leaf above is invoked. It
    // needs no imports, TLS or initialization, and uses the same Windows ABI.
    let leaf: unsafe extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(ip) };
    let queries = super::super::QUERIES.load(Ordering::Relaxed);
    for x in [0u64, 1, 3, 8, 1 << 63, u64::MAX] {
        assert_eq!(
            unsafe { leaf(x) },
            u64::from(x.leading_zeros()) << 32 | u64::from(x.trailing_zeros())
        );
    }
    assert_eq!(HANDLED.load(Ordering::Relaxed), pre + 12);
    let code_queries = super::super::QUERIES.load(Ordering::Relaxed) - queries;
    check_live_protections(ip as u64);
    unsafe { image.unload() };
    assert!(counts::original(ip as u64).is_none());
    assert!(!bmi::title_code(ip as u64, 5));
    check_private_allocation();
    check_resident_operands();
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
    // These instructions have no memory operands. A resident code page
    // must not require a full region walk for every trap.
    let disabled = std::env::var("JAXE_LEGACY_PAGE_QUERY").is_ok_and(|s| s.trim() == "0");
    if disabled {
        assert!(!bmi::page_query_available());
    }
    // Both 5-byte instructions run six times. The final 14 bytes of a
    // page deliberately take the full check, even for a shorter marker.
    let expected = [ip, ip + 5]
        .into_iter()
        .filter(|addr| !bmi::page_query_available() || addr % 4096 > 4096 - 15)
        .count() as u64
        * 6;
    eprintln!("region walks for 12 count traps: {code_queries}");
    assert_eq!(code_queries, expected, "region walks for 12 count traps");
}

// Only a single, currently readable page qualifies for the short read
// path. Probe the same address after protection changes. The guard must
// remain armed for the application.
fn check_resident_operands() {
    use windows_sys::Win32::System::Memory::{
        MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc, VirtualFree, VirtualProtect,
    };
    // SAFETY: fresh two-page data allocation owned by this test process.
    unsafe {
        let ptr = VirtualAlloc(
            std::ptr::null(),
            8192,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        assert!(!ptr.is_null());
        let addr = ptr as u64;
        ptr.cast::<u64>().write_volatile(17);
        let mut bytes = [0; 8];
        let available = bmi::page_query_available() && functions::enabled();
        assert_eq!(bmi::resident_read(addr, 8), available);
        assert!(read(addr, &mut bytes).is_some());
        assert_eq!(u64::from_le_bytes(bytes), 17);
        assert!(!bmi::resident_read(addr + 4092, 8));
        assert!(read(addr + 4092, &mut bytes).is_some());
        for mode in [PAGE_NOACCESS, PAGE_READWRITE | PAGE_GUARD] {
            let mut old = 0;
            assert_ne!(VirtualProtect(ptr, 4096, mode, &mut old), 0);
            assert!(!bmi::resident_read(addr, 8));
            assert!(read(addr, &mut bytes).is_none());
            assert_eq!(query(addr).unwrap().Protect, mode);
            assert_ne!(VirtualProtect(ptr, 4096, PAGE_READWRITE, &mut old), 0);
            assert_eq!(ptr.cast::<u64>().read_volatile(), 17);
        }
        assert_ne!(VirtualFree(ptr, 0, MEM_RELEASE), 0);
    }
}

// Simulate a stale registration after address reuse. Even if its base is
// listed and the page is executable and resident, private memory is not
// code from an image. Never execute anything from this allocation.
fn check_private_allocation() {
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, MEM_RESERVE, VirtualAlloc, VirtualFree};
    // SAFETY: a fresh read-only executable page in the isolated child.
    let ptr = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            4096,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_EXECUTE_READ,
        )
    };
    assert!(!ptr.is_null());
    // SAFETY: touching one readable byte makes the page resident.
    assert_eq!(unsafe { ptr.cast::<u8>().read_volatile() }, 0);
    bmi::mapped(ptr as usize);
    let allowed = bmi::title_code(ptr as u64, 5);
    bmi::unmapped(ptr as usize);
    // SAFETY: release exactly the allocation made here.
    assert_ne!(unsafe { VirtualFree(ptr, 0, MEM_RELEASE) }, 0);
    assert!(!allowed);
}

// Only change the mapped test copy, never the running executable. Reuse
// the same IP before, during and after each protection change.
fn check_live_protections(ip: u64) {
    use windows_sys::Win32::System::Memory::{PAGE_NOACCESS, VirtualProtect};
    let page = ip & !4095;
    let protect = |at: u64, mode| {
        let mut old = 0;
        // SAFETY: this is a page in the private test copy's code section.
        let ok = unsafe { VirtualProtect(at as *const _, 4096, mode, &mut old) };
        assert_ne!(ok, 0);
        old
    };
    for mode in [PAGE_READONLY, PAGE_NOACCESS, PAGE_EXECUTE_READ | PAGE_GUARD] {
        assert!(bmi::title_code(ip, 5));
        let old = protect(page, mode);
        assert!(!bmi::title_code(ip, 5));
        assert!(counts::original(ip).is_none());
        assert_eq!(query(ip).unwrap().Protect, mode);
        protect(page, old);
        assert!(counts::original(ip).is_some());
    }
    // A check near a page end must validate the whole instruction. Check
    // both the accepted spanning case and a split at a protection boundary.
    let next = page + 4096;
    // A six-byte instruction eight bytes before the page end is local.
    // Neighbouring seven-to-fifteen byte instructions may actually cross.
    let checks = |addr, len, ok| {
        let before = super::super::QUERIES.load(Ordering::Relaxed);
        assert_eq!(bmi::title_code(addr, len), ok);
        super::super::QUERIES.load(Ordering::Relaxed) - before
    };
    // SAFETY: mapped readable test page, bring it into the working set.
    unsafe { std::ptr::read_volatile((next - 8) as *const u8) };
    let local = checks(next - 8, 6, true);
    let span = checks(next - 2, 5, true);
    eprintln!("page edge six-byte local walks={local}, actual crossing walks={span}");
    if bmi::page_query_available() && functions::enabled() && functions::loops() {
        assert_eq!(local, 0);
    }
    assert!(span > 0);
    assert!(!bmi::title_code(next - 8, 0));
    assert!(!bmi::title_code(next - 8, 16));
    let old = protect(next, PAGE_READONLY);
    for bytes_left in 1..=15 {
        for len in 1..=15 {
            let allowed = len <= bytes_left;
            let walks = checks(next - bytes_left as u64, len, allowed);
            if !allowed {
                assert!(walks > 0);
            }
        }
    }
    assert!(bmi::title_code(next - 2, 2));
    assert!(!bmi::title_code(next - 2, 5));
    protect(next, old);
    assert!(bmi::title_code(next - 2, 5));
}

#[path = "vector_tests.rs"]
mod vector_tests;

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

// Compare full destination widths, untouched sources and live arithmetic
// flags on both sides of a low/high-register and aliasing mix.
#[unsafe(naked)]
unsafe extern "system" fn bmi_leaf(_x: u64, _out: *mut u64) {
    std::arch::naked_asm!(
        "mov r9,rcx",
        "mov r10,-1",
        "mov eax,ecx",
        "add eax,eax",
        "pushfq",
        "pop qword ptr [rdx]",
        "rorx r10d,r9d,17",
        "pushfq",
        "pop qword ptr [rdx+8]",
        "mov [rdx+16],r10",
        "rorx eax,r10d,7",
        "mov [rdx+24],rax",
        "rorx r9d,r9d,32",
        "mov [rdx+32],r9",
        "pushfq",
        "pop qword ptr [rdx+40]",
        "andn r11d,eax,r9d",
        "pushfq",
        "pop qword ptr [rdx+48]",
        "mov [rdx+56],r11",
        "andn r10d,r10d,ecx",
        "pushfq",
        "pop qword ptr [rdx+64]",
        "mov [rdx+72],r10",
        "mov [rdx+80],rcx",
        "ret",
        ".fill 128,1,0x90"
    )
}

fn verify_bmi_leaf(base: usize, image: &crate::LoadedImage) {
    let start = bmi_leaf as *const () as usize;
    let copy = image.base() + (start - base);
    let mut bytes = [0; 128];
    read_checked(start as u64, &mut bytes).unwrap();
    let end = Decoder::new(64, &bytes, DecoderOptions::NONE)
        .into_iter()
        .find(|i| i.mnemonic() == Mnemonic::Ret)
        .unwrap()
        .next_ip() as usize;
    let code = &bytes[..end];
    let mut wrong = code.to_vec();
    wrong[end - 1] ^= 1;
    // SAFETY: private mapping of this self-contained leaf before first use.
    unsafe {
        assert_eq!(bmi_native::translate(copy, &wrong, ALL.bmi), [0, 0]);
        assert_eq!(bmi_native::translate(copy, code, ALL.bmi), [3, 2]);
        assert_eq!(bmi_native::translate(copy, code, ALL.bmi), [0, 0]);
    }
    // SAFETY: the same ABI and leaf body as above, now entirely baseline x64.
    let translated: unsafe extern "system" fn(u64, *mut u64) = unsafe { std::mem::transmute(copy) };
    let before = bmi::HANDLED.load(Ordering::Relaxed);
    let run = |op: unsafe extern "system" fn(u64, *mut u64), x: u64| {
        let mut out = [0u64; 11];
        // SAFETY: both leaves write exactly 11 words to the output.
        unsafe { op(x, out.as_mut_ptr()) };
        for i in [0, 1, 5] {
            out[i] &= 0x8d5;
        } // arithmetic flags
        for i in [6, 8] {
            out[i] &= 0x8c1;
        } // defined ANDN flags
        out
    };
    for x in [
        0,
        1,
        1 << 30,
        1 << 31,
        1 << 63,
        u64::MAX,
        0x1234_5678_fedc_ba98,
    ] {
        let actual = run(translated, x);
        let a = (x as u32).rotate_right(17);
        let b = a.rotate_right(7);
        let c = !b & x as u32;
        let d = !a & x as u32;
        let flags = |v: u32| u64::from(v == 0) << 6 | u64::from(v >> 31) << 7;
        let f = actual[0];
        assert_eq!(
            actual,
            [
                f,
                f,
                a.into(),
                b.into(),
                x as u32 as u64,
                f,
                flags(c),
                c.into(),
                flags(d),
                d.into(),
                x
            ]
        );
        if std::is_x86_feature_detected!("bmi1") && std::is_x86_feature_detected!("bmi2") {
            assert_eq!(actual, run(bmi_leaf, x));
        }
    }
    assert_eq!(bmi::HANDLED.load(Ordering::Relaxed), before);
}

#[path = "worker_tests.rs"]
mod worker_tests;
