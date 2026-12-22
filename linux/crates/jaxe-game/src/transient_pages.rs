use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::frame_rate::Patched;
use crate::resolution::{Site, install_sites, matches};

const PAGE: u64 = 1 << 16;
const HELD: usize = 0x75eaeb8;
const TITLE_FLAGS: u64 = 0x280;

pub(crate) const ROOM_PAGES: u64 = 0x2_0000;

const ARRAY_USES: [Site; 4] = [
    Site { at: 0x2473fa1, what: "the transient page array (lea r11)", bytes: &[0x4c, 0x8d, 0x1d, 0x38, 0x6f, 0x17, 0x05] },
    Site { at: 0x2474079, what: "the transient page array (lea r11)", bytes: &[0x4c, 0x8d, 0x1d, 0x60, 0x6e, 0x17, 0x05] },
    Site { at: 0x24740ec, what: "the transient page array (lea r11)", bytes: &[0x4c, 0x8d, 0x1d, 0xed, 0x6d, 0x17, 0x05] },
    Site { at: 0x5eb278d, what: "the transient page array (lea r8)", bytes: &[0x4c, 0x8d, 0x05, 0x4c, 0x87, 0x73, 0x01] },
];

const CHECK: Site = Site {
    at: 0x2473e74,
    what: "the transient pool's check of what a set of render resources asks",
    bytes: &[
        0x48, 0x8b, 0x0d, 0x3d, 0x70, 0x17, 0x05, 0x48, 0x89, 0x45, 0xe0, 0x48, 0xc1, 0xe1, 0x10, 0x48, 0x39, 0xc8,
        0x76, 0x01, 0xcc,
    ],
};

const ALLOCATE: Site = Site {
    at: 0x5f3fcd0,
    what: "the title's call of XMemAllocatePhysicalPages",
    bytes: &[0xff, 0x25, 0x3a, 0x3d, 0x85, 0x00],
};

static BASE: AtomicUsize = AtomicUsize::new(0);
static ARRAY: AtomicUsize = AtomicUsize::new(0);
static GROWING: Mutex<()> = Mutex::new(());

pub(crate) fn room() -> u64 {
    if ARRAY.load(Ordering::Acquire) == 0 { crate::ultrawide::STOCK_POOL_PAGES as u64 } else { ROOM_PAGES }
}

fn lea_code(site: &Site, base: usize, to: usize) -> Option<Vec<u8>> {
    let end = (base + site.at + site.bytes.len()) as i128;
    let disp = i32::try_from(to as i128 - end).ok()?;
    let mut code = site.bytes[..3].to_vec();
    code.extend(disp.to_le_bytes());
    Some(code)
}

fn stub(grow: usize) -> Vec<u8> {
    // Mid-function call replacing `mov rcx, [rip + HELD]`: preserve RFLAGS, all
    // Win64 volatile GPRs except rcx (which receives `held_for`'s return value),
    // and xmm0-xmm5, while dynamically aligning rsp to 16 bytes before the call.
    let mut code = Vec::with_capacity(140);
    code.extend([
        0x9c,                         // pushfq
        0x50,                         // push rax
        0x52,                         // push rdx
        0x41, 0x50,                   // push r8
        0x41, 0x51,                   // push r9
        0x41, 0x52,                   // push r10
        0x41, 0x53,                   // push r11
        0x55,                         // push rbp
        0x48, 0x89, 0xe5,             // mov rbp, rsp
        0x48, 0x83, 0xe4, 0xf0,       // and rsp, -16
        0x48, 0x81, 0xec, 0x80, 0x00, 0x00, 0x00, // sub rsp, 0x80 (0x20 shadow + 0x60 xmm0-5)
        0xf3, 0x0f, 0x7f, 0x44, 0x24, 0x20,       // movdqu [rsp + 0x20], xmm0
        0xf3, 0x0f, 0x7f, 0x4c, 0x24, 0x30,       // movdqu [rsp + 0x30], xmm1
        0xf3, 0x0f, 0x7f, 0x54, 0x24, 0x40,       // movdqu [rsp + 0x40], xmm2
        0xf3, 0x0f, 0x7f, 0x5c, 0x24, 0x50,       // movdqu [rsp + 0x50], xmm3
        0xf3, 0x0f, 0x7f, 0x64, 0x24, 0x60,       // movdqu [rsp + 0x60], xmm4
        0xf3, 0x0f, 0x7f, 0x6c, 0x24, 0x70,       // movdqu [rsp + 0x70], xmm5
        0x48, 0x89, 0xc1,             // mov rcx, rax
        0x48, 0xb8,                   // movabs rax, grow
    ]);
    code.extend((grow as u64).to_le_bytes());
    code.extend([
        0xff, 0xd0,                   // call rax
        0x48, 0x89, 0xc1,             // mov rcx, rax
        0xf3, 0x0f, 0x6f, 0x44, 0x24, 0x20,       // movdqu xmm0, [rsp + 0x20]
        0xf3, 0x0f, 0x6f, 0x4c, 0x24, 0x30,       // movdqu xmm1, [rsp + 0x30]
        0xf3, 0x0f, 0x6f, 0x54, 0x24, 0x40,       // movdqu xmm2, [rsp + 0x40]
        0xf3, 0x0f, 0x6f, 0x5c, 0x24, 0x50,       // movdqu xmm3, [rsp + 0x50]
        0xf3, 0x0f, 0x6f, 0x64, 0x24, 0x60,       // movdqu xmm4, [rsp + 0x60]
        0xf3, 0x0f, 0x6f, 0x6c, 0x24, 0x70,       // movdqu xmm5, [rsp + 0x70]
        0x48, 0x89, 0xec,             // mov rsp, rbp
        0x5d,                         // pop rbp
        0x41, 0x5b,                   // pop r11
        0x41, 0x5a,                   // pop r10
        0x41, 0x59,                   // pop r9
        0x41, 0x58,                   // pop r8
        0x5a,                         // pop rdx
        0x58,                         // pop rax
        0x9d,                         // popfq
        0xc3,                         // ret
    ]);
    code
}

extern "win64" fn held_for(asked: u64) -> u64 {
    let base = BASE.load(Ordering::Acquire);
    let array = ARRAY.load(Ordering::Acquire);
    let _growing = GROWING.lock().unwrap_or_else(|e| e.into_inner());
    let held_at = (base + HELD) as *mut u64;
    let held = unsafe { held_at.read() };
    let wanted = asked.div_ceil(PAGE);
    if wanted <= held {
        return held;
    }
    if wanted > ROOM_PAGES {
        tracing::error!(asked_mb = asked >> 20, held_mb = held >> 4, "transient pages: a set of render resources asks more than the page array holds");
        return held;
    }
    let allocate: extern "win64" fn(u64, *mut usize, *mut usize) -> i32 = unsafe { std::mem::transmute(base + ALLOCATE.at) };
    let more = (wanted - held) as usize;
    let mut given = more;
    let pages = unsafe { (array as *mut usize).add(held as usize) };
    if allocate(TITLE_FLAGS, &mut given, pages) != 1 || given != more {
        tracing::error!(asked_mb = asked >> 20, held_mb = held >> 4, "transient pages: no memory for the pages a set of render resources asks");
        return held;
    }
    unsafe { held_at.write(wanted) };
    tracing::info!(from_mb = held >> 4, to_mb = wanted >> 4, "transient pages: grown to what a set of render resources asks");
    wanted
}

unsafe fn move_array(base: usize, size: usize) -> Result<Option<usize>, jaxe_loader::replace::ReplaceError> {
    for site in &ARRAY_USES {
        let found = unsafe { matches(base, size, site) };
        if found != Patched::Done {
            tracing::warn!(site = site.what, ?found, "the page array stays in place");
            return Ok(None);
        }
    }
    let first = base + ARRAY_USES[0].at;
    let last = base + ARRAY_USES[3].at + ARRAY_USES[3].bytes.len();
    let Ok(array) = jaxe_linux::mem::near(first..last, (ROOM_PAGES * 8) as usize) else { return Ok(None) };
    let to = array.as_ptr() as usize;
    let codes: Option<Vec<_>> = ARRAY_USES.iter().map(|site| Some((site, lea_code(site, base, to)?))).collect();
    if let Some(codes) = codes && unsafe { install_sites(base, size, "transient page array", &codes) }? {
        return Ok(Some(to));
    }
    jaxe_linux::mem::unmap_near(array);
    Ok(None)
}

unsafe fn hook_check(base: usize, size: usize) -> Result<bool, jaxe_loader::replace::ReplaceError> {
    if unsafe { matches(base, size, &ALLOCATE) } != Patched::Done {
        return Ok(false);
    }
    let grow = held_for as *const () as usize;
    let call = unsafe { jaxe_loader::near::emit_near_stub("the transient pool's growth", base + CHECK.at, |_| Some(stub(grow))) };
    let Some(mut call) = call else {
        return Ok(false);
    };
    call[0] = 0xe8;
    let mut check = call.to_vec();
    check.extend([0x66, 0x90]);
    unsafe { install_sites(base, size, "transient growth", &[(&CHECK, check)]) }
}

#[allow(clippy::missing_safety_doc)]
pub unsafe fn install(base: usize, size: usize) -> Result<(), jaxe_loader::replace::ReplaceError> {
    let Some(array) = unsafe { move_array(base, size) }? else {
        println!("transient pages: the page array stays the title's");
        return Ok(());
    };
    BASE.store(base, Ordering::Release);
    ARRAY.store(array, Ordering::Release);
    if unsafe { hook_check(base, size) }? {
        println!("transient pages: the pool grows when the title's render resources ask for more than it holds");
    } else {
        println!("transient pages: the pool stays at its boot size");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::arch::x86_64::__m128i;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    const STOCK_ARRAY: usize = 0x75eaee0;

    #[test]
    fn the_array_uses_aim_at_the_array_and_can_be_aimed_elsewhere() {
        const IMAGE: usize = 0x1_4000_0000;
        for site in &ARRAY_USES {
            assert_eq!(lea_code(site, IMAGE, IMAGE + STOCK_ARRAY).as_deref(), Some(site.bytes), "{:#x}", site.at);
            let moved = lea_code(site, IMAGE, IMAGE + 0x7000_0000).unwrap();
            assert_eq!(moved[..3], site.bytes[..3]);
            let disp = i32::from_le_bytes(moved[3..].try_into().unwrap()) as i64;
            assert_eq!((IMAGE + site.at + 7) as i64 + disp, (IMAGE + 0x7000_0000) as i64);
        }
        assert_eq!(lea_code(&ARRAY_USES[0], IMAGE, IMAGE + 0x2473fa8 + (1 << 31)), None);
    }

    #[test]
    fn stub_preserves_volatile_registers_flags_and_aligns_stack() {
        static SAW_ASKED: AtomicU64 = AtomicU64::new(0);
        static SAW_ALIGNED: AtomicBool = AtomicBool::new(false);

        #[repr(align(16))]
        struct Probe(u128);

        extern "win64" fn clobber_grow(asked: u64) -> u64 {
            let probe = std::hint::black_box(Probe(0));
            let aligned = std::hint::black_box(&raw const probe.0 as usize).is_multiple_of(16);
            SAW_ASKED.store(asked, Ordering::SeqCst);
            SAW_ALIGNED.store(aligned, Ordering::SeqCst);
            // Deliberately clobber every Win64 volatile register and arithmetic flags.
            unsafe {
                std::arch::asm!(
                    "mov rdx, 0xdead0001",
                    "mov r8,  0xdead0008",
                    "mov r9,  0xdead0009",
                    "mov r10, 0xdead0010",
                    "mov r11, 0xdead0011",
                    "pxor xmm0, xmm0",
                    "pcmpeqd xmm1, xmm1",
                    "pxor xmm2, xmm2",
                    "pcmpeqd xmm3, xmm3",
                    "pxor xmm4, xmm4",
                    "pcmpeqd xmm5, xmm5",
                    "xor eax, eax",
                    out("rax") _,
                    out("rdx") _,
                    out("r8") _,
                    out("r9") _,
                    out("r10") _,
                    out("r11") _,
                    out("xmm0") _,
                    out("xmm1") _,
                    out("xmm2") _,
                    out("xmm3") _,
                    out("xmm4") _,
                    out("xmm5") _,
                );
            }
            asked.wrapping_add(0x55aa)
        }

        let body = stub(clobber_grow as *const () as usize);
        assert!(body.len() <= 256, "stub must fit within MAX_STUB_BYTES (got {})", body.len());
        assert_eq!(body.last().copied(), Some(0xc3));

        let (code, _) = jaxe_linux::mem::code_with_data(&body, 0x1000).unwrap();
        let entry = code.as_ptr() as usize;

        let make_xmm = |i: u128| -> __m128i {
            // SAFETY: 16 bytes to 16 bytes.
            unsafe { std::mem::transmute(i * 0x0101_0101_0101_0101_0101_0101_0101_0101) }
        };

        for pad in [0usize, 8usize] {
            let asked: u64 = 0x1234_5678_9abc_def0;
            let (mut rax, mut rcx, mut rdx) = (asked, 0xc1c1_c1c1_c1c1_c1c1u64, 0xd1d1_d1d1_d1d1_d1d1u64);
            let (mut r8, mut r9, mut r10, mut r11) = (
                0x8888_8888_8888_8888u64,
                0x9999_9999_9999_9999u64,
                0xaaaa_aaaa_aaaa_aaaau64,
                0xbbbb_bbbb_bbbb_bbbbu64,
            );
            let expected_xmm: [u128; 6] = [1, 2, 3, 4, 5, 6].map(|i| i * 0x0101_0101_0101_0101_0101_0101_0101_0101);
            let mut xs = [make_xmm(1), make_xmm(2), make_xmm(3), make_xmm(4), make_xmm(5), make_xmm(6)];
            let before_flags: u64;
            let after_flags: u64;

            SAW_ASKED.store(0, Ordering::SeqCst);
            SAW_ALIGNED.store(false, Ordering::SeqCst);

            // SAFETY: `entry` points to the sealed stub code generated above.
            unsafe {
                std::arch::asm!(
                    "sub rsp, {pad}",
                    "stc",
                    "pushfq",
                    "pop {before_flags}",
                    "call {entry}",
                    "pushfq",
                    "pop {after_flags}",
                    "add rsp, {pad}",
                    entry = in(reg) entry,
                    pad = in(reg) pad,
                    before_flags = out(reg) before_flags,
                    after_flags = out(reg) after_flags,
                    inout("rax") rax,
                    inout("rcx") rcx,
                    inout("rdx") rdx,
                    inout("r8") r8,
                    inout("r9") r9,
                    inout("r10") r10,
                    inout("r11") r11,
                    inout("xmm0") xs[0],
                    inout("xmm1") xs[1],
                    inout("xmm2") xs[2],
                    inout("xmm3") xs[3],
                    inout("xmm4") xs[4],
                    inout("xmm5") xs[5],
                );
            }

            let actual_xmm = xs.map(|v| unsafe { std::mem::transmute::<__m128i, u128>(v) });
            assert_eq!(SAW_ASKED.load(Ordering::SeqCst), asked, "pad={pad}");
            assert!(SAW_ALIGNED.load(Ordering::SeqCst), "stack was not 16-byte aligned for pad={pad}");
            assert_eq!(rcx, asked.wrapping_add(0x55aa), "rcx must hold held_for return value (pad={pad})");
            assert_eq!(rax, asked, "rax must be preserved (pad={pad})");
            assert_eq!(rdx, 0xd1d1_d1d1_d1d1_d1d1u64, "rdx must be preserved (pad={pad})");
            assert_eq!(
                [r8, r9, r10, r11],
                [
                    0x8888_8888_8888_8888u64,
                    0x9999_9999_9999_9999u64,
                    0xaaaa_aaaa_aaaa_aaaau64,
                    0xbbbb_bbbb_bbbb_bbbbu64,
                ],
                "r8-r11 must be preserved (pad={pad})"
            );
            assert_eq!(actual_xmm, expected_xmm, "xmm0-xmm5 must be preserved (pad={pad})");
            assert_eq!(after_flags & 0xcd5, before_flags & 0xcd5, "RFLAGS must be preserved (pad={pad})");
        }
    }

    #[test]
    #[ignore = "title: needs the title's game_scarlett_master.exe in config.toml's game"]
    fn every_site_checks_out_on_the_title() {
        let image = crate::graphics_settings::title_image().expect("game in config.toml holds the title's exe");
        for site in ARRAY_USES.iter().chain([&CHECK, &ALLOCATE]) {
            assert_eq!(unsafe { matches(image.as_ptr() as usize, image.len(), site) }, Patched::Done, "{}", site.what);
        }
    }
}
