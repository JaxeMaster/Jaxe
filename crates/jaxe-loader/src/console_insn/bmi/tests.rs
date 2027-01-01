use super::super::emulate;
use super::*;
use windows_sys::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, EXCEPTION_RECORD};

const BOTH: Missing = Missing {
    bmi1: true,
    bmi2: true,
};
const NONE: Missing = Missing {
    bmi1: false,
    bmi2: false,
};

// These are static test instructions in the test binary's text section.
// Only their bytes are read. Unsupported CPUs never execute them.
#[unsafe(naked)]
unsafe extern "C" fn alias_blsr() {
    std::arch::naked_asm!("blsr r11, r11", "ret");
}

fn context(ip: u64) -> CONTEXT {
    CONTEXT {
        Rip: ip,
        R11: 0x8000_0000_0000_0100,
        EFlags: 0x202,
        ..Default::default()
    }
}

#[test]
fn legacy_blsr_handles_original_r11_and_advances_once() {
    // Limit the simulated hardware and executable registration to a child.
    const NAME: &str =
        "console_insn::bmi::tests::legacy_blsr_handles_original_r11_and_advances_once";
    if std::env::var_os("BMI_FIXTURE_CHILD").is_none() {
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME])
            .env("BMI_FIXTURE_CHILD", "1")
            .output()
            .unwrap();
        assert!(
            run.status.success() && String::from_utf8_lossy(&run.stdout).contains("1 passed"),
            "{} {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        return;
    }
    let ip = alias_blsr as *const () as u64;
    let mut ctx = context(ip);
    let mut record = EXCEPTION_RECORD {
        ExceptionCode: windows_sys::Win32::Foundation::EXCEPTION_ILLEGAL_INSTRUCTION,
        ExceptionAddress: ip as *mut _,
        ..Default::default()
    };

    let base = query(ip).unwrap().AllocationBase as usize;
    let image = crate::LoadedImage::test_image(base);
    // Initial mapping and inspection must not activate emulation. The
    // normal execution path registers images loaded before it was enabled.
    crate::threads::mapped(&image).unwrap();
    crate::threads::enable_legacy_bmi(NONE);
    // SAFETY: synthetic fault with an intact executable instruction.
    assert_eq!(unsafe { emulate(&mut ctx, &record) }, 0);
    assert_eq!((ctx.Rip, ctx.R11), (ip, context(ip).R11));
    crate::threads::enable_legacy_bmi(BOTH);
    record.ExceptionFlags = 1;
    // SAFETY: simulate a non-continuable exception at the same static code.
    assert_eq!(unsafe { emulate(&mut ctx, &record) }, 0);
    record.ExceptionFlags = 0;
    record.ExceptionAddress = (ip + 1) as *mut _;
    // SAFETY: valid context with a deliberately different reported address.
    assert_eq!(unsafe { emulate(&mut ctx, &record) }, 0);
    assert_eq!((ctx.Rip, ctx.R11, ctx.EFlags), (ip, context(ip).R11, 0x202));
    record.ExceptionAddress = ip as *mut _;
    let mut info = EXCEPTION_POINTERS {
        ExceptionRecord: &mut record,
        ContextRecord: &mut ctx,
    };
    // SAFETY: both records live for the call and refer to our static fixture.
    assert_eq!(unsafe { crate::crash::handler(&mut info) }, -1);
    assert_eq!(ctx.R11, 1 << 63);
    assert_eq!(ctx.Rip, ip + 5);
    assert_eq!(ctx.EFlags, 0x282);
    crate::threads::unmapped(base);
    let mut absent = context(ip);
    // SAFETY: same test instruction, registration has been removed.
    assert_eq!(unsafe { emulate(&mut absent, &record) }, 0);
    assert_eq!((absent.Rip, absent.R11), (ip, context(ip).R11));
    // Late DLLs go through the same mapping callback after activation.
    crate::threads::mapped(&image).unwrap();
    // SAFETY: reusing the same executable fixture and saved input state.
    assert_eq!(unsafe { emulate(&mut absent, &record) }, -1);
    assert_eq!((absent.Rip, absent.R11), (ip + 5, 1 << 63));
    assert_eq!(HANDLED.load(Ordering::Relaxed), 2);
    assert!(super::super::sites_text().contains("legacy BMI 2"));
    crate::threads::unmapped(base);
}

fn decode(bytes: &[u8]) -> Instruction {
    Decoder::with_ip(64, bytes, 0x1000, DecoderOptions::NONE).decode()
}

#[test]
fn malformed_or_unrelated_instructions_never_change_context() {
    for bytes in [
        &[0x0f, 0x0b][..],         // UD2
        &[0xf3, 0x0f, 0xbc, 0xc0], // TZCNT
        &[0xf3, 0x0f, 0xbd, 0xc0], // LZCNT
        &[0xc4, 0xe2, 0xf8],       // truncated
        &[0xc5, 0xfd, 0xef, 0xc0], // VPXOR
        &[0x90],
    ] {
        let mut ctx = context(0x1000);
        let before = (ctx.Rip, ctx.R11, ctx.EFlags, ctx.Rax);
        assert!(apply(&mut ctx, &decode(bytes), BOTH).is_none());
        assert_eq!(before, (ctx.Rip, ctx.R11, ctx.EFlags, ctx.Rax));
    }
}

// Read the exact instruction from a naked function. Every fixture below
// explicitly includes 15 bytes of trailing padding.
macro_rules! instruction {
    ($op:literal) => {{
        #[unsafe(naked)]
        unsafe extern "C" fn fixture() {
            std::arch::naked_asm!($op, "ret", ".fill 15,1,0x90");
        }
        // SAFETY: the assembler supplies at least 15 readable bytes.
        let bytes = unsafe { std::slice::from_raw_parts(fixture as *const u8, 15) };
        decode(bytes)
    }};
}

#[test]
fn memory_inputs_are_captured_before_aliasing_writes_and_fail_closed() {
    let words = [0x100u64, 0x1234, u64::MAX];
    let mut ctx = context(0x1000);
    ctx.R11 = words.as_ptr() as u64;
    ctx.Rcx = 1;
    let ins = instruction!("blsr r11, qword ptr [r11+rcx*8]");
    assert!(apply(&mut ctx, &ins, NONE).is_none());
    assert_eq!(ctx.R11, words.as_ptr() as u64);
    apply(&mut ctx, &ins, BOTH).unwrap();
    assert_eq!(ctx.R11, 0x1230);
    assert_eq!(ctx.Rip, ins.next_ip());
    assert_eq!(words[1], 0x1234);
    let mut ctx = context(0x1000);
    ctx.R11 = 0;
    let before = (ctx.Rip, ctx.R11, ctx.EFlags);
    assert!(apply(&mut ctx, &ins, BOTH).is_none());
    assert_eq!((ctx.Rip, ctx.R11, ctx.EFlags), before);
    ctx.R11 = words.as_ptr() as u64;
    let seg = instruction!("blsr r11, qword ptr gs:[r11]");
    assert!(apply(&mut ctx, &seg, BOTH).is_none());
    assert_eq!(ctx.R11, words.as_ptr() as u64);
    let ins = instruction!("blsr r11d, dword ptr [r11+16]");
    apply(&mut ctx, &ins, BOTH).unwrap();
    assert_eq!(ctx.R11, 0xffff_fffe);
}

#[test]
fn mulx_overlapping_implicit_input_and_destinations() {
    let mut ctx = context(0x1000);
    ctx.Rdx = u64::MAX;
    ctx.Rcx = 5;
    let mul = instruction!("mulx rdx, rcx, rcx");
    apply(&mut ctx, &mul, BOTH).unwrap();
    assert_eq!((ctx.Rdx, ctx.Rcx), (4, u64::MAX - 4));
    let mul = instruction!("mulx eax, eax, edx");
    ctx.Rdx = u64::MAX;
    apply(&mut ctx, &mul, BOTH).unwrap();
    assert_eq!(ctx.Rax, 0xffff_fffe);
}

#[test]
fn guarded_and_split_regions_are_declined_without_consuming_the_guard() {
    use windows_sys::Win32::System::Memory::{
        MEM_RELEASE, MEM_RESERVE, VirtualAlloc, VirtualFree, VirtualProtect,
    };
    // SAFETY: reserve two fresh data pages in this test process.
    let pages = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            8192,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        )
    };
    assert!(!pages.is_null());
    let at = pages as u64;
    let mut previous = 0;
    // SAFETY: the second page belongs to our reservation.
    assert_ne!(
        unsafe {
            VirtualProtect(
                pages.add(4096),
                4096,
                PAGE_READWRITE | PAGE_GUARD,
                &mut previous,
            )
        },
        0
    );
    let last = read_word(at + 4092, 4);
    let split = read_word(at + 4092, 8);
    let guard = read_word(at + 4096, 4);
    let after = query(at + 4096);
    // SAFETY: release exactly this fresh reservation.
    assert_ne!(unsafe { VirtualFree(pages, 0, MEM_RELEASE) }, 0);
    assert_eq!(last, Some(0));
    assert_eq!(split, None);
    assert_eq!(guard, None);
    assert_ne!(after.unwrap().Protect & PAGE_GUARD, 0);
}

#[test]
fn vector_conversions_and_real_traps_are_left_for_the_caller() {
    let mut ctx = context(0x1000);
    let mut output = [0x55aau16; 8];
    ctx.R11 = output.as_mut_ptr() as u64;
    for ins in [
        instruction!("vcvtps2ph xmmword ptr [r11], ymm0, 0"),
        instruction!("vcvtph2ps ymm0, xmmword ptr [r11]"),
        instruction!("ud2"),
    ] {
        let orig = (ctx.Rip, ctx.R11, ctx.EFlags, ctx.MxCsr);
        assert!(apply(&mut ctx, &ins, BOTH).is_none());
        assert_eq!((ctx.Rip, ctx.R11, ctx.EFlags, ctx.MxCsr), orig);
        assert_eq!(output, [0x55aa; 8]);
    }
}

// Compare the production evaluator with an independent hardware oracle.
// The emulator never uses intrinsics for the feature it is replacing.
#[test]
#[ignore = "requires native BMI1 and BMI2 for a differential reference"]
fn native_integer_results_and_defined_flags_match() {
    assert!(std::is_x86_feature_detected!("bmi1") && std::is_x86_feature_detected!("bmi2"));
    let values = [
        0,
        1,
        2,
        3,
        31,
        32,
        63,
        64,
        65,
        255,
        256,
        0x4010,
        0x201f,
        0x013f,
        0xffff,
        0x8000_0000,
        0xffff_ffff,
        1 << 32,
        1 << 63,
        u64::MAX,
        0xa53c_d14a_5a87_0f54,
    ];
    let mut cases = 0;
    macro_rules! compare {
        ($op:literal,$flags:expr) => {{
            let ins = instruction!($op);
            for &a in &values {
                for &b in &values {
                    let mut ctx = context(0x1000);
                    ctx.EFlags = 0xad7;
                    ctx.Rdx = a;
                    ctx.Rcx = b;
                    ctx.Rax = u64::MAX;
                    ctx.R9 = 7;
                    let mut out = ctx.Rax;
                    let mut lo = ctx.R9;
                    let native: u64;
                    // SAFETY: CPU features checked. Only register operands,
                    // all outputs declared, pushfq/pop balance the stack.
                    unsafe {
                        std::arch::asm!($op,"pushfq","pop r8",
                            in("rdx") a, in("rcx") b, inout("rax") out, inout("r9") lo,
                            out("r8") native);
                    }
                    apply(&mut ctx, &ins, BOTH).unwrap();
                    let expected_flags = (0xad7 & !($flags)) | ((native as u32) & ($flags));
                    assert_eq!((ctx.Rax,ctx.R9,ctx.Rdx,ctx.Rcx,ctx.EFlags,ctx.Rip),
                        (out,lo,a,b,expected_flags,ins.next_ip()),"{} a={a:x} b={b:x}",$op);
                    cases += 1;
                }
            }
        }};
    }
    const STATUS: u32 = CF | ZF | SF | OF;
    compare!("andn rax, rdx, rcx", STATUS);
    compare!("andn eax, edx, ecx", STATUS);
    compare!("bextr rax, rdx, rcx", CF | ZF | OF);
    compare!("bextr eax, edx, ecx", CF | ZF | OF);
    compare!("blsi rax, rdx", STATUS);
    compare!("blsi eax, edx", STATUS);
    compare!("blsmsk rax, rdx", STATUS);
    compare!("blsmsk eax, edx", STATUS);
    compare!("blsr rax, rdx", STATUS);
    compare!("blsr eax, edx", STATUS);
    compare!("bzhi rax, rdx, rcx", STATUS);
    compare!("bzhi eax, edx, ecx", STATUS);
    compare!("mulx rax, r9, rcx", 0);
    compare!("mulx eax, r9d, ecx", 0);
    compare!("pdep rax, rdx, rcx", 0);
    compare!("pdep eax, edx, ecx", 0);
    compare!("pext rax, rdx, rcx", 0);
    compare!("pext eax, edx, ecx", 0);
    compare!("rorx rax, rdx, 95", 0);
    compare!("rorx eax, edx, 95", 0);
    compare!("sarx rax, rdx, rcx", 0);
    compare!("sarx eax, edx, ecx", 0);
    compare!("shlx rax, rdx, rcx", 0);
    compare!("shlx eax, edx, ecx", 0);
    compare!("shrx rax, rdx, rcx", 0);
    compare!("shrx eax, edx, ecx", 0);
    eprintln!("{cases} native BMI comparisons");
    assert_eq!(cases, 26 * values.len() * values.len());
}
