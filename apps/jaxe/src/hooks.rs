//! Hooks in the title's own code, placed before it runs: the table for
//! the build is `jaxe_game::hooks`, the detours are the loader's, and
//! what a hook learns goes to the graphics side.

pub(crate) mod entry_types;
pub(crate) mod loading_stream;
pub(crate) mod script_objects;
pub(crate) mod workers;

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

static FENCE_WAIT_ORIG: AtomicUsize = AtomicUsize::new(0);
static DEFAULT_COMPARE: AtomicUsize = AtomicUsize::new(0);
static FALLBACKS: AtomicU64 = AtomicU64::new(0);
static FAST_HITS: AtomicU64 = AtomicU64::new(0);
static SPIN_HITS: AtomicU64 = AtomicU64::new(0);
static WAKE_HITS: AtomicU64 = AtomicU64::new(0);
static TIMEOUT_HITS: AtomicU64 = AtomicU64::new(0);
static TIMEOUTS: AtomicU64 = AtomicU64::new(0);

/// Installs the native fence wait on the supported retail build unless
/// disabled via `JAXE_OPT_FENCE_WAIT=0`.
pub fn fence_wait(blake3_hex: &str, base: usize) {
    if !jaxe_hle::opt_fence_wait() {
        return;
    }
    let Some(hook) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.fence_wait) else {
        tracing::debug!("hook: fence wait is unavailable for this build");
        return;
    };
    DEFAULT_COMPARE.store(base + hook.default_compare, Ordering::Relaxed);
    let f = hook.wait;
    // SAFETY: this build's entry and signature are known, and the title
    // has not started yet.
    match unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            fence_wait_detour as *const () as usize,
            &FENCE_WAIT_ORIG,
        )
    } {
        Ok(()) => tracing::info!("hook: installed title fence wait"),
        Err(error) => tracing::warn!(%error, "hook: could not install title fence wait"),
    }
}

#[repr(C)]
struct FenceDesc {
    context: usize,
    compare: usize,
}

/// The title's own comparison (`sub rcx, rdx; bt rcx, 37h; setae al`): the
/// fence's value has reached the one asked for when the difference's bit 55
/// is clear.
fn fence_reached(observed: u64, expected: u64) -> bool {
    observed.wrapping_sub(expected) & 0x0080_0000_0000_0000 == 0
}

/// In place of the title's wait for a fence: the fence's value is read
/// straight from the memory the card sees (one load), spun on briefly, and
/// then waited for with `WaitOnAddress`, so that a fence that is already
/// reached costs one load and not a kernel wait. Anything unexpected (a
/// null object or descriptor, a descriptor that is not the ordinary one, a
/// value that is not a number) goes to the title's own function.
extern "system" fn fence_wait_detour(
    obj: *const c_void,
    expected: u64,
    desc: *const FenceDesc,
    mode: u32,
) {
    #[cfg(feature = "diagnostics")]
    let _timing = jaxe_gpu::mip_trace::span(jaxe_gpu::mip_trace::Kind::Fence, 0);
    let fallback = || {
        FALLBACKS.fetch_add(1, Ordering::Relaxed);
        type Original = extern "system" fn(*const c_void, u64, *const FenceDesc, u32);
        // SAFETY: the installed detour saved the original with this ABI.
        let original: Original =
            unsafe { std::mem::transmute(FENCE_WAIT_ORIG.load(Ordering::Acquire)) };
        original(obj, expected, desc, mode);
    };
    if obj.is_null() || desc.is_null() {
        return fallback();
    }
    // SAFETY: the title passes a live descriptor for this call.
    let desc = unsafe { &*desc };
    if desc.context != 0 || desc.compare != DEFAULT_COMPARE.load(Ordering::Relaxed) {
        return fallback();
    }
    type Address = extern "system" fn(*const c_void) -> u64;
    // SAFETY: the title's live fence object has an address method at slot 12.
    let get_address: Address = unsafe {
        let vtable = *obj.cast::<*const usize>();
        std::mem::transmute(*vtable.add(0x60 / size_of::<usize>()))
    };
    let addr = get_address(obj);
    if addr == 0 || addr & 7 != 0 {
        return fallback();
    }
    // SAFETY: the fence owns this aligned qword throughout the call.
    let value = unsafe { &*(addr as *const AtomicU64) };
    let mut observed = value.load(Ordering::Acquire);
    if observed == u64::MAX {
        return fallback();
    }
    if fence_reached(observed, expected) {
        FAST_HITS.fetch_add(1, Ordering::Relaxed);
        return;
    }
    for _ in 0..64 {
        std::hint::spin_loop();
        observed = value.load(Ordering::Acquire);
        if observed == u64::MAX {
            return fallback();
        }
        if fence_reached(observed, expected) {
            SPIN_HITS.fetch_add(1, Ordering::Relaxed);
            return;
        }
    }
    loop {
        // SAFETY: `addr` is an aligned live fence qword and `observed` is a local u64.
        let woken = unsafe {
            jaxe_hle::wait_on_address(addr as *const c_void, (&raw const observed).cast(), 8, 1)
        };
        observed = value.load(Ordering::Acquire);
        if observed == u64::MAX {
            return fallback();
        }
        if fence_reached(observed, expected) {
            let hit = if woken { &WAKE_HITS } else { &TIMEOUT_HITS };
            let hits = hit.fetch_add(1, Ordering::Relaxed) + 1;
            if hits == 1 || (hits >= 64 && hits.is_power_of_two()) || hits.is_multiple_of(4096) {
                tracing::info!(
                    fast_hits = FAST_HITS.load(Ordering::Relaxed),
                    spin_hits = SPIN_HITS.load(Ordering::Relaxed),
                    wake_hits = WAKE_HITS.load(Ordering::Relaxed),
                    timeout_hits = TIMEOUT_HITS.load(Ordering::Relaxed),
                    timeouts = TIMEOUTS.load(Ordering::Relaxed),
                    fallbacks = FALLBACKS.load(Ordering::Relaxed),
                    "hook: title fence wait counters"
                );
            }
            return;
        }
        if !woken {
            TIMEOUTS.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Patches the title's constant buffer uploads in the image at `base` to
/// allocate on 256 bytes of the transient pool, if it is a build we have
/// them for (`jaxe_game::hooks::Hooks::constant_alignments`): a table's
/// constant view in the fed graphics heap is then on 256 bytes of its card
/// buffer, and bound where it is with no copy where no heap view reads it
/// (`jaxe_gpu`'s `draw::table_constants`). Without them such a view is
/// copied into the list's scratch memory there, as any view off 256 bytes
/// is. Call before the title runs.
pub fn constant_uploads(blake3_hex: &str, base: usize) {
    let Some(hooks) =
        jaxe_game::hooks::hooks(blake3_hex).filter(|h| !h.constant_alignments.is_empty())
    else {
        tracing::warn!(
            "hook: none for this build (constant buffer uploads): tables' constant views are copied"
        );
        return;
    };
    let placed = hooks
        .constant_alignments
        .iter()
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet; `mov r8d, 10h` becomes
        // `mov r8d, 100h`.
        .filter(|&&rva| {
            match unsafe {
                jaxe_loader::patch(
                    base + rva,
                    &[0x41, 0xB8, 0x10, 0, 0, 0],
                    &[0x41, 0xB8, 0, 1, 0, 0],
                )
            } {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!("hook: constant alignment at title+{rva:#x} not patched: {e}");
                    false
                }
            }
        })
        .count();
    tracing::debug!(
        "hook: {placed} of {} constant buffer uploads allocate on 256 bytes of the transient pool (bound in place)",
        hooks.constant_alignments.len()
    );
}

/// `mov edx, -2; rol edx, cl; movsxd rdx, edx`: every bit but that of event
/// `cl`, made in 32 bits and widened with its sign.
const EVENT_MASK_32: [u8; 10] = [0xBA, 0xFE, 0xFF, 0xFF, 0xFF, 0xD3, 0xC2, 0x48, 0x63, 0xD2];
/// `mov rdx, -2; rol rdx, cl`: the same made in 64 bits.
const EVENT_MASK_64: [u8; 10] = [0x48, 0xC7, 0xC2, 0xFE, 0xFF, 0xFF, 0xFF, 0x48, 0xD3, 0xC2];

/// Keeps all 40 of the title's wait events in use
/// (`jaxe_game::hooks::Hooks::wait_event_mask`), in the image at `base`.
///
/// For event 31 the title's mask is 0x7FFF_FFFF, which clears the bits of the
/// free events 32 to 39 too. Nobody holds those, so nobody gives them back:
/// 32 are left for the rest of the run, as many as the title has pooled
/// batches. The next one to ask gets the address of place 64, which is one of
/// the title's locks: its wait returns at once while its jobs still run, and
/// giving it back frees event 0 under its holder.
///
/// Call before the title runs. The fault was found in larp #1403 (e87c0bd6,
/// gamingwithhomie, GPL-3.0-or-later).
pub fn wait_events(blake3_hex: &str, base: usize) -> bool {
    let Some(rva) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.wait_event_mask) else {
        tracing::debug!("hook: none for this build (wait events)");
        return false;
    };
    // SAFETY: the table is for this exact image, mapped at `base`, and no
    // title code runs yet; the bytes are compared first and both are whole
    // instructions that set rdx from cl alone.
    match unsafe { jaxe_loader::patch(base + rva, &EVENT_MASK_32, &EVENT_MASK_64) } {
        Ok(()) => {
            tracing::debug!("hook: all 40 of the title's wait events stay in use");
            true
        }
        Err(e) => {
            tracing::warn!("hook: the title can lose 8 of its 40 wait events: {e}");
            false
        }
    }
}

#[cfg(test)]
mod wait_event_tests {
    use super::wait_events;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc,
        VirtualFree,
    };

    /// The title's `take() -> event` and `give(event)`, whole, at their places
    /// in a stand-in image, and the word of free events and the first event
    /// their own operands name.
    const TAKE: (usize, [u8; 48]) = (
        0x55D_43A0,
        [
            0x48, 0x8B, 0x05, 0x59, 0x1B, 0xA1, 0x04, 0xF3, 0x48, 0x0F, 0xBC, 0xC8, 0xBA, 0xFE,
            0xFF, 0xFF, 0xFF, 0xD3, 0xC2, 0x48, 0x63, 0xD2, 0x48, 0x21, 0xC2, 0xF0, 0x48, 0x0F,
            0xB1, 0x15, 0x3E, 0x1B, 0xA1, 0x04, 0x75, 0xE3, 0x48, 0x8D, 0x05, 0xF5, 0x17, 0xA1,
            0x04, 0x48, 0x8D, 0x04, 0xC8, 0xC3,
        ],
    );
    const GIVE: (usize, [u8; 31]) = (
        0x503_0CD0,
        [
            0x48, 0x8D, 0x05, 0xE9, 0x4E, 0xFB, 0x04, 0x29, 0xC1, 0xB8, 0x01, 0x00, 0x00, 0x00,
            0xC1, 0xE9, 0x03, 0xC4, 0xE2, 0xF1, 0xF7, 0xC0, 0xF0, 0x48, 0x09, 0x05, 0x12, 0x52,
            0xFB, 0x04, 0xC3,
        ],
    );
    const FREE: usize = 0x9FE_5F00;
    const FIRST: usize = 0x9FE_5BC0;
    const ALL: u64 = (1 << 40) - 1;

    #[test]
    fn taking_event_31_leaves_the_eight_after_it_free() {
        let hash = jaxe_game::KNOWN_BUILDS[0].blake3;
        // SAFETY: address space of the test's own with the title's code above
        // in it, which touches the one word and returns addresses.
        unsafe {
            let base = VirtualAlloc(std::ptr::null(), 0x9FE_6000, MEM_RESERVE, PAGE_NOACCESS);
            assert!(!base.is_null());
            let base = base as usize;
            for (at, code) in [
                (TAKE.0, &TAKE.1[..]),
                (GIVE.0, &GIVE.1[..]),
                (FREE, &[0; 8]),
            ] {
                let page = VirtualAlloc(
                    (base + at) as *const _,
                    code.len(),
                    MEM_COMMIT,
                    PAGE_EXECUTE_READWRITE,
                );
                assert!(!page.is_null());
                std::ptr::copy_nonoverlapping(code.as_ptr(), (base + at) as *mut u8, code.len());
            }
            let take: extern "system" fn() -> usize = std::mem::transmute(base + TAKE.0);
            let give: extern "system" fn(usize) = std::mem::transmute(base + GIVE.0);
            let free = (base + FREE) as *mut u64;
            // The events `n` holders get with all free before, and what is free after.
            let held = |n: usize| {
                free.write_volatile(ALL);
                let got: Vec<_> = (0..n).map(|_| (take() - base - FIRST) / 8).collect();
                (got, free.read_volatile())
            };
            let places = |n: usize| (0..n).collect::<Vec<_>>();

            let as_the_title = || {
                assert_eq!(held(31), (places(31), ALL << 31 & ALL));
                assert_eq!(held(32), (places(32), 0), "the eight after it are gone");
                assert_eq!(held(33).0[32], 64, "the address of no event");
            };
            as_the_title();
            assert!(!wait_events("another build", base));
            as_the_title();

            assert!(wait_events(hash, base));
            assert_eq!(held(31), (places(31), ALL << 31 & ALL), "as before");
            assert_eq!(held(32), (places(32), 0xFF << 32));
            assert_eq!(held(40), (places(40), 0));
            for place in 0..40 {
                give(base + FIRST + place * 8);
                assert_eq!(free.read_volatile(), 1 << place);
                assert_eq!(take(), base + FIRST + place * 8);
                assert_eq!(free.read_volatile(), 0);
            }
            assert!(!wait_events(hash, base), "the code is ours by now");
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
    }
}

/// Computes the 2 MiB-aligned UI memory pool size for two 3840x2160 legacy UI
/// surfaces plus two `w x h` RGBA8 64 KiB-tiled (`SW_64KB_D_X`, 128x128 px/tile)
/// UI targets. The title asserts at `+0x247AF2D` that at most `0x1FFFFF` bytes
/// remain unused in this pool (Issues #7 & #14).
pub fn ui_pool_bytes_for(w: u32, h: u32) -> u32 {
    let surface_64k = |sw: u32, sh: u32| -> u64 {
        u64::from(sw.div_ceil(128)) * u64::from(sh.div_ceil(128)) * 65_536
    };
    let total = surface_64k(3840, 2160) * 2 + surface_64k(w, h) * 2;
    total.next_multiple_of(2 << 20) as u32
}

/// Patches the Series X (`+0x247AD4A`) and Series S (`+0x247AD45`) UI memory
/// pool sizes in the retail build when a custom output resolution is requested,
/// preventing the `+0x247AF2D` (`exit -2147483645`) assert at `System Init`.
/// On Series S also keep the game's fallback compatible with the requested size.
pub fn custom_resolution(
    blake3_hex: &str,
    base: usize,
    series_s: bool,
    (w, h): (u32, u32),
    legacy_temporal: bool,
) -> Result<(), String> {
    const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
    const UI_POOL_X: usize = 0x0247_AD4A; // mov ecx, 0x04000000 (64 MiB)
    const UI_POOL_S: usize = 0x0247_AD45; // mov eax, 0x05200000 (82 MiB)
    if blake3_hex != RETAIL_BUILD {
        return Ok(());
    }
    // With no host upscaler, stock Series S can still pick console
    // FidelityFX. Test the same fallback used at other resolutions.
    // Reuse the temporal fallback without changing the stock UI pool.
    if legacy_temporal && series_s && (w, h) == (1920, 1080) {
        let (at, old, new) = jaxe_ultrawide::series_s_temporal_patch();
        // SAFETY: approved unstarted image. Check the original selector
        // before removing the conditional move that overrides mode 6.
        unsafe { jaxe_loader::patch(base + at, &old, &new) }
            .map_err(|e| format!("Cannot set the AVX1 temporal fallback. ({e})"))?;
        tracing::info!("resolution: AVX1 Series S 1080p using temporal fallback with host upscaler off");
        return Ok(());
    }
    // Both stock sizes retain their original UI pools.
    if (!series_s && (w, h) == (3840, 2160)) || (series_s && (w, h) == (1920, 1080)) {
        return Ok(());
    }
    // As with ultrawide output, change only the game's own choice. The later
    // upscaler_mode_picked hook still selects mode 7 when Jaxe answers it.
    if series_s && let Some((at, old, new)) = jaxe_ultrawide::series_s_upscaler_patch((w, h)) {
        // SAFETY: the supported image is mapped, no title code runs yet and patch checks the stock bytes.
        unsafe { jaxe_loader::patch(base + at, &old, &new) }.map_err(|e| {
            format!("Cannot set the Series S game upscaler for {w}x{h}. Try 1920x1080. ({e})")
        })?;
        println!("resolution     Series S game upscaler fallback set to temporal for {w}x{h}");
    }
    let pool = ui_pool_bytes_for(w, h);
    let bytes = pool.to_le_bytes();
    let (rva, expected, replacement) = if series_s {
        (
            UI_POOL_S,
            [0xB8, 0x00, 0x00, 0x20, 0x05],
            [0xB8, bytes[0], bytes[1], bytes[2], bytes[3]],
        )
    } else {
        (
            UI_POOL_X,
            [0xB9, 0x00, 0x00, 0x00, 0x04],
            [0xB9, bytes[0], bytes[1], bytes[2], bytes[3]],
        )
    };
    // SAFETY: verified retail build hash and exact stock opcode bytes before patching.
    match unsafe { jaxe_loader::patch(base + rva, &expected, &replacement) } {
        Ok(()) => {
            tracing::info!(
                width = w,
                height = h,
                pool_mb = pool >> 20,
                "hook: UI memory pool patched for custom resolution"
            );
            println!(
                "resolution     UI memory pool adjusted to {} MiB for {w}x{h}",
                pool >> 20
            );
        }
        Err(e) => {
            tracing::warn!("hook: UI pool at title+{rva:#x} not patched: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod ui_pool_tests {
    use super::ui_pool_bytes_for;

    #[test]
    fn series_s_1440p_avoids_the_1080p_only_game_upscaler() {
        // A disposable image containing only the stock selector and UI pool instructions.
        const PICK: usize = 0x007e_9426;
        const POOL: usize = 0x0247_ad45;
        let stock = [0x0f, 0x45, 0xc1];
        let mut image = vec![0u8; POOL + 10];
        let build = jaxe_game::KNOWN_BUILDS[0].blake3;
        for (hash, series_s, size, expected) in [
            (build, true, (1920, 1080), stock),
            (build, false, (2560, 1440), stock),
            ("unknown", true, (2560, 1440), stock),
            (build, true, (2560, 1440), [0x90; 3]),
            (build, true, (1664, 936), [0x90; 3]),
            (build, true, (1280, 720), [0x90; 3]),
            (build, true, (3840, 2160), [0x90; 3]),
        ] {
            image[PICK..PICK + 3].copy_from_slice(&stock);
            image[POOL..].copy_from_slice(&[0xb8, 0, 0, 0x20, 5, 0xb9, 0, 0, 0, 4]);
            super::custom_resolution(hash, image.as_mut_ptr() as usize, series_s, size, false).unwrap();
            assert_eq!(
                image[PICK..PICK + 3],
                expected,
                "{hash} S={series_s} {size:?}"
            );
            if hash == build && size == (2560, 1440) {
                let start = if series_s { POOL + 1 } else { POOL + 6 };
                assert_eq!(image[start..start + 4], (94u32 << 20).to_le_bytes());
            }
        }
        image[PICK..PICK + 3].fill(0);
        let error =
            super::custom_resolution(build, image.as_mut_ptr() as usize, true, (2560, 1440), false)
                .unwrap_err();
        assert!(error.contains("1920x1080"));
        assert_eq!(image[PICK..PICK + 3], [0; 3]);
    }

    #[test]
    fn legacy_series_s_1080p_unhooked_uses_temporal_only_for_the_approved_selector() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
        };
        const PICK: usize = 0x007e_9426;
        let build = jaxe_game::KNOWN_BUILDS[0].blake3;
        // A two-argument selector. EDX enables the Series S choice in ECX.
        // Set EAX to the normal temporal mode first, as in the actual selector.
        let code = [0x85u8, 0xd2, 0xb8, 6, 0, 0, 0, 0x0f, 0x45, 0xc1, 0xc3];
        // SAFETY: private test allocation, complete Win64 leaf and no concurrent calls.
        unsafe {
            let ptr = VirtualAlloc(
                std::ptr::null(),
                PICK + 16,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            );
            assert!(!ptr.is_null());
            let start = ptr.cast::<u8>().add(PICK - 7);
            std::ptr::copy_nonoverlapping(code.as_ptr(), start, code.len());
            let pick: extern "system" fn(u32, u32) -> u32 = std::mem::transmute(start);
            assert_eq!(pick(7, 1), 7);
            assert_eq!(pick(7, 0), 6);
            for (hash, series_s, size, fallback) in [
                (build, true, (1920, 1080), false),
                ("unknown", true, (1920, 1080), true),
                (build, false, (3840, 2160), true),
            ] {
                super::custom_resolution(hash, ptr as usize, series_s, size, fallback).unwrap();
                assert_eq!(pick(7, 1), 7);
            }
            super::custom_resolution(build, ptr as usize, true, (1920, 1080), true).unwrap();
            let result = (pick(7, 1), pick(7, 0), pick(6, 1));
            let mismatch = super::custom_resolution(build, ptr as usize, true, (1920, 1080), true);
            VirtualFree(ptr, 0, MEM_RELEASE);
            assert_eq!(result, (6, 6, 6));
            assert!(mismatch.is_err());
        }
    }

    #[test]
    fn ui_pool_matches_known_console_and_1440p_sizes() {
        assert_eq!(ui_pool_bytes_for(1920, 1080), 0x0520_0000); // 82 MiB (exact Series S stock)
        assert_eq!(ui_pool_bytes_for(2560, 1440), 0x05E0_0000); // 94 MiB (exact another GPL-3.0 project 1440p)
        assert_eq!(ui_pool_bytes_for(3840, 2160), 0x0800_0000); // 128 MiB (exact another GPL-3.0 project 4K S)
        assert_eq!(ui_pool_bytes_for(1664, 936), 0x04E0_0000); // 78 MiB
        assert_eq!(ui_pool_bytes_for(1280, 720), 0x0480_0000); // 72 MiB
    }
}

/// The write-combined heap's size given to the title in place of the
/// console's: the most its allocator's u32 offsets hold, on the heap's
/// 2 MiB pages.
const WC_HEAP: u64 = 0xF000_0000;
/// The alias pool's pages given to the title in place of the console's
/// (2 GiB): the title turns the count into bytes in 32 bits.
const ALIAS_PAGES: u32 = 0x8000;

/// What [`capacities`] sizes for this build that the built-in ultrawide
/// output's patches size too: the write-combined heap's rows and the alias
/// pool. Its patches of the same bytes ran first and left ours finding
/// other bytes there (not patched, the title at the patches' sizes), so
/// they leave them to us; none for a build without a table.
pub fn ultrawide_sizes(blake3_hex: &str) -> jaxe_ultrawide::JaxeSizes {
    match jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.capacities.as_ref()) {
        Some(_) => jaxe_ultrawide::JaxeSizes {
            heap: Some(WC_HEAP),
            alias_pool: true,
        },
        None => jaxe_ultrawide::JaxeSizes::default(),
    }
}

/// `xmem_extheap_alloc_vfn` and `xmem_extheap_free_vfn` as they were.
static WC_HEAP_ALLOC: AtomicUsize = AtomicUsize::new(0);
static WC_HEAP_FREE: AtomicUsize = AtomicUsize::new(0);

/// In place of `xmem_extheap_alloc_vfn(allocator, size, align)`: the
/// function as it was, then the pages of what it handed out are committed
/// if the allocator is the write-combined heap's (`jaxe_gpu::wcdemand`).
extern "system" fn wc_heap_alloc(allocator: u64, size: u64, align: u64) -> u64 {
    // SAFETY: the function as it was, with its arguments.
    let original: extern "system" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(WC_HEAP_ALLOC.load(Ordering::Acquire)) };
    let at = original(allocator, size, align);
    if jaxe_hle::wcdemand::allocated(allocator as usize, at as usize, size as usize) {
        return at;
    }
    // The title has already claimed the range, but no live pages were
    // registered. Undo only the title allocation and return its no-room value.
    original_wc_heap_free(allocator, at);
    0
}

/// In place of `xmem_extheap_free_vfn(allocator, address)`: the pages only
/// this allocation holds are given back, then the function as it was.
extern "system" fn wc_heap_free(allocator: u64, at: u64) -> u64 {
    jaxe_hle::wcdemand::freeing(allocator as usize, at as usize);
    original_wc_heap_free(allocator, at)
}

fn original_wc_heap_free(allocator: u64, at: u64) -> u64 {
    // SAFETY: the function as it was, with its arguments; its `rax` is passed back.
    let original: extern "system" fn(u64, u64) -> u64 =
        unsafe { std::mem::transmute(WC_HEAP_FREE.load(Ordering::Acquire)) };
    original(allocator, at)
}

#[test]
fn wc_heap_refused_commit_returns_zero_and_releases_the_range() {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE,
        VirtualAlloc, VirtualFree, VirtualQuery,
    };

    // The heap installs a process-wide fault handler and the hooks use global entry points.
    if std::env::var_os("JAXE_TEST_WC_CHILD").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "hooks::wc_heap_refused_commit_returns_zero_and_releases_the_range",
            ])
            .env("JAXE_TEST_WC_CHILD", "1")
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&output.stdout);
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && out.contains("1 passed"),
            "{out}{err}"
        );
        return;
    }

    static NEXT: AtomicU64 = AtomicU64::new(0);
    static FREES: AtomicUsize = AtomicUsize::new(0);
    static RELEASED: AtomicU64 = AtomicU64::new(0);
    extern "system" fn allocate(_: u64, _: u64, _: u64) -> u64 {
        NEXT.load(Ordering::Relaxed)
    }
    extern "system" fn free(allocator: u64, at: u64) -> u64 {
        FREES.fetch_add(1, Ordering::Relaxed);
        if allocator == HEAP {
            RELEASED.store(at, Ordering::Relaxed);
        }
        allocator
    }
    fn state(at: u64) -> u32 {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let size = std::mem::size_of_val(&info);
        // SAFETY: the query writes to a matching structure and does not touch the page.
        assert_eq!(
            unsafe { VirtualQuery(at as *const _, &mut info, size) },
            size
        );
        info.State
    }

    const HEAP: u64 = 42;
    const LEN: usize = 8192;
    // SAFETY: reserve two private pages, initially inaccessible.
    let region = unsafe { VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE, PAGE_READWRITE) };
    assert!(!region.is_null());
    let base = region as u64;
    let last = base + LEN as u64 - 1;
    WC_HEAP_ALLOC.store(allocate as *const () as usize, Ordering::Release);
    WC_HEAP_FREE.store(free as *const () as usize, Ordering::Release);
    jaxe_hle::wcdemand::arm(HEAP as usize);
    jaxe_hle::wcdemand::reserved(base as usize, LEN, PAGE_READWRITE);
    assert_eq!(wc_heap_alloc(HEAP, 64, 64), 0);
    NEXT.store(base, Ordering::Relaxed);
    assert_eq!(wc_heap_alloc(HEAP + 1, 64, 64), base);
    assert_eq!(state(base), MEM_RESERVE);
    assert_eq!(wc_heap_alloc(HEAP, 64, 64), base);
    assert_eq!(state(base), MEM_COMMIT);
    assert_eq!(FREES.load(Ordering::Relaxed), 0);

    // Invalid protection forces a real commit refusal without exhausting host memory.
    jaxe_hle::wcdemand::reserved(base as usize, LEN, 0);
    NEXT.store(base + 64, Ordering::Relaxed);
    let result = wc_heap_alloc(HEAP, LEN as u64 - 64, 64);
    assert_eq!(state(last), MEM_RESERVE);
    assert_eq!(result, 0, "returned a range containing reserved pages");
    assert_eq!(FREES.load(Ordering::Relaxed), 1);
    assert_eq!(RELEASED.load(Ordering::Relaxed), base + 64);
    assert_eq!(state(base), MEM_COMMIT);
    assert_eq!(wc_heap_free(HEAP, base), HEAP);
    // A failed range left in the live map would pin its neighbour's page.
    assert_eq!(state(base), MEM_RESERVE);

    // Reuse the range with valid protection. Two allocations share the first page.
    jaxe_hle::wcdemand::reserved(base as usize, LEN, PAGE_READWRITE);
    NEXT.store(base, Ordering::Relaxed);
    assert_eq!(wc_heap_alloc(HEAP, 64, 64), base);
    NEXT.store(base + 64, Ordering::Relaxed);
    assert_eq!(wc_heap_alloc(HEAP, LEN as u64 - 64, 64), base + 64);
    assert_eq!(state(base), MEM_COMMIT);
    assert_eq!(state(last), MEM_COMMIT);
    // SAFETY: both bytes are in the live, writable allocations checked above.
    unsafe {
        (base as *mut u8).write_volatile(1);
        (last as *mut u8).write_volatile(2);
    }
    assert_eq!(wc_heap_free(HEAP, base + 64), HEAP);
    assert_eq!(state(last), MEM_RESERVE);
    assert_eq!(state(base), MEM_COMMIT);
    assert_eq!(wc_heap_free(HEAP, base), HEAP);
    assert_eq!(state(base), MEM_RESERVE);
    assert_eq!(FREES.load(Ordering::Relaxed), 4);
    // SAFETY: release the original reservation in the isolated process.
    assert_ne!(unsafe { VirtualFree(region, 0, MEM_RELEASE) }, 0);
}

/// Where `slot_ensure` was, and the title's lock functions and the range
/// allocator's lock token, as addresses (`jaxe_game::hooks::RangeAllocator`).
static SLOT_ENSURE: AtomicUsize = AtomicUsize::new(0);
static RANGE_LOCK: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// In place of `slot_ensure(owner, size, slot)`: the function, with the range
/// allocator's lock held from its unlocked size check to its last allocation, so
/// two workers cannot both allocate a slot's live node. The lock is the title's
/// own recursive one: the frees and allocations inside take it again as they did.
extern "system" fn slot_ensuring(owner: u64, size: u64, slot: u64) -> u64 {
    let [lock_fn, unlock_fn, lock] = [0, 1, 2].map(|i| RANGE_LOCK[i].load(Ordering::Acquire));
    // SAFETY: the title's function as it was, and its lock functions, whose
    // addresses are stored before the detour is placed; the registers reach the
    // function as the caller set them.
    unsafe {
        let original: extern "system" fn(u64, u64, u64) -> u64 =
            std::mem::transmute(SLOT_ENSURE.load(Ordering::Acquire));
        let enter: extern "system" fn(usize) = std::mem::transmute(lock_fn);
        let leave: extern "system" fn(usize) = std::mem::transmute(unlock_fn);
        enter(lock);
        let result = original(owner, size, slot);
        leave(lock);
        result
    }
}

/// Detours the title's range allocator's `slot_ensure` to run under the
/// allocator's lock (`jaxe_game::hooks::RangeAllocator`), in the image at
/// `base`, if it is a build we have it for. Call before the title runs.
pub fn range_allocator(blake3_hex: &str, base: usize) {
    let Some(r) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.range_allocator) else {
        return;
    };
    for (i, rva) in [r.lock_fn, r.unlock_fn, r.lock].into_iter().enumerate() {
        RANGE_LOCK[i].store(base + rva, Ordering::Release);
    }
    let f = r.slot_ensure;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`;
    // `detour` compares the entry's bytes; no title code runs yet.
    match unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            slot_ensuring as *const () as usize,
            &SLOT_ENSURE,
        )
    } {
        Ok(()) => tracing::info!(
            "hook: range allocator's slot_ensure at title+{:#x} runs under its lock",
            f.rva
        ),
        Err(e) => tracing::warn!(
            "hook: range allocator's slot_ensure at title+{:#x} not placed: {e}; its race can hang the title",
            f.rva
        ),
    }
}

// Preset identity and selection site from Hufflez via PengVIn 709744f
// (crates/pengvin-game/src/console_preset.rs). The title loads the named
// preset before applying the settings block, so F10 can still override it.
// cmp eax,2; mov eax,SeriesX; mov edx,SeriesS; mov rcx,rdi; mov r8,rsi;
// cmove edx,eax; mov [rsi+0x6f0],edx.
const CONSOLE_PICK: [u8; 28] = [
    0x83, 0xf8, 0x02, 0xb8, 0xbe, 0xba, 0xef, 0xbe, 0xba, 0xef, 0xbe, 0xad, 0xde, 0x48, 0x89, 0xf9,
    0x49, 0x89, 0xf0, 0x0f, 0x44, 0xd0, 0x89, 0x96, 0xf0, 0x06, 0x00, 0x00,
];

/// # Safety
/// `base..base+size` is the mapped title image, before any title thread runs.
pub unsafe fn console_preset(
    console: crate::Console,
    hash: &str,
    base: usize,
    size: usize,
    expanded: bool,
) -> anyhow::Result<()> {
    if !matches!(console, crate::Console::Ps5Pro) {
        return Ok(());
    }
    let site = jaxe_game::hooks::hooks(hash)
        .and_then(|h| h.settings.as_ref())
        .map(|s| s.console_preset)
        .filter(|&at| {
            at.checked_add(CONSOLE_PICK.len())
                .is_some_and(|end| end <= size)
        })
        .ok_or_else(|| {
            anyhow::anyhow!("PS5 Pro graphics unavailable on this build. Choose Series X.")
        })?;
    anyhow::ensure!(
        expanded,
        "PS5 Pro needs the expanded graphics pools. Choose Series X."
    );
    // Change both alternatives in one checked write. Leave the hardware model,
    // memory queries and every other Series X/S decision alone.
    let mut pro = CONSOLE_PICK;
    for at in [4, 9] {
        pro[at..at + 4].copy_from_slice(&jaxe_game::settings::PS5_PRO_PRESET.to_le_bytes());
    }
    // SAFETY: checked build, full instruction sequence and bounds, caller's mapping.
    unsafe { jaxe_loader::patch(base + site, &CONSOLE_PICK, &pro) }
        .map_err(|e| anyhow::anyhow!("Cannot select PS5 Pro graphics ({e}). Choose Series X."))?;
    println!("graphics       PS5 Pro preset requested on Series X hardware");
    Ok(())
}

#[cfg(test)]
mod console_preset_tests {
    use super::{CONSOLE_PICK, console_preset};
    use crate::{Cli, Command, Console};
    use clap::Parser;
    use jaxe_hle::console::Console as Model;

    fn profile(args: &[&str]) -> Console {
        let cli = Cli::try_parse_from(
            ["jaxe", "run", "title.exe", "--execute"]
                .into_iter()
                .chain(args.iter().copied()),
        )
        .unwrap();
        let Command::Run { console, .. } = cli.command else {
            unreachable!()
        };
        console
    }

    #[test]
    fn only_pro_selects_the_named_preset_and_retains_series_x_hardware() {
        let hash = jaxe_game::KNOWN_BUILDS[0].blake3;
        const AT: usize = 0x5b5_6bd1;
        let mut image = vec![0u8; AT + CONSOLE_PICK.len()];
        image[AT..].copy_from_slice(&CONSOLE_PICK);
        let base = image.as_mut_ptr() as usize;
        // SAFETY: the test owns this buffer and no title code runs.
        let select = |console, hash: &str, size, pools| unsafe {
            console_preset(console, hash, base, size, pools)
        };
        for (args, model) in [
            (&[][..], Model::SeriesX),
            (&["--console", "series-x"][..], Model::SeriesX),
            (&["--console", "series-s"][..], Model::SeriesS),
        ] {
            let console = profile(args);
            assert_eq!(console.model(), model);
            select(console, hash, image.len(), true).unwrap();
            select(console, "unknown", 0, false).unwrap();
            assert_eq!(image[AT..], CONSOLE_PICK);
        }
        let pro = profile(&["--console", "ps5-pro"]);
        assert_eq!(pro.model(), Model::SeriesX);
        assert!(select(pro, "unknown", image.len(), true).is_err());
        assert!(select(pro, hash, image.len() - 1, true).is_err());
        assert!(select(pro, hash, image.len(), false).is_err());
        assert_eq!(image[AT..], CONSOLE_PICK);
        image[AT + 19] ^= 1;
        assert!(select(pro, hash, image.len(), true).is_err());
        image[AT + 19] ^= 1;
        assert_eq!(image[AT..], CONSOLE_PICK);
        select(pro, hash, image.len(), true).unwrap();
        assert_pro(&image[AT..]);
    }

    fn assert_pro(pick: &[u8]) {
        let mut expected = CONSOLE_PICK;
        expected[4..8].copy_from_slice(&0xcafe_babeu32.to_le_bytes());
        expected[9..13].copy_from_slice(&0xcafe_babeu32.to_le_bytes());
        assert_eq!(pick, expected);
    }

    #[test]
    #[ignore = "requires JAXE_GAME_DIR with the supported title"]
    fn pro_matches_the_retail_selector_without_running_the_title() {
        let path = std::path::PathBuf::from(std::env::var_os("JAXE_GAME_DIR").unwrap())
            .join("game_scarlett_master.exe");
        let original = std::fs::read(path).unwrap();
        let prepared = jaxe_loader::prepare(&original).unwrap();
        let hash = prepared.original_hash.to_hex();
        let dir = std::env::temp_dir().join(format!("jaxe-pro-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        // The loader maps a private copy without imports or an entry point.
        let image = jaxe_loader::load(&prepared, &dir).unwrap();
        let base = image.base();
        let size = image.info().size_of_image as usize;
        let pools = super::capacities(&hash, base, None);
        let pro = profile(&["--console", "ps5-pro"]);
        // SAFETY: the title never runs. Copy out the selector before unmapping.
        let (result, pick) = unsafe {
            let result = console_preset(pro, &hash, base, size, pools);
            let pick = result.as_ref().ok().map(|_| {
                ((base + 0x5b5_6bd1) as *const [u8; CONSOLE_PICK.len()]).read_unaligned()
            });
            image.unload();
            (result, pick)
        };
        std::fs::remove_file(dir.join(prepared.file_name())).unwrap();
        std::fs::remove_dir(dir).unwrap();
        result.unwrap();
        assert_pro(&pick.unwrap());
    }
}

/// The maker of the texture records' pool, as the title has it.
static TEXTURE_RECORDS_MAKER: AtomicUsize = AtomicUsize::new(0);

/// The records the pool is made with. An index is 16 bits, 0xFFFE marks an
/// empty pool and the lookup table made after it has 0x1000 entries more, so
/// twice the title's 40,000 would not fit.
const TEXTURE_RECORDS: u32 = 60_000;
const _: () = assert!(TEXTURE_RECORDS + 0x1000 < 0xFFFE);

/// In place of the title's one call of the maker: the same with more room.
extern "system" fn texture_records_made(pool: usize, asked: u32, size: u32) {
    let count = asked.max(TEXTURE_RECORDS);
    // SAFETY: the maker the table names, with the title's own arguments.
    let maker: extern "system" fn(usize, u32, u32) =
        unsafe { std::mem::transmute(TEXTURE_RECORDS_MAKER.load(Ordering::Acquire)) };
    maker(pool, count, size);
    tracing::info!(asked, count, "hook: the title's texture record pool made");
}

/// Gives the pool of the streaming's texture records more room
/// (`jaxe_game::hooks::TextureRecords`), in the image at `base`: a long
/// session or a mission change can take the last one, and the title stops
/// itself at the next. Call before the title runs.
///
/// Adapted from larp #1396 (d5cb16a4, gamingwithhomie, GPL-3.0-or-later).
pub fn texture_records(blake3_hex: &str, base: usize) -> bool {
    texture_records_for(
        blake3_hex,
        base,
        std::env::var("JAXE_TEXTURE_RECORDS").ok().as_deref(),
    )
}

// Keep the original allocation unless explicitly testing the larger pool.
// Series S has limited heap headroom. Never pass an arbitrary size to the title.
fn texture_records_for(blake3_hex: &str, base: usize, request: Option<&str>) -> bool {
    if request != Some("60000") {
        return false;
    }
    let Some(t) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.texture_records) else {
        tracing::debug!("hook: none for this build (texture records)");
        return false;
    };
    TEXTURE_RECORDS_MAKER.store(base + t.maker, Ordering::Release);
    // SAFETY: the table is for this exact image; the call's bytes are compared
    // first, the hook has the maker's signature and no title code runs yet.
    match unsafe {
        jaxe_loader::call_site(
            base + t.made.rva,
            &t.made.bytes,
            texture_records_made as *const () as usize,
        )
    } {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("hook: the texture record pool keeps the title's size: {e}");
            false
        }
    }
}

#[cfg(test)]
mod texture_record_tests {
    use super::texture_records_for;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc,
        VirtualFree,
    };

    /// The title's call and a maker that says what it was given, at their
    /// places in a stand-in image: 40,000 records before the hook, 60,000
    /// after it, and the pool and the record size as the title passed them.
    #[test]
    fn the_title_makes_its_texture_record_pool_with_more_room() {
        let hash = jaxe_game::KNOWN_BUILDS[0].blake3;
        let t = jaxe_game::hooks::hooks(hash)
            .and_then(|h| h.texture_records)
            .unwrap();
        // sub rsp, 28h | the call | add rsp, 28h; ret
        let mut caller = vec![0x48, 0x83, 0xEC, 0x28];
        caller.extend(t.made.bytes);
        caller.extend([0x48, 0x83, 0xC4, 0x28, 0xC3]);
        // mov [rcx], edx; mov [rcx+4], r8d; ret
        let maker = [0x89, 0x11, 0x44, 0x89, 0x41, 0x04, 0xC3];
        // SAFETY: address space of the test's own with the code above in it.
        unsafe {
            let size = t.made.rva.max(t.maker) + 0x1000;
            let base = VirtualAlloc(std::ptr::null(), size, MEM_RESERVE, PAGE_NOACCESS) as usize;
            assert_ne!(base, 0);
            for (at, code) in [(t.made.rva - 4, &caller[..]), (t.maker, &maker[..])] {
                let page = VirtualAlloc(
                    (base + at) as *const _,
                    code.len(),
                    MEM_COMMIT,
                    PAGE_EXECUTE_READWRITE,
                );
                assert!(!page.is_null());
                std::ptr::copy_nonoverlapping(code.as_ptr(), (base + at) as *mut u8, code.len());
            }
            let make: extern "system" fn(*mut [u32; 2], u32, u32) =
                std::mem::transmute(base + t.made.rva - 4);
            let made = |asked| {
                let mut pool = [0u32; 2];
                make(&mut pool, asked, 16);
                pool
            };
            assert_eq!(made(40_000), [40_000, 16]);
            for request in [
                None,
                Some("0"),
                Some("1"),
                Some("59999"),
                Some("65535"),
                Some("invalid"),
            ] {
                assert!(!texture_records_for(hash, base, request));
                assert_eq!(made(40_000), [40_000, 16]);
            }
            assert!(!texture_records_for("another build", base, Some("60000")));
            assert_eq!(made(40_000), [40_000, 16]);
            assert!(texture_records_for(hash, base, Some("60000")));
            assert_eq!(made(40_000), [60_000, 16]);
            assert_eq!(made(60_001), [60_001, 16]);
            assert!(
                !texture_records_for(hash, base, Some("60000")),
                "the call is ours by now"
            );
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
    }
}

/// Gives the title's write-combined heap and its alias pool room past the
/// console's (`jaxe_game::hooks::Capacities`), in the image at `base`,
/// if it is a build we have them for. Both are sized for the console's
/// memory, by the model the title sees, and the title stops at a break
/// when its render targets do not fit: at the render sizes and quality
/// options this host is given they do not (the pool's placer wanted 811
/// and 1293 MiB of its 710; the heap had no range for a target of the
/// output's size). Here neither size is memory: the heap is a reservation
/// committed as the title allocates from it (`jaxe_gpu::wcdemand`), and
/// the pool's pages are a section never committed, its targets and buffers
/// on the card only (`jaxe_gpu::regions`).
///
/// The pool's page numbers lie in a table in the image with room for 1 GiB
/// of pages, so the table moves to memory of ours near the image and the
/// four instructions that address it are aimed there; without that the
/// pool keeps the console's size. Call before the title runs.
///
/// `ultrawide`: the built-in ultrawide output's options when it patched the
/// title. Its patches leave this heap and this pool to us
/// ([`ultrawide_sizes`]); the pool takes the pages its size needs when they
/// are more than ours.
///
/// Returns true only if both size tables were fully updated.
pub fn capacities(
    blake3_hex: &str,
    base: usize,
    ultrawide: Option<&jaxe_ultrawide::Options>,
) -> bool {
    let Some(c) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.capacities.as_ref()) else {
        tracing::warn!(
            "hook: none for this build (capacities): the write-combined heap and the alias pool are the console's"
        );
        return false;
    };
    jaxe_hle::title_wc_heap(base + c.wc_heap_allocator);
    // The heap committed as it is used: both entries hooked, or the heap
    // stays the title's own commit (at the size patched below).
    let entries = [
        (
            "xmem_extheap_alloc_vfn",
            c.wc_heap_alloc,
            wc_heap_alloc as *const () as usize,
            &WC_HEAP_ALLOC,
        ),
        (
            "xmem_extheap_free_vfn",
            c.wc_heap_free,
            wc_heap_free as *const () as usize,
            &WC_HEAP_FREE,
        ),
    ];
    // SAFETY: the image is mapped at `base`; each entry's bytes are read.
    let differs = entries
        .iter()
        .find(|(_, f, ..)| unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) } != f.entry);
    match differs {
        Some((name, f, ..)) => tracing::warn!(
            "hook: {name} at title+{:#x} is not the code the table names",
            f.rva
        ),
        None => {
            // SAFETY: the table is for this exact image (its hash), mapped at `base`, its
            // entries compared above, and no title code runs yet. The alloc's detour goes
            // first: alone it commits pages that are committed already.
            let placed = entries.iter().all(|&(name, f, hook, original)| {
                match unsafe {
                    jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original)
                } {
                    Ok(()) => true,
                    Err(e) => {
                        tracing::warn!("hook: {name} at title+{:#x} not placed: {e}", f.rva);
                        false
                    }
                }
            });
            if placed {
                jaxe_hle::wcdemand::arm(base + c.wc_heap_allocator);
                tracing::debug!(
                    "hook: write-combined heap reserved, committed as the title allocates from it"
                );
            }
        }
    }
    // SAFETY (every patch below): the table is for this exact image (its
    // hash), mapped at `base`; each patch replaces bytes it compares
    // first with as many, and no title code runs yet.
    let heap = c
        .wc_heap
        .iter()
        .filter(|&&(rva, size)| {
            match unsafe {
                jaxe_loader::patch(base + rva, &size.to_le_bytes(), &WC_HEAP.to_le_bytes())
            } {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!(
                        "hook: write-combined heap size at title+{rva:#x} not patched: {e}"
                    );
                    false
                }
            }
        })
        .count();
    tracing::debug!(
        "hook: write-combined heap of {WC_HEAP:#x} bytes in {heap} of {} rows of the title's sizes",
        c.wc_heap.len()
    );

    // The ultrawide output's size may need more pages than ours (past 4K,
    // or a native render): then the pool has its count.
    let alias_pages = ultrawide
        .and_then(jaxe_ultrawide::alias_pages)
        .map_or(ALIAS_PAGES, |n| n.max(ALIAS_PAGES));
    let table = match jaxe_loader::near_data(base + c.alias_page_table, alias_pages as usize * 8) {
        Ok(table) => table,
        Err(e) => {
            tracing::warn!("hook: alias pool not enlarged: {e}");
            return false;
        }
    };
    // An instruction that addresses the table, aimed at `to`.
    let lea = |rva: usize, head: [u8; 3], to: usize| -> Option<[u8; 7]> {
        let disp = i32::try_from(to as i64 - (base + rva + 7) as i64).ok()?;
        let mut code = [0u8; 7];
        code[..3].copy_from_slice(&head);
        code[3..].copy_from_slice(&disp.to_le_bytes());
        Some(code)
    };
    let image = base + c.alias_page_table;
    let mut moved = 0;
    for &(rva, head) in &c.alias_page_table_uses {
        let done = match (lea(rva, head, image), lea(rva, head, table)) {
            (Some(old), Some(new)) => {
                unsafe { jaxe_loader::patch(base + rva, &old, &new) }.map_err(|e| e.to_string())
            }
            _ => Err("the table of ours is out of reach".to_owned()),
        };
        if let Err(e) = done {
            tracing::warn!(
                "hook: alias pool not enlarged: its page table's use at title+{rva:#x}: {e}"
            );
            break;
        }
        moved += 1;
    }
    if moved < c.alias_page_table_uses.len() {
        // All four or none: the page allocation fills the table the placer reads.
        for &(rva, head) in &c.alias_page_table_uses[..moved] {
            if let (Some(old), Some(new)) = (lea(rva, head, image), lea(rva, head, table)) {
                // SAFETY: as above; the bytes written a moment ago.
                let _ = unsafe { jaxe_loader::patch(base + rva, &new, &old) };
            }
        }
        return false;
    }
    // Ours is the most given to the title's 32-bit shift that turns the
    // count into bytes; more takes the ultrawide output's rewrite of the
    // block that loads both models' counts, with the shift in 64 bits.
    let pages = if alias_pages > ALIAS_PAGES {
        let (rva, stock, wide) = jaxe_ultrawide::page_block(alias_pages);
        match unsafe { jaxe_loader::patch(base + rva, &stock, &wide) } {
            Ok(()) => c.alias_pages.len(),
            Err(e) => {
                tracing::warn!("hook: alias pool page block at title+{rva:#x} not patched: {e}");
                0
            }
        }
    } else {
        c.alias_pages
            .iter()
            .filter(|&&(rva, opcode, count)| {
                let code = |n: u32| {
                    let mut code = [opcode; 5];
                    code[1..].copy_from_slice(&n.to_le_bytes());
                    code
                };
                match unsafe { jaxe_loader::patch(base + rva, &code(count), &code(alias_pages)) } {
                    Ok(()) => true,
                    Err(e) => {
                        tracing::warn!(
                            "hook: alias pool page count at title+{rva:#x} not patched: {e}"
                        );
                        false
                    }
                }
            })
            .count()
    };
    if pages > 0 {
        jaxe_hle::alias_pool_pages(alias_pages as usize);
    }
    tracing::debug!(
        "hook: alias pool of {alias_pages:#x} pages ({} MiB) in {pages} of {} console models' counts, its page table moved to {table:#x}",
        alias_pages as usize >> 4,
        c.alias_pages.len()
    );
    heap == c.wc_heap.len() && pages == c.alias_pages.len()
}

/// The title's functions as they were, for the detours below, and where
/// its globals for the pager's windows are.
static RELEASE: AtomicUsize = AtomicUsize::new(0);
static RELEASE_MAP: AtomicUsize = AtomicUsize::new(0);
static VERTEX_FILLS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static WINDOW_GLOBALS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// The pager's windows as the title's globals hold them now.
fn pager_windows() -> jaxe_hle::streamed::Windows {
    // SAFETY: the title's globals, eight bytes each, in its mapped image
    // (their addresses were stored before any detour could run).
    let read = |i: usize| unsafe {
        (WINDOW_GLOBALS[i].load(Ordering::Relaxed) as *const usize).read_volatile()
    };
    jaxe_hle::streamed::Windows {
        cpu: read(0),
        size: read(1),
        gpu: read(2),
    }
}

/// The physical chunks of a resource map as the title lays it out: counts
/// of virtual and physical chunks at +0 and +1, chunks of 24 bytes
/// `{source, destination, size}` from +16, the physical ones after the
/// virtual ones; (destination, size) of each.
///
/// # Safety
/// `map` is a resource map the title passed to one of its functions, alive
/// for the call.
unsafe fn physical_chunks(map: *const u8) -> Vec<(usize, usize)> {
    // SAFETY: by the contract, the header and the chunks it counts.
    unsafe {
        let (virtuals, physicals) = (usize::from(map.read()), usize::from(map.add(1).read()));
        (virtuals..virtuals + physicals)
            .map(|i| {
                let chunk = map.add(16 + 24 * i).cast::<u64>();
                (
                    chunk.add(1).read_unaligned() as usize,
                    chunk.add(2).read_unaligned() as usize,
                )
            })
            .collect()
    }
}

/// In place of `xmem_pager_writeback_ranges_if_unaliased_q(map)`, with the
/// layer's allocator in the pager's place (`jaxe_gpu::pager`): the map's
/// physical chunks are final. The title's function does nothing else on a
/// console with a GPU, and with the pager's windows one it writes the
/// chunks' cache lines back, which is the console's concern and not the
/// host's. It has no result (what it leaves in the register is the window's
/// address or its loop's counter).
extern "system" fn chunks_placed(map: *const u8) {
    // SAFETY: the map the title passed, alive for this call.
    let chunks = unsafe { physical_chunks(map) };
    jaxe_hle::streamed::placed(pager_windows(), &chunks);
}

/// In place of `xmem_stream_free_single_chunk_q(address, size,
/// is_physical)`: a physical chunk stops being final, then the function
/// gives it back (from then on it can be handed out again).
extern "system" fn chunk_released(address: u64, size: u64, is_physical: u64) -> u64 {
    // SAFETY: as above, three arguments.
    let original: extern "system" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(RELEASE.load(Ordering::Acquire)) };
    // A byte, in the low byte of its register.
    if is_physical & 0xff != 0 {
        jaxe_hle::streamed::released(
            pager_windows(),
            address as usize,
            size as usize,
            jaxe_hle::streamed::Release::Chunk,
        );
    }
    original(address, size, is_physical)
}

/// In place of `xmem_resource_map_release_q(manager, map)`: the map's
/// physical chunks that go back other than through
/// `xmem_stream_free_single_chunk_q` (under 0x801 bytes, to the tiny slab;
/// all of a map with a page count at +2) stop being final, then the
/// function releases the map.
extern "system" fn map_released(manager: usize, map: *const u8) -> u64 {
    // SAFETY: as above, two arguments.
    let original: extern "system" fn(usize, *const u8) -> u64 =
        unsafe { std::mem::transmute(RELEASE_MAP.load(Ordering::Acquire)) };
    // SAFETY: the map the title passed, alive for this call.
    let (whole, chunks) = unsafe {
        (
            map.add(2).cast::<u16>().read_unaligned() != 0,
            physical_chunks(map),
        )
    };
    let windows = pager_windows();
    for (address, size) in chunks {
        if address != 0 && (whole || size < 0x801) {
            jaxe_hle::streamed::released(
                windows,
                address,
                size,
                jaxe_hle::streamed::Release::InMap,
            );
        }
    }
    original(manager, map)
}

/// In place of one of the three functions that write the vertices of a
/// vertex-buffer editor copy (`fn(owner, ...)`): the function itself, then
/// the bytes of the vertex buffer of the copy the owner now shows are final
/// (`jaxe_gpu::streamed::filled`). The buffer has no resource of the API
/// (bind 9: `gbuf_wants_d3d_resource` is false), so its range is read from
/// the title's buffer object.
fn vertex_copy_filled<const N: usize>(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    // SAFETY: the function as it was; it takes at most four integer
    // arguments and its `rax` is passed back as it comes.
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(VERTEX_FILLS[N].load(Ordering::Acquire)) };
    let result = original(owner, b, c, d);
    // SAFETY: the owner the title passed, alive for this call: its current
    // copy at +32 (null if none was made), the copy's vertex buffer object
    // at +32 (null if its creation failed), which the copy keeps alive.
    let (memory, len) = unsafe {
        let copy = (owner as *const u8)
            .add(32)
            .cast::<usize>()
            .read_unaligned();
        let buffer = if copy == 0 {
            0
        } else {
            (copy as *const u8).add(32).cast::<usize>().read_unaligned()
        };
        if buffer == 0 {
            (0, 0)
        } else {
            let buffer = resource_at(buffer as *const u8);
            (buffer.memory, buffer.len)
        }
    };
    jaxe_hle::streamed::filled(pager_windows(), memory, len);
    result
}

extern "system" fn vertex_copy_filled_0(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    vertex_copy_filled::<0>(owner, b, c, d)
}

extern "system" fn vertex_copy_filled_1(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    vertex_copy_filled::<1>(owner, b, c, d)
}

extern "system" fn vertex_copy_filled_2(owner: u64, b: u64, c: u64, d: u64) -> u64 {
    vertex_copy_filled::<2>(owner, b, c, d)
}

/// Detours the streaming pager's placement and releases of chunks in the
/// image at `base`, if it is a build we have them for: what they say makes
/// physical chunks final for the host copies (`jaxe_gpu::streamed`).
/// Call before the title runs.
pub fn streamed_final(blake3_hex: &str, base: usize) {
    let Some(chunks) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.streamed) else {
        tracing::warn!("hook: none for this build (streamed chunks): no streamed chunk is final");
        return;
    };
    for (slot, rva) in
        WINDOW_GLOBALS
            .iter()
            .zip([chunks.window_a, chunks.window_size, chunks.window_b])
    {
        slot.store(base + rva, Ordering::Relaxed);
    }
    // The vertex copies' fills: without them a vertex copy's piece keeps
    // the bytes it had when it was made (`jaxe_gpu::pieces::filled`).
    let fills = [
        (
            "gbuf_vertex_copy_fill_q",
            vertex_copy_filled_0 as *const () as usize,
        ),
        (
            "gbuf_vertex_copy_fill_from_editor_q",
            vertex_copy_filled_1 as *const () as usize,
        ),
        (
            "gbuf_vertex_copy_fill_b_q",
            vertex_copy_filled_2 as *const () as usize,
        ),
    ];
    for (((name, hook), f), original) in fills
        .into_iter()
        .zip(&chunks.vertex_copy_fills)
        .zip(&VERTEX_FILLS)
    {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) }
        {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (streamed chunks)", f.rva),
            Err(e) => tracing::warn!(
                "hook: {name} at title+{:#x} not placed: {e}; vertex copies it fills keep the bytes \
                 they were made with (streamed chunks)",
                f.rva
            ),
        }
    }
    // The releases first: a placement detoured without them would leave
    // ranges final after their release.
    let detours = [
        (
            "xmem_stream_free_single_chunk_q",
            &chunks.release,
            chunk_released as *const () as usize,
            &RELEASE,
        ),
        (
            "xmem_resource_map_release_q",
            &chunks.release_map,
            map_released as *const () as usize,
            &RELEASE_MAP,
        ),
    ];
    for (name, f, hook, original) in detours {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) }
        {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (streamed chunks)", f.rva),
            Err(e) => {
                tracing::warn!(
                    "hook: {name} at title+{:#x} not placed: {e}; no streamed chunk is final \
                     (streamed chunks)",
                    f.rva
                );
                return;
            }
        }
    }
    let f = &chunks.place;
    // SAFETY: as above; the function is replaced for good (its entry is
    // compared first).
    match unsafe {
        jaxe_loader::replace(base + f.rva, f.entry, chunks_placed as *const () as usize)
    } {
        Ok(()) => tracing::debug!(
            "hook: xmem_pager_writeback_ranges_if_unaliased_q at title+{:#x} replaced (streamed chunks)",
            f.rva
        ),
        Err(e) => {
            tracing::warn!(
                "hook: xmem_pager_writeback_ranges_if_unaliased_q at title+{:#x} not replaced: {e}; no \
                 streamed chunk is final (streamed chunks)",
                f.rva
            );
            return;
        }
    }
}

/// Where the title keeps what the replacements of its pager read: the
/// windows' bases and size, the prereserved window and its size (offsets
/// resolved to addresses), and the functions the readback's destination
/// calls.
static PAGER_GLOBALS: std::sync::OnceLock<PagerGlobals> = std::sync::OnceLock::new();

struct PagerGlobals {
    window_a: usize,
    window_size: usize,
    window_b: usize,
    prereserved: usize,
    prereserved_size: usize,
    readback: jaxe_game::hooks::ReadbackCalls,
    base: usize,
}

fn pager_globals() -> &'static PagerGlobals {
    PAGER_GLOBALS
        .get()
        .expect("set before the replacements are placed")
}

/// In place of `xmem_pager_init(window_size, pool_size)`: the arena of the
/// layer's allocator, of the window's size (the prereserved window's, which
/// overrides the argument as in the title's code), in the title's window's
/// address range (XMem flags 0x21: from 4 GiB to 2^40), published as both
/// windows; no pool, no pool view, no queue. Beside it, by the same call,
/// the range of the pieces' addresses (`jaxe_gpu::pieces`), of the
/// same size: reserved, never backed. 0 if the windows are set already, or
/// the arena cannot be reserved (said).
extern "system" fn pager_init(window_size: u64, _pool_size: u64) -> u64 {
    let g = pager_globals();
    // SAFETY: the title's globals, eight bytes each, in its mapped image.
    let read = |at: usize| unsafe { (at as *const u64).read_volatile() };
    if read(g.window_a) != 0 {
        return 0;
    }
    let (pre, pre_size) = (read(g.prereserved), read(g.prereserved_size));
    let size = if pre != 0 && pre_size != 0 {
        pre_size
    } else {
        window_size
    } as usize;
    const MEM_RESERVE: u32 = 0x2000;
    const PAGE_READWRITE: u32 = 4;
    let arena = jaxe_hle::modules::xmem::XMemVirtualAlloc(
        std::ptr::null_mut(),
        size,
        MEM_RESERVE,
        0x21,
        PAGE_READWRITE,
    );
    if arena.is_null() {
        jaxe_hle::pager::not_reserved(size);
        return 0;
    }
    jaxe_hle::pager::open(arena as usize, size);
    let pieces = jaxe_hle::modules::xmem::XMemVirtualAlloc(
        std::ptr::null_mut(),
        size,
        MEM_RESERVE,
        0x21,
        PAGE_READWRITE,
    );
    if pieces.is_null() {
        jaxe_hle::pieces::not_reserved(size);
    } else {
        jaxe_hle::pieces::open(pieces as usize, size);
    }
    // SAFETY: the title's globals, as above; no title thread reads them
    // before the init returns.
    unsafe {
        (g.window_size as *mut u64).write_volatile(size as u64);
        (g.window_b as *mut u64).write_volatile(arena as u64);
        (g.window_a as *mut u64).write_volatile(arena as u64);
    }
    1
}

/// In place of `xmem_pager_alloc_resource_map(cmds, map)`.
extern "system" fn pager_alloc_map(_cmds: usize, map: *mut u8) -> u64 {
    // SAFETY: the title's resource map, alive for the call.
    u64::from(unsafe { jaxe_hle::pager::alloc_map(map) })
}

/// In place of `xmem_pager_free_resource_map(cmds, map)`.
extern "system" fn pager_free_map(_cmds: usize, map: *mut u8) {
    // SAFETY: as above.
    unsafe { jaxe_hle::pager::free_map(map) }
}

/// In place of `xmem_pager_span_encode(address, size)`: no span of pool
/// pages, so every read names its destination by address.
extern "system" fn pager_span_encode(_address: u64, _size: u64) -> u64 {
    0
}

/// In place of `xmem_readback_item_alloc_dest_q(item)` (0x1409799E0, read
/// in its disassembly): it sizes the item and says where the CPU reads the
/// texture, as the title's does with three differences. The copy into a
/// block of the general heap is made whenever `tex_readback_copy_wanted_q`
/// says so (the title's test that window A is not window B is gone: the
/// card's memory is apart from the processor's here, always); the
/// texture's address is taken as it is (the title moves one in window B
/// into window A; the allocator's arena is both windows); and an item over
/// a texture the card writes reads a block of the layer's (below).
///
/// The item (`rage_tex_readback_item`): +8 its descriptor (width +8, height
/// +0xA, depth +0xC, dimension +0xE, format +0xF), +0x18 the CPU's source,
/// +0x24 the size, +0x30 the texture, +0x38 the getter, +0x40 the mip
/// (eight bytes copied), +0x48 the kind, +0x50 the copy's destination,
/// +0x58 the row pitch. The texture (`rage_gpu_resource`): +8 the count,
/// +0xC the stride (low 12 bits), +0xE the bind flags, +0x10 the memory
/// flags, +0x18 the memory, +0x20 the resource, +0x30 the attribute list,
/// +0x38 its descriptor, whose byte +0xC (+0x44) holds the flags.
extern "system" fn readback_dest(item: *mut u8) -> u64 {
    let g = pager_globals();
    let calls = &g.readback;
    let at = |rva: usize| g.base + rva;
    // SAFETY: the title's functions at their offsets in this build, with
    // the signatures read in their disassembly.
    let (substitute, blocks, bits, getter, set_getter, copy_wanted, new16, plain_size) = unsafe {
        (
            std::mem::transmute::<usize, extern "system" fn(u32) -> u32>(at(calls.substitute)),
            std::mem::transmute::<usize, extern "system" fn(u32, u32, u32) -> u32>(
                at(calls.blocks),
            ),
            std::mem::transmute::<usize, extern "system" fn(u32) -> u32>(at(calls.bits)),
            std::mem::transmute::<usize, extern "system" fn(*mut u8) -> usize>(at(calls.getter)),
            std::mem::transmute::<usize, extern "system" fn(*mut u8, usize)>(at(calls.set_getter)),
            std::mem::transmute::<usize, extern "system" fn(usize, u8) -> u64>(at(
                calls.copy_wanted
            )),
            std::mem::transmute::<usize, extern "system" fn(u64) -> u64>(at(calls.new16)),
            std::mem::transmute::<usize, extern "system" fn(*mut u8) -> u32>(at(calls.plain_size)),
        )
    };
    // SAFETY: the item the title passed and its texture, alive for the call,
    // at the offsets above.
    unsafe {
        let mut format = u32::from(item.add(0xF).read());
        if (format <= 0x37 && (0x0080_0100_0010_0000u64 >> format) & 1 != 0) || format == 0x76 {
            format = substitute(format);
            item.add(0xF).write(format as u8);
        }
        let texture = item.add(0x30).cast::<*mut u8>().read_unaligned();
        // Block-compressed formats (BC1 to BC5, BC6H and BC7, and 121 to 124):
        // a row of blocks is four rows of pixels.
        let bc = (format.wrapping_sub(0x46) as u8) < 0xF
            || (format.wrapping_sub(0x5E) as u8) < 6
            || (format.wrapping_sub(0x79) as u8) < 4;
        let shift = u32::from(bc) * 2;
        let width = blocks(
            u32::from(item.add(8).cast::<u16>().read_unaligned()),
            format,
            0,
        );
        let height = blocks(
            u32::from(item.add(0xA).cast::<u16>().read_unaligned()),
            format,
            0,
        );
        // Bits times width, in bytes (per row of blocks for a compressed
        // format), on 256 bytes, at least 256.
        let row = (bits(format).wrapping_mul(width) >> ((shift ^ 3) & 31)).wrapping_add(0xFF)
            & 0xFFFF_FF00;
        let pitch = if row >= 0x101 { row } else { 0x100 };
        item.add(0x58).cast::<u32>().write_unaligned(pitch);
        let depth = if item.add(0xE).read() == 3 {
            u32::from(item.add(0xC).cast::<u16>().read_unaligned())
        } else {
            1
        };
        item.add(0x24)
            .cast::<u32>()
            .write_unaligned(depth.wrapping_mul(height).wrapping_mul(pitch >> shift));
        item.add(0x50).cast::<u64>().write_unaligned(0);
        // A texture the card writes: the console's reader read its memory
        // in place, through a layout of the texture's. Here the item reads
        // a block of the layer's holding the item's level, rows in order at
        // the item's pitch (`crate::copyback::item_block`), through the
        // layout of the item's description (its level the first) in the
        // plain layout: swizzle mode (byte 8) 0 and flags byte 0xC without
        // 0x10, which would force a tiled mode (`tex_desc_to_d3d_desc`).
        let resource = texture.add(0x20).cast::<usize>().read_unaligned();
        if crate::copyback::card_written(resource) {
            let mut block = [0u64; 4];
            let b = block.as_mut_ptr().cast::<u8>();
            std::ptr::copy_nonoverlapping(item.add(8).cast_const(), b, 14);
            b.add(8).write(0);
            b.add(0xC).write(b.add(0xC).read() & !0x10);
            b.add(0xE).write(texture.add(0x10).read() & 3);
            b.add(0x18)
                .cast::<u32>()
                .write_unaligned(u32::from(texture.add(0xE).cast::<u16>().read_unaligned()));
            b.add(0x1C).write(item.add(0x48).read());
            let layout = getter(b);
            set_getter(item, layout);
            return crate::copyback::item_block(item as usize, resource, layout);
        }
        // The getter's block: the texture's descriptor (its first 14
        // bytes), the memory flags' low two bits, the item's mip (eight
        // bytes), the bind flags, the kind. The title leaves byte 15 and
        // the last three as its stack held them; here they are 0.
        let mut block = [0u64; 4];
        let b = block.as_mut_ptr().cast::<u8>();
        b.cast::<u64>()
            .write_unaligned(texture.add(0x38).cast::<u64>().read_unaligned());
        b.add(6)
            .cast::<u64>()
            .write_unaligned(texture.add(0x3E).cast::<u64>().read_unaligned());
        b.add(0xE).write(texture.add(0x10).read() & 3);
        b.add(0x10)
            .cast::<u64>()
            .write_unaligned(item.add(0x40).cast::<u64>().read_unaligned());
        b.add(0x18)
            .cast::<u32>()
            .write_unaligned(u32::from(texture.add(0xE).cast::<u16>().read_unaligned()));
        b.add(0x1C).write(item.add(0x48).read());
        set_getter(item, getter(b));
        let mut memory = texture.add(0x18).cast::<u64>().read_unaligned();
        if memory == 0 {
            // The resource's GPU address (its vtable's +88).
            let resource = texture.add(0x20).cast::<*mut usize>().read_unaligned();
            let vtable = resource.read() as *const usize;
            let gpu_address: extern "system" fn(*mut usize) -> u64 =
                std::mem::transmute(vtable.add(11).read());
            memory = gpu_address(resource);
        }
        let bytes = u32::from(texture.add(0xC).cast::<u16>().read_unaligned() & 0xFFF)
            .wrapping_mul(texture.add(8).cast::<u32>().read_unaligned());
        if copy_wanted(
            texture.add(0x30).cast::<usize>().read_unaligned(),
            texture.add(0x44).read(),
        ) != 0
        {
            memory = new16(u64::from(bytes));
            item.add(0x50).cast::<u64>().write_unaligned(memory);
        }
        item.add(0x18).cast::<u64>().write_unaligned(memory);
        let size = if bytes != 0 {
            bytes
        } else {
            plain_size(item.add(8))
        };
        item.add(0x24).cast::<u32>().write_unaligned(size);
        u64::from(size)
    }
}

/// How often the title was sent on past its stop ([`stream_stop`]).
static STREAM_STOPS: AtomicU64 = AtomicU64::new(0);

/// The title's update thread, at its own stop over streaming that stands still.
extern "system" fn stream_stop_passed() {
    let count = STREAM_STOPS.fetch_add(1, Ordering::Relaxed) + 1;
    if count.is_power_of_two() {
        tracing::warn!(
            count,
            "streamed memory: the title waits for streaming that stands still; its own stop is passed and it goes on waiting"
        );
    }
}

/// Has the title go on waiting where it would stop itself over streaming
/// that stands still (`jaxe_game::hooks::StreamPager::stop`). The stop is an
/// `int3` for the console's debugger: with one attached the title goes on
/// behind it, where its function returns and looks again the next frame.
/// Without one it ends the game, also after a single long frame in which
/// nothing could come in. Call before the title runs.
///
/// The stop's place and what lies behind it: larp #1399 (2c2f3ef3,
/// gamingwithhomie, GPL-3.0-or-later).
fn stream_stop(base: usize, stop: usize) -> bool {
    // cmp al, 1; ja say; test bl, 1; je out
    let mut stub = vec![0x3C, 0x01, 0x77, 0x05, 0xF6, 0xC3, 0x01, 0x74, 0x14];
    // say: sub rsp, 28h; mov rax, stream_stop_passed
    stub.extend([0x48, 0x83, 0xEC, 0x28, 0x48, 0xB8]);
    stub.extend((stream_stop_passed as *const () as usize).to_le_bytes());
    // call rax; add rsp, 28h; out: ret
    stub.extend([0xFF, 0xD0, 0x48, 0x83, 0xC4, 0x28, 0xC3]);
    // Behind the stub's call, the jump the title has behind its int3.
    let tail = [0xEB, 0x99];
    // SAFETY: the table is for this exact image; the code is compared first,
    // nothing behind it needs a register the stub changes, and no title code
    // runs yet.
    match unsafe {
        jaxe_loader::call_stub_with_tail(base + stop, &jaxe_game::hooks::STREAM_STOP, &stub, &tail)
    } {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(
                "hook: the title keeps its own stop over streaming that stands still: {e}"
            );
            false
        }
    }
}

#[cfg(test)]
mod stream_stop_tests {
    use super::{STREAM_STOPS, stream_stop};
    use jaxe_game::hooks::STREAM_STOP;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows_sys::Win32::Foundation::EXCEPTION_BREAKPOINT;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_POINTERS, RemoveVectoredExceptionHandler,
    };
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
    };

    /// The `int3` of the stand-in image, and how often it was run.
    static STOP: AtomicUsize = AtomicUsize::new(0);
    static BREAKS: AtomicUsize = AtomicUsize::new(0);

    /// The console's debugger: goes on behind the title's `int3`.
    unsafe extern "system" fn debugger(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the exception being dispatched on this thread.
        let (record, context) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
        if record.ExceptionCode != EXCEPTION_BREAKPOINT
            || record.ExceptionAddress as usize != STOP.load(Ordering::Relaxed)
        {
            return 0;
        }
        BREAKS.fetch_add(1, Ordering::Relaxed);
        context.Rip = record.ExceptionAddress as u64 + 1;
        -1
    }

    /// The title's check run at its offset with each value of the pause it
    /// tests: before the hook its stop is an exception, after it none is
    /// raised, the function returns and each pass is counted.
    #[test]
    fn the_title_goes_on_waiting_where_it_would_stop_itself() {
        let hash = jaxe_game::KNOWN_BUILDS[0].blake3;
        let stop = jaxe_game::hooks::hooks(hash)
            .and_then(|h| h.stream_pager)
            .unwrap()
            .stop;
        // Where the title's jumps out of the check go: add rsp, 20h; pop rbx; ret
        let out = 0x227_9D41;
        // push rbx; sub rsp, 20h; mov eax, ecx; mov ebx, edx
        let mut check = vec![0x53, 0x48, 0x83, 0xEC, 0x20, 0x89, 0xC8, 0x89, 0xD3];
        let entry = stop - check.len();
        check.extend(STREAM_STOP);
        // SAFETY: memory and code of the test's own.
        unsafe {
            let page = VirtualAlloc(
                std::ptr::null(),
                0x1000,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            );
            assert!(!page.is_null());
            let base = (page as usize).wrapping_sub(0x227_9000);
            let place = |at: usize, code: &[u8]| {
                std::ptr::copy_nonoverlapping(
                    code.as_ptr(),
                    base.wrapping_add(at) as *mut u8,
                    code.len(),
                )
            };
            place(out, &[0x48, 0x83, 0xC4, 0x20, 0x5B, 0xC3]);
            place(entry, &check);
            STOP.store(base.wrapping_add(stop) + 9, Ordering::Relaxed);
            let handler = AddVectoredExceptionHandler(1, Some(debugger));
            assert!(!handler.is_null());
            let look: extern "system" fn(u32, u32) = std::mem::transmute(base.wrapping_add(entry));
            // The pause byte in al, bit 0 of the other flag in bl.
            let run = || {
                [(0, 0), (1, 0), (0, 1), (2, 0), (3, 1)].map(|(al, bl)| {
                    let before = (
                        BREAKS.load(Ordering::Relaxed),
                        STREAM_STOPS.load(Ordering::Relaxed),
                    );
                    look(al, bl);
                    (
                        BREAKS.load(Ordering::Relaxed) - before.0,
                        STREAM_STOPS.load(Ordering::Relaxed) - before.1,
                    )
                })
            };
            let title = run();
            // Other code at the place is left alone.
            place(stop + 1, &[0x02]);
            assert!(!stream_stop(base, stop));
            place(stop + 1, &[0x01]);
            assert!(stream_stop(base, stop));
            let ours = run();
            RemoveVectoredExceptionHandler(handler);
            VirtualFree(page, 0, MEM_RELEASE);
            assert_eq!(title, [(0, 0), (0, 0), (1, 0), (1, 0), (1, 0)]);
            assert_eq!(ours, [(0, 0), (0, 0), (0, 1), (0, 1), (0, 1)]);
        }
    }
}

/// Replaces the streaming pager's entry points in the image at `base` with
/// the layer's allocator (`jaxe_gpu::pager`). All or none: every entry
/// is compared before the first is written. The layer serves streamed
/// memory only through the allocator, so a build with no table, or an
/// image whose entries are not the code the table names, is an error that
/// stops the run. Call before the title runs, and before
/// [`streamed_final`], which follows it.
/// `budget`: the pool budget the launch asked for in the title's place, in
/// bytes (`jaxe_gpu::pager`, `lower_budget`).
pub fn stream_pager(blake3_hex: &str, base: usize, budget: Option<u64>) -> Result<(), String> {
    let Some(p) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.stream_pager) else {
        return Err("no table of the streaming pager's entry points for this build (stream pager): the layer serves \
                    streamed memory only through its allocator in the pager's place"
            .into());
    };
    let replacements = [
        ("xmem_pager_init", p.init, pager_init as *const () as usize),
        (
            "xmem_pager_alloc_resource_map",
            p.alloc_map,
            pager_alloc_map as *const () as usize,
        ),
        (
            "xmem_pager_free_resource_map",
            p.free_map,
            pager_free_map as *const () as usize,
        ),
        (
            "xmem_pager_span_encode",
            p.span_encode,
            pager_span_encode as *const () as usize,
        ),
        (
            "xmem_readback_item_alloc_dest_q",
            p.readback_dest,
            readback_dest as *const () as usize,
        ),
    ];
    // SAFETY: the image is mapped at `base`; each entry's bytes are read.
    let differs = replacements
        .iter()
        .find(|(_, f, _)| unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) } != f.entry);
    if let Some((name, f, _)) = differs {
        return Err(format!(
            "{name} at title+{:#x} is not the code the table names (stream pager): the layer serves streamed memory \
             only through its allocator in the pager's place",
            f.rva
        ));
    }
    let _ = PAGER_GLOBALS.set(PagerGlobals {
        window_a: base + p.window_a,
        window_size: base + p.window_size,
        window_b: base + p.window_b,
        prereserved: base + p.prereserved,
        prereserved_size: base + p.prereserved_size,
        readback: p.readback_calls,
        base,
    });
    jaxe_hle::pager::install(
        jaxe_hle::pager::Title {
            lock: base + p.lock,
            lock_fn: base + p.lock_fn,
            unlock_fn: base + p.unlock_fn,
            used: base + p.used,
            budget: base + p.budget,
            starved: base + p.starved,
            peak: base + p.peak,
            categories: base + p.categories,
            pause: base + p.pause,
        },
        jaxe_hle::modules::dstorage::destination_in_flight,
        budget,
    );
    for (name, f, hook) in replacements {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, its entries compared above, and no title code runs yet.
        match unsafe { jaxe_loader::replace(base + f.rva, f.entry, hook) } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} replaced (stream pager)", f.rva),
            // With some replaced and not all, hand-outs and releases would
            // go to two allocators.
            Err(e) => panic!(
                "{name} at title+{:#x} not replaced after its entry was compared: {e}; the pager would be \
                              half replaced",
                f.rva
            ),
        }
    }
    stream_stop(base, p.stop);
    Ok(())
}

/// The title's function that calls a render phase, as it was; the offset
/// of the phase's number in its record; and for each number the names of
/// its zone on the card's rows and of its zone on the recording thread.
static PHASE_INVOKE: AtomicUsize = AtomicUsize::new(0);
static PHASE_ID: AtomicUsize = AtomicUsize::new(0);
static PHASE_NAMES: std::sync::OnceLock<Vec<(&'static str, &'static str)>> =
    std::sync::OnceLock::new();

/// In place of the title's call of a render phase: the same call, with the
/// phase named to the layer for as long as it records
/// (`jaxe_hle::cardzones::title_records`), and a zone on this thread.
extern "system" fn phase_invoke(phase: usize) -> u64 {
    // SAFETY: the address the detour stored, of the function's moved start.
    let original: extern "system" fn(usize) -> u64 =
        unsafe { std::mem::transmute(PHASE_INVOKE.load(Ordering::Acquire)) };
    // SAFETY: the title's record of the phase, which it is about to read.
    let id = unsafe { ((phase + PHASE_ID.load(Ordering::Relaxed)) as *const u32).read_unaligned() };
    let names = PHASE_NAMES
        .get()
        .and_then(|names| names.get(id as usize))
        .copied();
    let _zone = jaxe_tracy::Zone::named(names.map_or("title records a phase", |n| n.1));
    let before = jaxe_hle::cardzones::title_records(names.map(|n| n.0));
    let result = original(phase);
    jaxe_hle::cardzones::title_records(before);
    result
}

/// In a build that is a profiler's client: detours the title's call of a
/// render phase in the image at `base`, if it is a build we have it for,
/// so the zones of the card's time are grouped by the phase whose work
/// they are. Call before the title runs.
pub fn render_phases(blake3_hex: &str, base: usize) {
    if !jaxe_tracy::ON {
        return;
    }
    const WITHOUT: &str = "the zones of the card's time are not grouped by the title's phases";
    let Some(phases) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.render_phases) else {
        tracing::warn!("hook: none for this build (render phases): {WITHOUT}");
        return;
    };
    PHASE_ID.store(phases.id, Ordering::Relaxed);
    let _ = PHASE_NAMES.set(
        (0..256u32)
            .map(|id| -> (&'static str, &'static str) {
                let text = match phases.names.iter().find(|(n, _)| *n == id) {
                    Some((_, name)) => format!("phase {id}: {name}"),
                    None => format!("phase {id}"),
                };
                let recorded = format!("title records {text}");
                (
                    Box::leak(text.into_boxed_str()),
                    Box::leak(recorded.into_boxed_str()),
                )
            })
            .collect(),
    );
    let f = phases.invoke;
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            phase_invoke as *const () as usize,
            &PHASE_INVOKE,
        )
    } {
        Ok(()) => tracing::debug!(
            "hook: frame_render_phase_invoke at title+{:#x} (render phases)",
            f.rva
        ),
        Err(e) => tracing::warn!(
            "hook: frame_render_phase_invoke at title+{:#x} not placed: {e}; {WITHOUT} (render phases)",
            f.rva
        ),
    }
}

/// `frame_render_phases_create` as it was.
static PHASES_CREATE: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_render_phases_create()`: the function, which ends
/// with the title's own wait for all its pipeline jobs, then the layer's
/// wait for the host pipelines of what it created
/// (`jaxe_gpu::pipeline`, `make::wait_until_all_made`).
extern "system" fn phases_created() -> u64 {
    // SAFETY: the function as it was; it takes no argument.
    let original: extern "system" fn() -> u64 =
        unsafe { std::mem::transmute(PHASES_CREATE.load(Ordering::Acquire)) };
    let result = original();
    jaxe_hle::modules::d3d12x::wait_until_all_made();
    after_load_reset();
    result
}

/// After the title built its render phases (a loading screen's end): its frame reset once, 5 s later, at most once a
/// minute, as an F10 change of a restart-list option does. Some starts have flickering shadows or lights after a
/// load that such a reset cures. `JAXE_LOAD_RESET=0` turns it off.
fn after_load_reset() {
    use std::sync::atomic::AtomicU64;
    static LAST: AtomicU64 = AtomicU64::new(0);
    if std::env::var_os("JAXE_LOAD_RESET").is_some_and(|v| v == "0") {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if now.saturating_sub(LAST.load(Ordering::Relaxed)) < 60 {
        return;
    }
    LAST.store(now, Ordering::Relaxed);
    let _ = std::thread::Builder::new()
        .name("jaxe load reset".into())
        .spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(5));
            jaxe_hle::settings::reset_frame("after a load");
        });
}

/// Detours the routine that builds the title's render phases in the image
/// at `base`, if it is a build we have it for: the title then waits there
/// for the host pipelines too, and its world does not start before they
/// are made. Call before the title runs.
pub fn render_phases_create(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "a first run's world starts while its pipelines are still being made";
    let Some(f) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.render_phases_create) else {
        tracing::warn!("hook: none for this build (frame_render_phases_create): {WITHOUT}");
        return;
    };
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            phases_created as *const () as usize,
            &PHASES_CREATE,
        )
    } {
        Ok(()) => tracing::debug!(
            "hook: frame_render_phases_create at title+{:#x} (held until every pipeline is made)",
            f.rva
        ),
        Err(e) => tracing::warn!(
            "hook: frame_render_phases_create at title+{:#x} not placed: {e}; {WITHOUT}",
            f.rva
        ),
    }
}

/// `frame_game_state_ingame_tick_q` as it was.
static INGAME_TICK: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_game_state_ingame_tick_q(state)`: the function,
/// between the driver's sleep with the start of a frame's simulation and
/// that simulation's end (`jaxe_gpu::reflex`).
extern "system" fn ingame_ticking(state: usize) -> usize {
    // SAFETY: the function as it was; its caller passes the state alone.
    let original: extern "system" fn(usize) -> usize =
        unsafe { std::mem::transmute(INGAME_TICK.load(Ordering::Acquire)) };
    jaxe_hle::reflex::tick_begin();
    // AMD Anti-Lag 2 (JAXE_ANTILAG2=1): the driver's hold, before the frame's simulation reads input.
    jaxe_hle::antilag::frame_start();
    let result = original(state);
    jaxe_hle::reflex::tick_end();
    result
}

/// `frame_post_frame_token` as it was.
static POST_FRAME_TOKEN: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_post_frame_token(token)`, which the render thread
/// calls as it begins a frame: the frame takes its number
/// (`jaxe_gpu::reflex`), a change of upscaler not yet taken asks for the
/// title's frame reset (`jaxe_gpu::dlss` `render_frame_begins`), then
/// the function, which posts the item the submit thread runs.
extern "system" fn frame_token_posting(token: u64) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(u64) -> u64 =
        unsafe { std::mem::transmute(POST_FRAME_TOKEN.load(Ordering::Acquire)) };
    jaxe_hle::reflex::frame_posted(token);
    jaxe_hle::dlss::render_frame_begins();
    original(token)
}

/// Detours the title's in-game tick and its render thread's posting of a
/// frame's token item in the image at `base`, if it is a build we have them
/// for: the driver's low latency mode then decides when a frame's
/// simulation starts, the frame's number goes with it to its present, and
/// the render thread's frame begin is where the upscaler asks for a frame reset
/// (the third place, the frame heaps' flip, is a heap event's hook). Call
/// before the title runs.
pub fn reflex(blake3_hex: &str, base: usize) {
    let hooks = jaxe_game::hooks::hooks(blake3_hex);
    const NO_TICK: &str = "Reflex's markers have no simulation and its sleep is not called";
    const NO_POST: &str = "no present carries its tick's frame number, and a change of upscaler waits for the next start";
    let places = [
        (
            "frame_game_state_ingame_tick_q",
            hooks.and_then(|h| h.ingame_tick),
            ingame_ticking as *const () as usize,
            &INGAME_TICK,
            NO_TICK,
        ),
        (
            "frame_post_frame_token",
            hooks.and_then(|h| h.post_frame_token),
            frame_token_posting as *const () as usize,
            &POST_FRAME_TOKEN,
            NO_POST,
        ),
    ];
    for (name, function, replacement, original, without) in places {
        let Some(f) = function else {
            tracing::warn!("hook: none for this build ({name}): {without}");
            continue;
        };
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe {
            jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, replacement, original)
        } {
            Ok(()) => {
                tracing::debug!("hook: {name} at title+{:#x} (Reflex)", f.rva);
                if std::ptr::eq(original, &POST_FRAME_TOKEN) {
                    jaxe_hle::dlss::render_thread_hooked();
                }
            }
            Err(e) => tracing::warn!(
                "hook: {name} at title+{:#x} not placed: {e}; {without}",
                f.rva
            ),
        }
    }
}

/// The two functions that bind a global block's shared table, as they
/// were; where the title's byte per block is and how many blocks there are;
/// the lock one thread holds while a block's table is rewritten; first
/// binds that took the lock, and those of them that found another thread
/// holding it.
static GLOBAL_TABLE_BINDS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static GLOBAL_TABLE_WRITTEN: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static GLOBAL_TABLE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
static GLOBAL_TABLE_COUNTS: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];
thread_local! {
    /// This thread is inside a bind that holds the lock (a block's setter
    /// may bind another block).
    static GLOBAL_TABLE_INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// In place of `desc_global_table_bind_gfx_q(context, block)` and
/// `desc_global_table_bind_compute_q(context, block)`: the function, with
/// one thread at a time in it while the block's byte says its table is not
/// written this frame. The first thread rewrites the table and sets the
/// byte; the others wait, find the byte set and bind the address alone, so
/// no thread rewrites a table that another already records draws from
/// (`jaxe_game::hooks::GlobalTables`). A bind that finds the byte set
/// takes no lock: the byte is set after the last entry is written.
///
/// The title takes no lock here: two threads that find the byte clear both
/// rewrite the table, and a rewrite first writes the entry of the render
/// slot's state as the null view and then puts a view of a fresh copy
/// there. The console's card reads the entries when the lists run, after
/// every rewrite; the layer reads them as each draw is recorded
/// (`jaxe_gpu` `table_lists`), where a draw on one thread met another
/// thread's rewrite and read that entry as null for one frame.
fn global_table_bound<const N: usize>(context: u64, block: u64) -> u64 {
    // SAFETY: the function as it was, two integer arguments.
    let original: extern "system" fn(u64, u64) -> u64 =
        unsafe { std::mem::transmute(GLOBAL_TABLE_BINDS[N].load(Ordering::Acquire)) };
    let index = block as u32 as usize;
    let written = index < GLOBAL_TABLE_WRITTEN[1].load(Ordering::Relaxed)
        // SAFETY: the title's array of a byte per block, in its image.
        && unsafe { ((GLOBAL_TABLE_WRITTEN[0].load(Ordering::Relaxed) + index) as *const u8).read_volatile() } & 1 != 0;
    if written || GLOBAL_TABLE_INSIDE.get() {
        return original(context, block);
    }
    let held = match GLOBAL_TABLE_LOCK.try_lock() {
        Ok(held) => held,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let waited = GLOBAL_TABLE_COUNTS[1].fetch_add(1, Ordering::Relaxed) + 1;
            if waited.is_power_of_two() {
                tracing::debug!(
                    "global tables: a frame's first bind found another thread in one {waited} times so far, of {} \
                     first binds",
                    GLOBAL_TABLE_COUNTS[0].load(Ordering::Relaxed) + 1
                );
            }
            GLOBAL_TABLE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
        }
    };
    GLOBAL_TABLE_COUNTS[0].fetch_add(1, Ordering::Relaxed);
    GLOBAL_TABLE_INSIDE.set(true);
    let result = original(context, block);
    GLOBAL_TABLE_INSIDE.set(false);
    drop(held);
    result
}

extern "system" fn global_table_bound_gfx(context: u64, block: u64) -> u64 {
    global_table_bound::<0>(context, block)
}

extern "system" fn global_table_bound_compute(context: u64, block: u64) -> u64 {
    global_table_bound::<1>(context, block)
}

/// Detours the two functions that bind a global block's shared table in
/// the image at `base`, if it is a build we have them for, so that one
/// thread rewrites a block's table in a frame and no other thread records
/// from it meanwhile. Call before the title runs.
pub fn global_tables(blake3_hex: &str, base: usize) {
    const WITHOUT: &str =
        "threads that record may rewrite a shared table of views while another reads it";
    let Some(tables) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.global_tables) else {
        tracing::warn!("hook: none for this build (global tables): {WITHOUT}");
        return;
    };
    GLOBAL_TABLE_WRITTEN[0].store(base + tables.written, Ordering::Relaxed);
    GLOBAL_TABLE_WRITTEN[1].store(tables.blocks, Ordering::Relaxed);
    let binds = [
        (
            "desc_global_table_bind_gfx_q",
            global_table_bound_gfx as *const () as usize,
        ),
        (
            "desc_global_table_bind_compute_q",
            global_table_bound_compute as *const () as usize,
        ),
    ];
    for (((name, hook), f), original) in binds
        .into_iter()
        .zip(&tables.binds)
        .zip(&GLOBAL_TABLE_BINDS)
    {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) }
        {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (global tables)", f.rva),
            Err(e) => tracing::warn!(
                "hook: {name} at title+{:#x} not placed: {e}; {WITHOUT} (global tables)",
                f.rva
            ),
        }
    }
}

/// The two fill functions as they were (graphics, async compute).
static TABLE_FILLS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// In place of a descriptor table fill `fn(binding block, layout, table)`:
/// the function fills the table, then the layer is told the table and its
/// layout, for the bind that follows on this thread
/// (`jaxe_gpu::tablefill`).
fn table_filled<const N: usize>(block: u64, layout: u64, table: u64) -> u64 {
    // SAFETY: the function as it was, three integer arguments; it returns
    // nothing, and `rax` is passed back as it comes.
    let original: extern "system" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(TABLE_FILLS[N].load(Ordering::Acquire)) };
    let result = original(block, layout, table);
    jaxe_hle::tablefill::filled(table, layout);
    result
}

extern "system" fn table_filled_gfx(block: u64, layout: u64, table: u64) -> u64 {
    table_filled::<0>(block, layout, table)
}

extern "system" fn table_filled_compute(block: u64, layout: u64, table: u64) -> u64 {
    table_filled::<1>(block, layout, table)
}

/// Detours the two functions that fill a transient descriptor table in the
/// image at `base`, and places the title's array of persistent tables, so
/// that the layer is told what each table a draw binds holds. Without them
/// (another build, or a detour not placed) no transient table is described
/// and every draw or dispatch that reads one is dropped: the layer has no
/// other way to a table's contents. Call before the title runs.
pub fn descriptor_tables(blake3_hex: &str, base: usize) {
    const WITHOUT: &str =
        "every draw or dispatch that reads a transient descriptor table is dropped";
    let Some(tables) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.descriptor_tables) else {
        tracing::error!("hook: none for this build (descriptor table fills): {WITHOUT}");
        return;
    };
    jaxe_hle::tablefill::persistent_tables(
        base + tables.objects,
        tables.count,
        base + tables.made,
        tables.layout_at,
        tables.table_at,
    );
    let fills = [
        (
            "descriptor_table_fill",
            table_filled_gfx as *const () as usize,
        ),
        (
            "cctx_descriptor_table_fill_impl",
            table_filled_compute as *const () as usize,
        ),
    ];
    for (((name, hook), f), original) in fills.into_iter().zip(&tables.fills).zip(&TABLE_FILLS) {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) }
        {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (descriptor tables)", f.rva),
            Err(e) => tracing::error!(
                "hook: {name} at title+{:#x} not placed: {e}; {WITHOUT}",
                f.rva
            ),
        }
    }
}

/// The title's functions as they were, for the write-combined heap's
/// detours below.
#[cfg(feature = "diagnostics")]
static RING_LOCK: AtomicUsize = AtomicUsize::new(0);
static TEX_UNLOCK: AtomicUsize = AtomicUsize::new(0);
static RELEASE_PARTS: AtomicUsize = AtomicUsize::new(0);
static RING_FILL: AtomicUsize = AtomicUsize::new(0);
static BUFFER_RELEASE: AtomicUsize = AtomicUsize::new(0);
/// The functions that make rings whose members are taken, as they were.
static TAKEN_RINGS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// The functions that make rings whose members are buffer objects, as they
/// were.
static OBJECT_RINGS: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
/// The open-lock diagnostic's rings: where their globals are, and their
/// offsets in the image (their names).
#[cfg(feature = "diagnostics")]
static WATCHED_RINGS: [(AtomicUsize, AtomicUsize); 2] =
    [const { (AtomicUsize::new(0), AtomicUsize::new(0)) }; 2];

/// A title buffer's fields the write-combined heap's events need, as
/// `jaxe_game::hooks::WcHeapWrites` lays them out, and its bind flags
/// (+0xE, two bytes) for the diagnostics.
///
/// # Safety
/// `resource` is a resource object the title passed to one of its
/// functions, alive for the call.
pub(crate) unsafe fn resource_at(resource: *const u8) -> jaxe_hle::wcheap::Resource {
    // SAFETY: by the contract, the object's header.
    unsafe {
        let count = resource.add(8).cast::<u32>().read_unaligned() as usize;
        let stride = (resource.add(0xC).cast::<u16>().read_unaligned() & 0xFFF) as usize;
        jaxe_hle::wcheap::Resource {
            mem_flags: resource.add(0x10).cast::<u16>().read_unaligned(),
            bind: resource.add(0xE).cast::<u16>().read_unaligned(),
            memory: resource.add(0x18).cast::<u64>().read_unaligned() as usize,
            len: count * stride,
        }
    }
}

/// A title lock as it is now (`rage_tex_lock`).
///
/// # Safety
/// `lock` is a lock the title passed to one of its functions, alive for
/// the call; its resource, if not null, is alive too.
pub(crate) unsafe fn lock_at(lock: *const u8) -> jaxe_hle::wcheap::Lock {
    // SAFETY: by the contract, the lock's 64 bytes and its resource.
    unsafe {
        let resource = lock.add(0x30).cast::<u64>().read_unaligned() as *const u8;
        jaxe_hle::wcheap::Lock {
            ptr: lock.cast::<u64>().read_unaligned() as usize,
            size: lock.add(0x18).cast::<u32>().read_unaligned() as usize,
            mode: lock.add(0x3C).read(),
            resource: (!resource.is_null()).then(|| resource_at(resource)),
        }
    }
}

/// In place of `gbuf_ring_lock_write(ring, lock) -> bool` (diagnostics
/// builds): the function (which ends in `tex_lock`, told above), then a
/// lock of a watched ring is told to the open-lock diagnostic.
#[cfg(feature = "diagnostics")]
extern "system" fn ring_locked(ring: usize, lock: *mut u8) -> u64 {
    // SAFETY: as above, two arguments.
    let original: extern "system" fn(usize, *mut u8) -> u64 =
        unsafe { std::mem::transmute(RING_LOCK.load(Ordering::Acquire)) };
    let result = original(ring, lock);
    if result & 0xff != 0 {
        watched_ring_locked(ring, lock);
    }
    result
}

/// A ring lock that succeeded, if the ring is one the open-lock
/// diagnostic watches: its member locked, its members and its counter.
#[cfg(feature = "diagnostics")]
fn watched_ring_locked(ring: usize, lock: *const u8) {
    for (global, name) in &WATCHED_RINGS {
        let global = global.load(Ordering::Relaxed);
        // SAFETY: the title's global, eight bytes in its mapped image.
        if global == 0 || unsafe { (global as *const usize).read_volatile() } != ring {
            continue;
        }
        // SAFETY: the ring the title locked and the lock it passed, alive
        // for this call (`rage_gpu_buffer_ring`: members +0, flags +0x18,
        // counter +0x20; the lock's resource +0x30; a member's memory
        // +0x18).
        unsafe {
            let ring_at = ring as *const u8;
            let count: u8 = if ring_at.add(0x18).cast::<u32>().read_unaligned() & 2 != 0 {
                3
            } else {
                2
            };
            let resource = lock.add(0x30).cast::<usize>().read_unaligned();
            let mut members = [0usize; 3];
            let mut member = None;
            for i in 0..count as usize {
                let buffer = ring_at.add(8 * i).cast::<usize>().read_unaligned();
                if buffer != 0 {
                    members[i] = (buffer as *const u8)
                        .add(0x18)
                        .cast::<usize>()
                        .read_unaligned();
                }
                if buffer == resource {
                    member = Some(i as u8);
                }
            }
            let counter = ring_at.add(0x20).cast::<u64>().read_unaligned();
            jaxe_hle::wcheap::watched_ring_locked(
                name.load(Ordering::Relaxed),
                ring,
                member,
                members,
                count,
                counter,
            );
        }
        return;
    }
}

/// In place of `tex_unlock(lock)`: the end of the write window is told,
/// then the function runs with the lock's mode left for the Unmap it makes
/// (the texture events take it there: `tex_lock` never passes the mode to
/// the API), and the mode is taken back after it.
extern "system" fn tex_unlocking(lock: *mut u8) -> u64 {
    // SAFETY: as above, one argument; `rax` is passed back as it comes.
    let original: extern "system" fn(*mut u8) -> u64 =
        unsafe { std::mem::transmute(TEX_UNLOCK.load(Ordering::Acquire)) };
    // SAFETY: the lock the title passed, alive for this call.
    let l = unsafe { lock_at(lock) };
    jaxe_hle::wcheap::unlocking(l);
    jaxe_hle::texevents::unlocking(Some(l.mode));
    let result = original(lock);
    jaxe_hle::texevents::unlocking(None);
    result
}

/// In place of `gbuf_release(buffer)`: a buffer on borrowed memory is told
/// released (one that owns its memory is told by `gbuf_release_parts`,
/// which this calls) and a buffer over streamed memory ended, its piece
/// with it (`jaxe_gpu::pieces`: this is where the title ends a buffer
/// object's resource, from every class's destructor and for an object it
/// makes again); then the function runs.
extern "system" fn buffer_released(buffer: *const u8) -> u64 {
    // SAFETY: as above, one argument; `rax` passed back.
    let original: extern "system" fn(*const u8) -> u64 =
        unsafe { std::mem::transmute(BUFFER_RELEASE.load(Ordering::Acquire)) };
    // SAFETY: the buffer the title passed, alive for this call.
    let resource = unsafe { resource_at(buffer) };
    jaxe_hle::pieces::ended(buffer as usize, resource.memory);
    jaxe_hle::wcheap::buffer_releasing(resource);
    original(buffer)
}

/// In place of `gbuf_ring_fill(ring, flags, factory) -> bool`: the buffers
/// created while it runs on this thread are ring members.
extern "system" fn ring_filled(ring: *mut u8, flags: u32, factory: *const u8) -> u64 {
    // SAFETY: as above, three arguments; `rax` passed back.
    let original: extern "system" fn(*mut u8, u32, *const u8) -> u64 =
        unsafe { std::mem::transmute(RING_FILL.load(Ordering::Acquire)) };
    jaxe_hle::wcheap::ring_filling(true);
    let result = original(ring, flags, factory);
    jaxe_hle::wcheap::ring_filling(false);
    result
}

/// In place of function `N` of those that make rings whose members are
/// taken (at most three arguments; the four argument registers are passed
/// as found): the ring members made while it runs on this thread are the
/// GPU's.
extern "system" fn taken_rings_made<const N: usize>(a: u64, b: u64, c: u64, d: u64) -> u64 {
    // SAFETY: the function as it was; `rax` passed back.
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(TAKEN_RINGS[N].load(Ordering::Acquire)) };
    jaxe_hle::wcheap::taken_rings_making(true);
    let result = original(a, b, c, d);
    jaxe_hle::wcheap::taken_rings_making(false);
    result
}

/// In place of function `N` of those that make rings whose members are
/// buffer objects despite their bind (at most three arguments; the four
/// argument registers are passed as found): the ring members made while it
/// runs on this thread are in the CPU-written class.
extern "system" fn object_rings_made<const N: usize>(a: u64, b: u64, c: u64, d: u64) -> u64 {
    // SAFETY: the function as it was; `rax` passed back.
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(OBJECT_RINGS[N].load(Ordering::Acquire)) };
    jaxe_hle::wcheap::object_rings_making(true);
    let result = original(a, b, c, d);
    jaxe_hle::wcheap::object_rings_making(false);
    result
}

/// In place of `gbuf_release_parts(parts)`: the buffer's memory is told
/// released, then the function gives it back.
extern "system" fn buffer_parts_released(parts: *const u8) -> u64 {
    // SAFETY: as above, one argument; `rax` passed back.
    let original: extern "system" fn(*const u8) -> u64 =
        unsafe { std::mem::transmute(RELEASE_PARTS.load(Ordering::Acquire)) };
    // SAFETY: the parts record the title passed, alive for this call.
    let (memory, cpu_kind) = unsafe {
        (
            parts.add(0x18).cast::<u64>().read_unaligned() as usize,
            parts.add(0x10).read(),
        )
    };
    jaxe_hle::wcheap::released(memory, cpu_kind);
    original(parts)
}

/// Detours the write-combined heap's write windows (`gbuf_ring_lock_write`,
/// `tex_unlock`) and its buffers' release in the image at `base`, if it is
/// a build we have them for, and has the replacements of `tex_lock` and
/// `gbuf_create_resource` tell their events (`crate::pieces`): what they
/// say makes buffers there final for the host copies
/// (`jaxe_gpu::wcheap`). Call before the title runs.
pub fn wcheap_final(blake3_hex: &str, base: usize) {
    let Some(writes) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.wcheap) else {
        tracing::warn!(
            "hook: none for this build (write-combined heap): nothing in the write-combined heap is final"
        );
        return;
    };
    // The ends first: the release (without it a range would stay final
    // over memory handed to another owner), the unlock, then the lock's
    // event and the ring fill, then the creation's event. A failure leaves
    // the rest unplaced, and what is placed makes nothing final without
    // what follows it. The ring fill goes before the creation's event:
    // without it a ring member could not be told apart from a buffer the GPU
    // is given, and no creation is seen.
    let detours = [
        (
            "gbuf_release_parts",
            &writes.release,
            buffer_parts_released as *const () as usize,
            &RELEASE_PARTS,
        ),
        (
            "tex_unlock",
            &writes.unlock,
            tex_unlocking as *const () as usize,
            &TEX_UNLOCK,
        ),
        (
            "gbuf_ring_fill",
            &writes.ring_fill,
            ring_filled as *const () as usize,
            &RING_FILL,
        ),
    ];
    for (i, (name, f, hook, original)) in detours.into_iter().enumerate() {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) }
        {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (write-combined heap)", f.rva),
            Err(e) => {
                tracing::warn!(
                    "hook: {name} at title+{:#x} not placed: {e}; the hooks after it are not placed \
                     (write-combined heap)",
                    f.rva
                );
                if i == 2 {
                    crate::pieces::wcheap_hooked(false);
                }
                return;
            }
        }
    }
    crate::pieces::wcheap_hooked(true);
    // The rings whose members are taken: without a hook its rings'
    // members are mirrored ring members, as every other ring's.
    let hooks = [
        taken_rings_made::<0> as *const () as usize,
        taken_rings_made::<1> as *const () as usize,
        taken_rings_made::<2> as *const () as usize,
        taken_rings_made::<3> as *const () as usize,
    ];
    for ((f, hook), original) in writes.taken_rings.iter().zip(hooks).zip(&TAKEN_RINGS) {
        // SAFETY: as above.
        match unsafe { jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) }
        {
            Ok(()) => tracing::debug!(
                "hook: a creation of taken rings at title+{:#x} (write-combined heap)",
                f.rva
            ),
            Err(e) => tracing::warn!(
                "hook: a creation of taken rings at title+{:#x} not placed: {e}; its rings' members are \
                 mirrored (write-combined heap)",
                f.rva
            ),
        }
    }
    // The rings whose members are buffer objects: without a hook its rings'
    // members are mirrored ring members, as every other ring's with a
    // copy-destination bind.
    let hooks = [object_rings_made::<0> as *const () as usize];
    for ((f, hook), original) in writes.object_rings.iter().zip(hooks).zip(&OBJECT_RINGS) {
        // SAFETY: as above.
        match unsafe { jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) }
        {
            Ok(()) => tracing::debug!(
                "hook: a creation of object rings at title+{:#x} (write-combined heap)",
                f.rva
            ),
            Err(e) => tracing::warn!(
                "hook: a creation of object rings at title+{:#x} not placed: {e}; its rings' members are \
                 mirrored (write-combined heap)",
                f.rva
            ),
        }
    }
    // The open-lock diagnostic's rings and its detour of the ring lock.
    #[cfg(feature = "diagnostics")]
    {
        let watched = &writes.watched_rings;
        for ((global, name), &rva) in WATCHED_RINGS.iter().zip(watched.rings) {
            global.store(base + rva, Ordering::Relaxed);
            name.store(rva, Ordering::Relaxed);
        }
        jaxe_hle::wcheap::watch_rings(jaxe_hle::wcheap::RingWatch {
            tls_index: jaxe_loader::title_tls_index(),
            flags_at: watched.thread_flags,
            flags_mask: watched.thread_mask,
            live_counter: base + watched.live_counter,
            snapshot_counter: base + watched.snapshot_counter,
        });
        let f = &writes.ring_lock;
        let hook = ring_locked as *const () as usize;
        // SAFETY: as above.
        match unsafe {
            jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, &RING_LOCK)
        } {
            Ok(()) => tracing::debug!(
                "hook: gbuf_ring_lock_write at title+{:#x} (write-combined heap, diagnostics)",
                f.rva
            ),
            Err(e) => tracing::debug!(
                "hook: gbuf_ring_lock_write at title+{:#x} not placed: {e}; the watched rings' line is empty \
                 (write-combined heap, diagnostics)",
                f.rva
            ),
        }
    }
    // The release of a buffer on borrowed memory: without it no such
    // buffer is registered (`jaxe_gpu::wcheap::created_borrowed`), and
    // a piece ends only when its object is made again or the allocator
    // takes its memory back (so too where a failure above left this
    // unplaced).
    let f = &writes.buffer_release;
    let hook = buffer_released as *const () as usize;
    // SAFETY: as above.
    match unsafe {
        jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, &BUFFER_RELEASE)
    } {
        Ok(()) => {
            jaxe_hle::wcheap::borrowed_releases_seen();
            tracing::debug!(
                "hook: gbuf_release at title+{:#x} (write-combined heap; a piece's end)",
                f.rva
            );
        }
        Err(e) => tracing::warn!(
            "hook: gbuf_release at title+{:#x} not placed: {e}; no buffer on borrowed memory is registered \
             (write-combined heap), and no piece ends with its buffer object",
            f.rva
        ),
    }
}

/// The title's upscaler pick as it was, and where its caps are.
static PICK_MODE: AtomicUsize = AtomicUsize::new(0);
static UPSCALER_CAPS: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_upscaler_pick_mode() -> u32`: the function itself,
/// then where it picked the title's own upscaler (6) on a device that is
/// not a Series S, FidelityFX (7) under the same condition on the caps as
/// its Series S branch (0x40), read after the call (it fills them on first
/// use), while the settings have DLSS or FSR as the title last took them
/// (`jaxe_gpu::dlss` `answers`). FidelityFX is then answered by that.
extern "system" fn upscaler_mode_picked() -> u32 {
    // SAFETY: what the detour stored before this could be reached: the
    // function as it was, which takes nothing and returns the mode in eax.
    let original: extern "system" fn() -> u32 =
        unsafe { std::mem::transmute(PICK_MODE.load(Ordering::Acquire)) };
    let picked = original();
    // SAFETY: the title's global, a byte in its mapped image.
    let caps = unsafe { (UPSCALER_CAPS.load(Ordering::Relaxed) as *const u8).read_volatile() };
    let answered = if picked == 6 && caps & 0x40 != 0 && jaxe_hle::dlss::answers() {
        7
    } else {
        picked
    };
    jaxe_hle::dlss::mode_picked(picked, answered);
    answered
}

/// The title's viewport records, as addresses ([`camera_source`]).
static VIEWPORTS: std::sync::OnceLock<(jaxe_game::hooks::Viewports, usize, u32)> =
    std::sync::OnceLock::new();

/// The calling thread's block of the title's static thread-local data.
/// The title's code reads it as slot 0 of the thread's TLS array (it was
/// built as the process's executable); the loader maps the title as a
/// library with a TLS index of its own and redirects those loads
/// (`jaxe_loader::title_tls_index`), so code of ours that does what a
/// title function does takes the block from that index. Slot 0 is another
/// module's block: a write at a title offset there lands past its end, in
/// whatever the heap put behind it.
pub(crate) fn title_tls_block() -> usize {
    let array: usize;
    // SAFETY: reads the TEB's pointer to the calling thread's TLS array.
    unsafe {
        std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags))
    };
    let index = jaxe_loader::title_tls_index().unwrap_or(0) as usize;
    // SAFETY: the array has a slot for every TLS index of the process.
    unsafe { ((array + index * 8) as *const usize).read() }
}

/// The camera of the frame the calling thread draws, from the title's
/// viewport record: the one `pass_postfx_chain_q` takes its upscaler's
/// planes and field of view from, picked as it picks it (by the thread's
/// flags). For frame generation (`jaxe_gpu::dlssfg`), which checks it
/// against the dispatch.
fn camera() -> Option<jaxe_hle::dlssfg::Camera> {
    let (v, base, tls_index) = VIEWPORTS.get()?;
    let array: usize;
    // SAFETY: reads the TEB's pointer to the calling thread's TLS array.
    unsafe {
        std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags))
    };
    if array == 0 {
        return None;
    }
    // SAFETY: the thread's TLS array and, if the thread has one, the
    // title's static block in it (the dispatch is recorded by a thread of
    // the title's); the title's globals in its mapped image, the index
    // bounded so that the record read is inside it.
    unsafe {
        let block = ((array + 8 * *tls_index as usize) as *const usize).read();
        if block == 0 {
            return None;
        }
        let flags = ((block + v.thread_flags) as *const u32).read_unaligned();
        let index = ((base + v.index[usize::from(flags & v.thread_mask != 0)]) as *const i32)
            .read_volatile();
        if !(0..16).contains(&index) {
            return None;
        }
        let record = base + v.table + index as usize * v.record;
        let matrix = ((record + v.camera) as *const [[f32; 4]; 4]).read_volatile();
        let [near, far, fov_degrees, aspect] =
            ((record + v.perspective) as *const [f32; 4]).read_volatile();
        Some(jaxe_hle::dlssfg::Camera {
            matrix,
            near,
            far,
            fov_degrees,
            aspect,
        })
    }
}

/// Gives frame generation the title's camera, if this build's viewport
/// records are known; false if not. Call before the title runs.
pub fn camera_source(blake3_hex: &str, base: usize) -> bool {
    let Some(viewports) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.viewports) else {
        return false;
    };
    let Some(tls_index) = jaxe_loader::title_tls_index() else {
        return false;
    };
    let _ = VIEWPORTS.set((viewports, base, tls_index));
    jaxe_hle::dlssfg::set_camera_source(camera);
    true
}

/// The FidelityFX object's render size as it was.
static FSR_RENDER_SIZE: AtomicUsize = AtomicUsize::new(0);

/// The frame reset's callback that sets the sizes, as it was.
static RESET_SIZES: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_reset_cb_output_render_size()`: what the settings ask
/// of the upscaler is taken (`jaxe_gpu::dlss` `resetting`), then the function
/// itself, which asks the upscaler's pick and render size, as does every
/// callback of the reset after it.
extern "system" fn reset_sizes() {
    jaxe_hle::dlss::resetting();
    // SAFETY: what the detour stored before this could be reached: the
    // function as it was, which takes nothing and returns nothing.
    let original: extern "system" fn() =
        unsafe { std::mem::transmute(RESET_SIZES.load(Ordering::Acquire)) };
    original()
}

/// In place of `frame_upscaler_fsr_render_size`: the function itself, then
/// a render size of ours over its results. On a device that is not a
/// Series S the function gives the output size, which no state of the
/// title renders at (its own upscaler renders at 0.6667 of the output on
/// both consoles, its Series S branch here too) and whose render targets
/// the title's write-combined heap has no room for.
/// The render size on the path DLSS or FSR answers is the part of the output size
/// the settings ask for, on the title's grid (`jaxe_gpu::dlss`
/// `render_size`); the title's own on its consoles is 0.6667, DLSS Quality.
extern "system" fn fsr_render_size(
    fsr: usize,
    width: *mut i32,
    height: *mut i32,
    out_width: i32,
    out_height: i32,
) -> i32 {
    type Original = extern "system" fn(usize, *mut i32, *mut i32, i32, i32) -> i32;
    // SAFETY: what the detour stored before this could be reached: the
    // function as it was.
    let original: Original =
        unsafe { std::mem::transmute(FSR_RENDER_SIZE.load(Ordering::Acquire)) };
    original(fsr, width, height, out_width, out_height);
    let (w, h) = jaxe_hle::dlss::render_size(out_width, out_height);
    // SAFETY: the two results the title's function has just written.
    unsafe {
        width.write(w);
        height.write(h);
    }
    h
}

/// Detours the title's upscaler pick in the image at `base` so that the
/// FidelityFX path is taken (`JAXE_UPSCALER`), and that path's render size;
/// false if not placed, which leaves the pick as it was. Call before the
/// title runs.
pub fn upscaler_mode(base: usize, mode: &jaxe_game::hooks::UpscalerMode) -> bool {
    UPSCALER_CAPS.store(base + mode.caps, Ordering::Relaxed);
    // The render size first: the path is not taken without it.
    let f = &mode.render_size;
    let entry = fsr_render_size as *const () as usize;
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            entry,
            &FSR_RENDER_SIZE,
        )
    } {
        Ok(()) => tracing::debug!(
            "hook: frame_upscaler_fsr_render_size at title+{:#x} (JAXE_UPSCALER): the settings' part of the output size",
            f.rva
        ),
        Err(e) => {
            println!(
                "dlss           not used: frame_upscaler_fsr_render_size at title+{:#x} not placed: {e}",
                f.rva
            );
            jaxe_hle::dlss::not_used("a hook of the title's upscaler was not placed");
            return false;
        }
    }
    let f = &mode.pick;
    let entry = upscaler_mode_picked as *const () as usize;
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe { jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, entry, &PICK_MODE) } {
        Ok(()) => {
            tracing::debug!(
                "hook: frame_upscaler_pick_mode at title+{:#x} (JAXE_UPSCALER): the FidelityFX path, answered by DLSS or FSR",
                f.rva
            );
            // The frame reset last: a change of the settings while the
            // title runs needs it, the start does not.
            let f = &mode.reset_sizes;
            let entry = reset_sizes as *const () as usize;
            // SAFETY: as above.
            match unsafe {
                jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, entry, &RESET_SIZES)
            } {
                Ok(()) => {
                    jaxe_hle::dlss::reset_hooked(base + mode.reset_request);
                    tracing::debug!(
                        "hook: frame_reset_cb_output_render_size at title+{:#x} (JAXE_UPSCALER): the settings' \
                         upscaler and render size taken at the title's frame reset",
                        f.rva
                    );
                }
                Err(e) => tracing::warn!(
                    "upscaler: frame_reset_cb_output_render_size at title+{:#x} not placed: {e}; a change of upscaler \
                     or its render size waits for the next start",
                    f.rva
                ),
            }
            true
        }
        Err(e) => {
            println!(
                "dlss           not used: frame_upscaler_pick_mode at title+{:#x} not placed: {e}",
                f.rva
            );
            jaxe_hle::dlss::not_used("a hook of the title's upscaler was not placed");
            false
        }
    }
}

/// `xmem_alloc_wc_256_or_break` and `xmem_free_bvh` as they were.
static BVH_ALLOC: AtomicUsize = AtomicUsize::new(0);
static BVH_FREE: AtomicUsize = AtomicUsize::new(0);

/// In place of `xmem_alloc_wc_256_or_break(size)`: a host buffer's card address
/// (`jaxe_gpu::bvh::structure_block`), or what the function as it was makes, a block of the
/// write-combined heap.
extern "system" fn bvh_alloc(size: u64) -> u64 {
    jaxe_hle::bvh::structure_block(size, |size| {
        // SAFETY: the function as it was, which takes the size and returns the address.
        let original: extern "system" fn(u64) -> u64 =
            unsafe { std::mem::transmute(BVH_ALLOC.load(Ordering::Acquire)) };
        original(size)
    })
}

/// In place of `xmem_free_bvh(memory)`: the layer ends what it holds at the address
/// (`jaxe_gpu::bvh::structure_freed`), then the function as it was gives the memory back
/// unless it was a buffer of the layer's. The function returns nothing (it ends in jumps to
/// the two frees, or returns what a test left in `rax`; the callers read in the database call
/// it for nothing back), so 0 stands for it when it does not run.
extern "system" fn bvh_freed(memory: u64) -> u64 {
    if !jaxe_hle::bvh::structure_freed(memory) {
        return 0;
    }
    // SAFETY: the function as it was, which takes the address; its `rax` is passed back.
    let original: extern "system" fn(u64) -> u64 =
        unsafe { std::mem::transmute(BVH_FREE.load(Ordering::Acquire)) };
    original(memory)
}

/// Detours `xmem_alloc_wc_256_or_break` and `xmem_free_bvh` in the image at `base`, both or
/// neither (both entries compared first), and gives `jaxe_gpu::bvh` the structure arena's
/// global and the allocation-failure counts. True when both are in place: only then may the
/// builder's imports be hooked (`run.rs` `bvh_builder`), so that the title's structure memory
/// is the layer's buffers exactly when the layer builds the title's structures. Until the
/// imports are hooked the detours run the functions as they were. Call before the title runs.
pub fn bvh_memory(blake3_hex: &str, base: usize) -> bool {
    let hooks = jaxe_game::hooks::hooks(blake3_hex);
    let (Some(alloc), Some(free), Some(arena)) = (
        hooks.and_then(|h| h.bvh_alloc),
        hooks.and_then(|h| h.bvh_free),
        hooks.and_then(|h| h.bvh_arena),
    ) else {
        tracing::warn!(
            "hook: none for this build (xmem_alloc_wc_256_or_break, xmem_free_bvh, g_mem_bvh_arena_q)"
        );
        return false;
    };
    // SAFETY: the image is mapped at `base`; each entry's bytes are read.
    let differs = [("xmem_alloc_wc_256_or_break", alloc), ("xmem_free_bvh", free)]
        .into_iter()
        .find(|(_, f)| unsafe { std::slice::from_raw_parts((base + f.rva) as *const u8, f.entry.len()) } != f.entry);
    if let Some((name, f)) = differs {
        tracing::warn!(
            "hook: {name} at title+{:#x} is not the code the table names",
            f.rva
        );
        return false;
    }
    jaxe_hle::bvh::arena_at(
        base + arena,
        hooks.and_then(|h| h.bvh_alloc_fail).map(|rva| base + rva),
    );
    let placed = [
        (
            "xmem_alloc_wc_256_or_break",
            alloc,
            bvh_alloc as *const () as usize,
            &BVH_ALLOC,
        ),
        (
            "xmem_free_bvh",
            free,
            bvh_freed as *const () as usize,
            &BVH_FREE,
        ),
    ];
    for (name, f, hook, original) in placed {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`, its entry
        // compared above, and no title code runs yet. A detour placed before the other fails
        // runs the function as it was until the imports are hooked, which they then are not.
        match unsafe { jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) }
        {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (host ray tracing)", f.rva),
            Err(e) => {
                tracing::warn!("hook: {name} at title+{:#x} not placed: {e}", f.rva);
                return false;
            }
        }
    }
    true
}

/// `desc_view_pool_free` as it was.
static VIEW_POOL_FREE: AtomicUsize = AtomicUsize::new(0);

/// In place of `desc_view_pool_free(slot)`: the layer is told that the
/// slot is no texture's any more; the slot's record is made to read as no
/// view and the slot is held back from the title's pool until no list in
/// flight can name it, when the function as it was pushes it
/// (`jaxe_gpu::slotfree`); then the layer is told that the slot holds no
/// view (`jaxe_gpu::descriptor`). The function's `rax` was its
/// compare-and-exchange's leftover, which no caller reads:
/// `desc_view_free_slot` and `gbuf_release_parts` return nothing, and
/// `desc_view_free_slot_nocheck` leaves `rax` as it came when the view has
/// no slot.
extern "system" fn view_pool_freed(slot: u64) -> u64 {
    jaxe_hle::view_slot_freeing(slot);
    jaxe_hle::slotfree::defer(slot);
    jaxe_hle::view_slot_freed(slot);
    0
}

/// Detours `desc_view_pool_free` in the image at `base`, if it is a build
/// we have it for: a view slot the title frees is told to the layer, which
/// no device call does. Call before the title runs.
pub fn view_pool_free(blake3_hex: &str, base: usize) {
    const WITHOUT: &str =
        "a freed view slot is found by the sweep of the buffer views picked by index";
    let Some(f) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.view_pool_free) else {
        tracing::warn!("hook: none for this build (desc_view_pool_free): {WITHOUT}");
        return;
    };
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title
    // code runs yet.
    match unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            view_pool_freed as *const () as usize,
            &VIEW_POOL_FREE,
        )
    } {
        Ok(()) => {
            jaxe_hle::slotfree::placed(VIEW_POOL_FREE.load(Ordering::Acquire));
            tracing::debug!(
                "hook: desc_view_pool_free at title+{:#x} (freed view slots, held back from the pool)",
                f.rva
            );
        }
        Err(e) => tracing::warn!(
            "hook: desc_view_pool_free at title+{:#x} not placed: {e}; {WITHOUT}",
            f.rva
        ),
    }
}

/// In place of `tex_stream_band_from_thresholds(d2, thresholds, n, scale)`:
/// the title's band (`jaxe_game::hooks` `Hooks::stream_band` has its
/// rule), less the levels the texture detail asks for
/// (`jaxe_hle::cardmem::texture_drop`), at least 0.
///
/// The title asks for a texture's levels by band, one mip level a band, 3
/// the finest, from its distance against thresholds four times apart (two
/// times in distance). So every band less k is every streamed texture asked
/// for k levels coarser at every distance: the finest k levels of those
/// near the camera, and as far out as their bands reach. Scaling the
/// thresholds instead (the title's free-memory scale, the view's scale
/// terms) moves the bands outward but leaves the nearest textures whole, and
/// misses paths that build thresholds without that term or shrinks the
/// range of entities streamed at all. The title drops the
/// levels through its own jobs and sets its own views; a texture whose
/// class has fewer levels is capped by the title after this, as before.
extern "system" fn stream_band(d2: f32, thresholds: *const f32, n: u32, scale: f32) -> u32 {
    let x = d2 * scale;
    // With none the title reads nothing (the pointer need not be one).
    let i = if n == 0 {
        0
    } else {
        // SAFETY: the title's `n` thresholds, as the function it replaces
        // reads them.
        let thresholds = unsafe { std::slice::from_raw_parts(thresholds, n as usize) };
        thresholds.iter().position(|&t| t > x).unwrap_or(n as usize)
    };
    let band = 3u32.saturating_sub(i as u32);
    jaxe_hle::cardmem::streaming_band(band)
}

/// Replaces the title's band choice of streamed textures in the image at
/// `base` ([`stream_band`]), if it is a build we have it for: the texture
/// detail of the menu then takes effect. Call before the title runs.
pub fn stream_band_choice(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "the texture detail option does nothing";
    let Some(f) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.stream_band) else {
        tracing::warn!("hook: none for this build (tex_stream_band_from_thresholds): {WITHOUT}");
        return;
    };
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, its entry compared by
    // the call; the replacement has the function's signature and no title code runs yet.
    match unsafe { jaxe_loader::replace(base + f.rva, f.entry, stream_band as *const () as usize) }
    {
        Ok(()) => {
            jaxe_hle::cardmem::texture_drop_placed();
            tracing::debug!(
                "hook: tex_stream_band_from_thresholds at title+{:#x} replaced (texture detail)",
                f.rva
            );
        }
        Err(e) => tracing::warn!(
            "hook: tex_stream_band_from_thresholds at title+{:#x} not replaced: {e}; {WITHOUT}",
            f.rva
        ),
    }
}

/// `frame_settings_mgr_apply` and `frame_settings_mgr_update` as they were.
static SETTINGS_APPLY: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "diagnostics")]
static SETTINGS_UPDATE: AtomicUsize = AtomicUsize::new(0);
/// `frame_settings_mgr_needs_update` as it was.
static SETTINGS_ASK: AtomicUsize = AtomicUsize::new(0);

static WORLD_INIT: AtomicUsize = AtomicUsize::new(0);
static WORLD_DETAIL: AtomicUsize = AtomicUsize::new(0);

extern "system" fn world_initialized() {
    // SAFETY: installed only for the known no-argument world initializer.
    let init: extern "system" fn() =
        unsafe { std::mem::transmute(WORLD_INIT.load(Ordering::Acquire)) };
    init();
    let Some(distance) = jaxe_hle::settings::applied_object_distance() else {
        return;
    };
    if distance == 1.0 {
        return;
    }
    let scale = WORLD_DETAIL.load(Ordering::Acquire) as *mut f32;
    // SAFETY: the matching image's initializer just set up the four writable
    // scales, before returning to the world startup code. Only the first is
    // lod_scale. Leave a non-default value supplied by the title intact.
    unsafe {
        if scale.read() == 1.0 {
            scale.write(distance);
            tracing::debug!("settings: restored object distance {distance} after world init");
        }
    }
}

// Settings, environment and hook targets are shared by all tests in a process.
#[cfg(test)]
fn settings_fixture(name: &str, pro_detail: bool, test: impl FnOnce(&std::path::Path)) {
    const CHILD: &str = "JAXE_TEST_SETTINGS_FIXTURE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("JAXE_") {
                cmd.env_remove(k);
            }
        }
        if name == "hooks::travel_tree_settings_preserve_explicit_picks" {
            cmd.env("JAXE_TREE_VISIBILITY", "1");
            if !pro_detail {
                cmd.env("JAXE_DRIVING_TRIALS", "0");
            }
        }
        let output = cmd
            .args(["--exact", name])
            .env(CHILD, "1")
            .env("JAXE_PRO_DETAIL", if pro_detail { "1" } else { "0" })
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    if std::env::var("JAXE_PRO_DETAIL").is_ok_and(|v| v == "1") != pro_detail {
        return;
    }
    let dir = std::env::temp_dir().join(format!("jaxe-settings-fixture-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("settings.ini");
    test(&file);
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir.join("history")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn pro_detail_uses_the_actual_preset_and_keeps_f10_choices() {
    use jaxe_game::settings::{BLOCK_SIZE, PRESET_AT, PS5_PRO_PRESET};
    for enabled in [false, true] {
        settings_fixture(
            "hooks::pro_detail_uses_the_actual_preset_and_keeps_f10_choices",
            enabled,
            |file| {
                for preset in [0, PS5_PRO_PRESET] {
                    for manual in [false, true] {
                        let text = if manual {
                            "[untested]\nped_max_texture_quality = medium\nvrs_enabled = on\n"
                        } else {
                            "[untested]\n"
                        };
                        std::fs::write(file, text).unwrap();
                        jaxe_hle::settings::load(file.to_owned());
                        let mut block = [0u8; BLOCK_SIZE];
                        block[PRESET_AT..PRESET_AT + 4].copy_from_slice(&preset.to_le_bytes());
                        block[0x619] = 1;
                        let trial = enabled && preset == PS5_PRO_PRESET;
                        let mut expected = block;
                        // The normal fog grid also sets the title's unclamped flag.
                        expected[0x5e8] = 1;
                        // Normal settings raise the tree and its distant stand-in together.
                        expected[0x5c8] = 2;
                        expected[0x5d0] = 2;
                        if trial {
                            expected[0x57c] = 3;
                            expected[0x580] = 3;
                            expected[0x610] = 2;
                            expected[0x619] = 0;
                        }
                        if manual {
                            expected[0x57c] = 1;
                            expected[0x619] = 1;
                        }
                        for _ in 0..2 {
                            // SAFETY: this test owns a complete settings block.
                            unsafe { jaxe_hle::settings::applying(block.as_mut_ptr()) };
                            for (offset, (&got, want)) in block.iter().zip(expected).enumerate() {
                                assert_eq!(
                                    got, want,
                                    "offset {offset:#x}, trial={trial}, manual={manual}"
                                );
                            }
                        }
                        assert_eq!(std::fs::read_to_string(file).unwrap(), text);
                    }
                }
            },
        );
    }
}

#[test]
fn travel_tree_settings_preserve_explicit_picks() {
    for enabled in [false, true] {
        settings_fixture("hooks::travel_tree_settings_preserve_explicit_picks", enabled, |file| {
            for (manual, original) in [
                (false, 1.0f32),
                (false, 1.5),
                (false, 0.75),
                (false, 2.0),
                (true, 1.0),
            ] {
                let text = if manual {
                    "[untested]\ntree_quality = low\nimposter_quality = ultra\nlod_scale = 0.5\nsmall_cull_threshold = 2\n"
                } else {
                    "[untested]\n"
                };
                std::fs::write(file, text).unwrap();
                jaxe_hle::settings::load(file.to_owned());
                let mut block = [0u8; jaxe_game::settings::BLOCK_SIZE];
                block[0x524..0x528].copy_from_slice(&original.to_le_bytes());
                block[0x5c8] = 1;
                block[0x55c..0x560].copy_from_slice(&1.0f32.to_le_bytes());
                for _ in 0..2 {
                    // SAFETY: the whole writable fixture block.
                    unsafe { jaxe_hle::settings::applying(block.as_mut_ptr()) };
                    let distance = f32::from_le_bytes(block[0x524..0x528].try_into().unwrap());
                    let threshold = f32::from_le_bytes(block[0x55c..0x560].try_into().unwrap());
                    assert_eq!(threshold, if manual { 2.0 } else if enabled { 0.0 } else { 1.0 });
                    let actual = (block[0x5c8], block[0x5d0], distance);
                    let auto_distance = enabled && matches!(original, 1.0 | 1.5);
                    let expected = if manual {
                        (0, 3, 0.5)
                    } else if enabled {
                        (2, 2, if auto_distance { 1.5 } else { original })
                    } else {
                        (1, 0, original)
                    };
                    assert_eq!(actual, expected);
                    assert_eq!(
                        jaxe_hle::settings::applied_object_distance(),
                        (manual || auto_distance).then_some(expected.2),
                    );
                }
                assert_eq!(std::fs::read_to_string(file).unwrap(), text);
            }
        });
    }
}

#[test]
fn world_init_restores_only_the_applied_object_distance() {
    settings_fixture(
        "hooks::world_init_restores_only_the_applied_object_distance",
        false,
        |file| {
            extern "system" fn reset() {
                // SAFETY: the test puts a valid four-float array here before calling.
                unsafe { (WORLD_DETAIL.load(Ordering::Acquire) as *mut [f32; 4]).write([1.0; 4]) };
            }
            extern "system" fn custom() {
                // SAFETY: same array as in reset.
                unsafe { (WORLD_DETAIL.load(Ordering::Acquire) as *mut f32).write(0.875) };
            }
            let mut world = [0.0f32; 4];
            WORLD_DETAIL.store(world.as_mut_ptr() as usize, Ordering::Release);
            for (pick, expected) in [
                ("0.75", 0.75f32),
                ("1.5", 1.5),
                ("1", 1.0),
                ("default", 1.5),
                ("bad", 1.5),
            ] {
                let text = format!("[untested]\nlod_scale = {pick}\ngrass_lod = 0.5\n");
                std::fs::write(file, &text).unwrap();
                jaxe_hle::settings::load(file.to_owned());
                WORLD_INIT.store(reset as *const () as usize, Ordering::Release);
                world_initialized();
                assert_eq!(world, [1.0; 4]);
                let mut block = [0u8; jaxe_game::settings::BLOCK_SIZE];
                block[0x524..0x528].copy_from_slice(&1.0f32.to_le_bytes());
                // SAFETY: exclusive access to a complete settings block.
                unsafe { jaxe_hle::settings::applying(block.as_mut_ptr()) };
                assert_eq!(&block[0x524..0x528], &expected.to_le_bytes());
                world_initialized();
                assert_eq!(world, [expected, 1.0, 1.0, 1.0], "{pick}");
                WORLD_INIT.store(custom as *const () as usize, Ordering::Release);
                world_initialized();
                assert_eq!(world[0], 0.875);
                assert_eq!(std::fs::read_to_string(file).unwrap(), text);
            }
        },
    );
}

/// In place of `frame_settings_mgr_apply(manager, settings, flag)`: the
/// layer's settings go into the block (`jaxe_hle::settings`), then the
/// function applies it. Every reader of the settings reads them from the
/// block this makes current.
extern "system" fn settings_applied(manager: usize, settings: usize, flag: u32) -> u64 {
    // SAFETY: the title's settings block, 0x6F8 bytes, which it is about to
    // read whole on this thread.
    unsafe { jaxe_hle::settings::applying(settings as *mut u8) };
    // SAFETY: the function as it was, with its own arguments.
    let original: extern "system" fn(usize, usize, u32) -> u64 =
        unsafe { std::mem::transmute(SETTINGS_APPLY.load(Ordering::Acquire)) };
    original(manager, settings, flag)
}

/// In place of `frame_settings_mgr_update(manager)`, in a diagnostics
/// build: counted (`jaxe_hle::settings`). The function takes its one
/// argument in rcx and returns in al.
#[cfg(feature = "diagnostics")]
extern "system" fn settings_updated(manager: usize) -> u64 {
    // SAFETY: the title's settings manager.
    unsafe { jaxe_hle::settings::updating(manager) };
    // SAFETY: the function as it was, with its argument.
    let original: extern "system" fn(usize) -> u64 =
        unsafe { std::mem::transmute(SETTINGS_UPDATE.load(Ordering::Acquire)) };
    original(manager)
}

/// In place of `frame_settings_mgr_needs_update(manager)`, the condition
/// of the update's node: a change of the layer's settings that takes
/// effect in this run goes to the manager's set first
/// (`jaxe_hle::settings::asking`), then the condition answers with what
/// the set left pending. One argument in rcx; `al` returned.
extern "system" fn settings_asked(manager: usize) -> u64 {
    // SAFETY: the title's settings manager, at the entry of its update's
    // condition.
    unsafe { jaxe_hle::settings::asking(manager) };
    // SAFETY: the function as it was, with its argument.
    let original: extern "system" fn(usize) -> u64 =
        unsafe { std::mem::transmute(SETTINGS_ASK.load(Ordering::Acquire)) };
    original(manager)
}

/// `pass_rain_collision_render_prepare_q` as it was.
static RAIN_PREPARE: AtomicUsize = AtomicUsize::new(0);

/// In place of `pass_rain_collision_render_prepare_q(phase)`: the function
/// copies the phase's view for its depth draws, then the layer copies the
/// height range that goes with that view (`jaxe_hle::rainrange`).
extern "system" fn rain_collision_prepared(phase: usize) -> u64 {
    // SAFETY: the function as it was, with its own argument.
    let original: extern "system" fn(usize) -> u64 =
        unsafe { std::mem::transmute(RAIN_PREPARE.load(Ordering::Acquire)) };
    let result = original(phase);
    // SAFETY: the rain collision phase object, whose prepare this is.
    unsafe { jaxe_hle::rainrange::prepared(phase) };
    result
}

/// In place of `pass_rain_collision_phase_get()` at the height map build's
/// two calls: the load after each reads the copy's top or bottom.
extern "system" fn rain_height_range_read() -> usize {
    jaxe_hle::rainrange::read()
}

/// Detours the rain collision phase's prepare and retargets the height
/// map build's two reads of the phase's height range in the image at
/// `base`, if it is a build we have them for: the build then turns a
/// frame's depth into heights with the range that depth was drawn with,
/// not with what the next tick has made of it (`jaxe_hle::rainrange`).
/// Call before the title runs.
pub fn rain_height_range(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "the height map's build reads the range as the tick leaves it (heights off for a frame when it changes)";
    let Some(r) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.rain_height_range.as_ref())
    else {
        tracing::warn!("hook: none for this build (rain height range): {WITHOUT}");
        return;
    };
    for site in &r.reads {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`.
        if unsafe { std::slice::from_raw_parts((base + site.rva) as *const u8, 5) } != site.bytes {
            tracing::warn!(
                "hook: the height map build's call at title+{:#x} is not the code the table names: {WITHOUT}",
                site.rva
            );
            return;
        }
    }
    jaxe_hle::rainrange::hooked(r);
    let f = &r.prepare;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title
    // code runs yet.
    match unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            rain_collision_prepared as *const () as usize,
            &RAIN_PREPARE,
        )
    } {
        Ok(()) => tracing::debug!(
            "hook: pass_rain_collision_render_prepare_q at title+{:#x} (the height range copied with the view)",
            f.rva
        ),
        Err(e) => {
            tracing::warn!(
                "hook: pass_rain_collision_render_prepare_q at title+{:#x} not placed: {e}; {WITHOUT}",
                f.rva
            );
            return;
        }
    }
    for site in &r.reads {
        // SAFETY: a direct call of this exact image, compared above; the hook has the called
        // function's signature; no title code runs yet.
        match unsafe {
            jaxe_loader::call_site(
                base + site.rva,
                &site.bytes,
                rain_height_range_read as *const () as usize,
            )
        } {
            Ok(()) => tracing::debug!(
                "hook: the height map build's call at title+{:#x} reads the copied height range",
                site.rva
            ),
            Err(e) => panic!(
                "the height map build's call at title+{:#x} not changed after it was compared: {e}; its two reads would \
                 be of different ranges",
                site.rva
            ),
        }
    }
}

/// Detours the title's settings apply and its settings manager's update
/// in the image at `base`, if it is a build we have them for: the layer's
/// settings (the settings file and the menu, `jaxe_hle::settings`,
/// among them the frame-rate cap of `JAXE_FRAME_RATE`) reach the title
/// at its own points. Call before the title runs, after the settings are
/// loaded.
pub fn settings(blake3_hex: &str, base: usize) {
    let Some(m) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.settings.as_ref()) else {
        tracing::warn!(
            "hook: none for this build (frame_settings_mgr_apply): the title's settings are not changed"
        );
        return;
    };
    let f = &m.apply;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title
    // code runs yet.
    match unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            settings_applied as *const () as usize,
            &SETTINGS_APPLY,
        )
    } {
        Ok(()) => tracing::debug!(
            "hook: frame_settings_mgr_apply at title+{:#x} (settings)",
            f.rva
        ),
        Err(e) => {
            tracing::warn!(
                "settings: frame_settings_mgr_apply at title+{:#x} not placed: {e}; the title's settings are not changed",
                f.rva
            );
            return;
        }
    }
    let f = &m.world_init;
    WORLD_DETAIL.store(base + m.world_detail_at, Ordering::Release);
    // SAFETY: same checked image and startup order as apply above.
    if let Err(e) = unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            world_initialized as *const () as usize,
            &WORLD_INIT,
        )
    } {
        tracing::warn!("settings: world init hook unavailable: {e}; object distance may reset");
    }
    let f = &m.needs_update;
    // SAFETY: as above.
    let live = match unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            settings_asked as *const () as usize,
            &SETTINGS_ASK,
        )
    } {
        Ok(()) => {
            tracing::debug!(
                "hook: frame_settings_mgr_needs_update at title+{:#x} (settings changed while the title runs)",
                f.rva
            );
            true
        }
        Err(e) => {
            tracing::warn!(
                "settings: frame_settings_mgr_needs_update at title+{:#x} not placed: {e}; every change waits for the next start",
                f.rva
            );
            false
        }
    };
    #[cfg(feature = "diagnostics")]
    {
        let f = &m.update;
        // SAFETY: as above.
        match unsafe {
            jaxe_loader::detour(
                base + f.rva,
                f.entry,
                f.rip_relative,
                settings_updated as *const () as usize,
                &SETTINGS_UPDATE,
            )
        } {
            Ok(()) => tracing::debug!(
                "hook: frame_settings_mgr_update at title+{:#x} (counted)",
                f.rva
            ),
            Err(e) => tracing::debug!(
                "settings: frame_settings_mgr_update at title+{:#x} not placed: {e}; its calls are not counted",
                f.rva
            ),
        }
    }
    jaxe_hle::settings::hooked(m, live);
}

/// The title's camera selector as it was, the accessor of the object that
/// holds the view mode, and the mode's offset in it
/// (`jaxe_game::hooks::FirstPerson`).
static FIRST_PERSON_SELECT: AtomicUsize = AtomicUsize::new(0);
static FIRST_PERSON_STATE: AtomicUsize = AtomicUsize::new(0);
static CAMERA_LAYOUT: std::sync::OnceLock<(&'static jaxe_game::hooks::FirstPerson, usize)> =
    std::sync::OnceLock::new();

/// At the entry of the title's camera selector, on its camera thread: the
/// view mode is held at first person or given back
/// (`jaxe_hle::firstperson`).
extern "C" fn first_person_selecting() {
    // SAFETY: the title's own accessor, which takes no arguments, called on the camera thread
    // as the title calls it.
    let state = unsafe {
        std::mem::transmute::<usize, extern "C" fn() -> usize>(
            FIRST_PERSON_STATE.load(Ordering::Acquire),
        )
    }();
    if state != 0 && let Some(&(layout, base)) = CAMERA_LAYOUT.get() {
        // SAFETY: the image hash identifies the manager layout and the native
        // cycle function, which takes this manager on the camera thread.
        unsafe {
            jaxe_hle::firstperson::selecting(
                (state + layout.view_mode_at) as *mut u32,
                (state + layout.resume_first_person_at) as *mut u8,
                jaxe_hle::mousehook::gameplay_camera_in(base),
                || {
                    let distance = (state + layout.distance_at) as *mut u32;
                    let hood = (state + layout.hood_at) as *mut u8;
                    let cycle = std::mem::transmute::<usize, unsafe extern "C" fn(usize)>(
                        base + layout.cycle_distance,
                    );
                    jaxe_hle::firstperson::cycle_distance(distance, hood, || cycle(state))
                },
            )
        };
    }
}

/// In place of the camera selector, whose arguments are not known: the
/// flags and every register a caller may pass something in are kept over
/// [`first_person_selecting`] (called with its shadow space, the stack on
/// 16 bytes), then the selector as it was runs with them.
#[unsafe(naked)]
extern "C" fn first_person_select() {
    core::arch::naked_asm!(
        "pushfq",
        "push rax",
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "sub rsp, 0x88",
        "movups [rsp + 0x20], xmm0",
        "movups [rsp + 0x30], xmm1",
        "movups [rsp + 0x40], xmm2",
        "movups [rsp + 0x50], xmm3",
        "movups [rsp + 0x60], xmm4",
        "movups [rsp + 0x70], xmm5",
        "call {selecting}",
        "movups xmm0, [rsp + 0x20]",
        "movups xmm1, [rsp + 0x30]",
        "movups xmm2, [rsp + 0x40]",
        "movups xmm3, [rsp + 0x50]",
        "movups xmm4, [rsp + 0x60]",
        "movups xmm5, [rsp + 0x70]",
        "add rsp, 0x88",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "popfq",
        "jmp qword ptr [rip + {original}]",
        selecting = sym first_person_selecting,
        original = sym FIRST_PERSON_SELECT,
    )
}

static ORIG_PED_DESIRED_SCALE: AtomicUsize = AtomicUsize::new(0);
static ORIG_PED_DENSITY: AtomicUsize = AtomicUsize::new(0);
static ORIG_PED_SCENARIO_DENSITY: AtomicUsize = AtomicUsize::new(0);
static ORIG_VEHICLE_DENSITY: AtomicUsize = AtomicUsize::new(0);
static ORIG_VEHICLE_PARKED_DENSITY: AtomicUsize = AtomicUsize::new(0);
/// The multipliers the detours apply, as `f32` bits.
static CROWD_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);
static TRAFFIC_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);

/// A density getter's detour: the title's own, its return times the scale.
/// Flags kept (pushfq) and the stack 16-byte aligned at the call, as larp-amd's.
macro_rules! pop_density_hook {
    ($name:ident, $orig:ident, $scale:ident) => {
        #[unsafe(naked)]
        extern "C" fn $name() {
            core::arch::naked_asm!(
                "pushfq",
                "sub rsp, 0x20",
                "call qword ptr [rip + {orig}]",
                "vmulss xmm0, xmm0, dword ptr [rip + {scale}]",
                "add rsp, 0x20",
                "popfq",
                "ret",
                orig = sym $orig,
                scale = sym $scale,
            )
        }
    };
}
pop_density_hook!(ped_desired_scale_hook, ORIG_PED_DESIRED_SCALE, CROWD_SCALE);
pop_density_hook!(ped_density_hook, ORIG_PED_DENSITY, CROWD_SCALE);
pop_density_hook!(ped_scenario_density_hook, ORIG_PED_SCENARIO_DENSITY, CROWD_SCALE);
pop_density_hook!(vehicle_density_hook, ORIG_VEHICLE_DENSITY, TRAFFIC_SCALE);
pop_density_hook!(vehicle_parked_density_hook, ORIG_VEHICLE_PARKED_DENSITY, TRAFFIC_SCALE);

/// A density percent (`JAXE_CROWD_DENSITY` / `JAXE_TRAFFIC_DENSITY`) as a multiplier: 0..150 %, else none.
fn density(v: Option<&str>) -> Option<f32> {
    let pct: f32 = v?.trim().trim_end_matches('%').parse().ok()?;
    pct.is_finite().then(|| (pct / 100.0).clamp(0.0, 1.5))
}

#[test]
fn density_percent_parses_and_clamps() {
    assert_eq!(density(Some("50")), Some(0.5));
    assert_eq!(density(Some(" 75% ")), Some(0.75));
    assert_eq!(density(Some("400")), Some(1.5));
    assert_eq!(density(Some("x")), None);
    assert_eq!(density(None), None);
}

/// Crowd and traffic density (launcher Graphics options): detours the title's population
/// density getters only when a density other than 100 % is asked, so the default leaves the
/// title's code as it is. Ported from larp-amd 4.7 (GPL-3.0-or-later).
pub fn population(blake3_hex: &str, base: usize) {
    let crowd = density(std::env::var("JAXE_CROWD_DENSITY").ok().as_deref());
    let traffic = density(std::env::var("JAXE_TRAFFIC_DENSITY").ok().as_deref());
    let asked = |s: Option<f32>| s.is_some_and(|s| s != 1.0);
    if !asked(crowd) && !asked(traffic) {
        return;
    }
    let Some(p) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.population.as_ref()) else {
        tracing::warn!("hook: none for this build (population): crowd/traffic density do nothing");
        return;
    };
    let place = |name: &str, f: &jaxe_game::hooks::Function, hook: usize, slot: &AtomicUsize| -> bool {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`, before title code runs.
        match unsafe { jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, slot) } {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("hook: {name} at title+{:#x} not placed: {e}", f.rva);
                false
            }
        }
    };
    if let Some(c) = crowd.filter(|&c| c != 1.0) {
        CROWD_SCALE.store(c.to_bits(), Ordering::Release);
        let ok = place("ped desired scale", &p.ped_desired_scale, ped_desired_scale_hook as *const () as usize, &ORIG_PED_DESIRED_SCALE)
            && place("ped density", &p.ped_density, ped_density_hook as *const () as usize, &ORIG_PED_DENSITY)
            && place("ped scenario density", &p.ped_scenario_density, ped_scenario_density_hook as *const () as usize, &ORIG_PED_SCENARIO_DENSITY);
        tracing::info!(ok, percent = (c * 100.0).round(), "population: crowd density (JAXE_CROWD_DENSITY)");
    }
    if let Some(t) = traffic.filter(|&t| t != 1.0) {
        TRAFFIC_SCALE.store(t.to_bits(), Ordering::Release);
        let ok = place("vehicle density", &p.vehicle_density, vehicle_density_hook as *const () as usize, &ORIG_VEHICLE_DENSITY)
            && place("vehicle parked density", &p.vehicle_parked_density, vehicle_parked_density_hook as *const () as usize, &ORIG_VEHICLE_PARKED_DENSITY);
        tracing::info!(ok, percent = (t * 100.0).round(), "population: traffic density (JAXE_TRAFFIC_DENSITY)");
    }
}

/// Install the camera selector for the camera key and F10 before the title runs.
pub fn first_person(blake3_hex: &str, base: usize) {
    let Some(p) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.first_person.as_ref()) else {
        tracing::warn!(
            "hook: none for this build (camera selector): the first-person option does nothing"
        );
        return;
    };
    FIRST_PERSON_STATE.store(base + p.view_state, Ordering::Release);
    let _ = CAMERA_LAYOUT.set((p, base));
    let f = &p.select;
    // SAFETY: the table is for this exact image (its hash), mapped at `base`, and no title
    // code runs yet; the hook keeps the selector's registers and stack.
    match unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            first_person_select as *const () as usize,
            &FIRST_PERSON_SELECT,
        )
    } {
        Ok(()) => tracing::debug!(
            "hook: the camera selector at title+{:#x} (camera key or F10)",
            f.rva
        ),
        Err(e) => tracing::warn!(
            "hook: the camera selector at title+{:#x} not placed: {e}; the first-person option does nothing",
            f.rva
        ),
    }
}

/// How often a set of names had no room ([`name_sets`]).
static NAME_SETS_FULL: AtomicU64 = AtomicU64::new(0);
/// Where the title's image is, for the log line's place in it.
static NAME_SETS_BASE: AtomicUsize = AtomicUsize::new(0);

/// What the title's insert tells its caller: the set's first group, its end,
/// the name's place and whether the name is new there.
#[repr(C)]
#[derive(Debug, PartialEq)]
struct NamePlace {
    groups: usize,
    end: u32,
    at: u32,
    new: bool,
}

/// The title's insert, at its own stop over a full set: tells the caller,
/// whose code is at `caller`, what it tells of a name the set has already, so
/// that it writes none and goes on to its next.
unsafe extern "system" fn name_set_full(
    place: *mut NamePlace,
    groups: u32,
    first: usize,
    caller: usize,
) -> *mut NamePlace {
    let count = NAME_SETS_FULL.fetch_add(1, Ordering::Relaxed) + 1;
    if count.is_power_of_two() {
        let caller = caller.wrapping_sub(NAME_SETS_BASE.load(Ordering::Relaxed));
        tracing::warn!(
            count,
            "a set of names of the title's is full: the name is left out, where the title would \
             stop itself (for title+{caller:#x})"
        );
    }
    // SAFETY: the caller supplies writable output storage. Its old contents
    // need not be initialized, in particular the byte for the bool.
    unsafe {
        place.write(NamePlace {
            groups: first,
            end: groups * 16,
            at: groups * 16,
            new: false,
        })
    };
    place
}

/// `int3; mov ebx, [rcx]; imul edx, ebx, 570h; mov rdi, rbx`: the title's stop
/// over a full set, and the start of a growth that has no room to go to.
const NAME_SET_STOP: [u8; 12] = [
    0xCC, 0x8B, 0x19, 0x69, 0xD3, 0x70, 0x05, 0x00, 0x00, 0x48, 0x89, 0xDF,
];

/// Has the title leave a name out where it would stop itself over a full set
/// (`jaxe_game::hooks::Hooks::name_set_stop`), in the image at `base`.
///
/// These sets are fixed, two groups of 16 places in their owner or on the
/// stack, and take 27 names. The one function that puts names in them stops
/// at the 28th with an `int3` for the console's debugger, which ends the game.
/// Going on behind it is no way out: there the set grows over what lies after
/// it. All five callers go on to their next name if this one is not new.
///
/// Call before the title runs.
pub fn name_sets(blake3_hex: &str, base: usize) -> bool {
    let Some(stop) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.name_set_stop) else {
        tracing::debug!("hook: none for this build (sets of names)");
        return false;
    };
    NAME_SETS_BASE.store(base, Ordering::Relaxed);
    // rcx = rax, the place to fill in (rdx is the count of groups); r8 = r9, the
    // first group; r9 = the caller, behind this return and eight registers.
    let mut stub = vec![
        0x48, 0x89, 0xC1, 0x4D, 0x89, 0xC8, 0x4C, 0x8B, 0x4C, 0x24, 0x48,
    ];
    // sub rsp, 20h; mov rax, name_set_full
    stub.extend([0x48, 0x83, 0xEC, 0x20, 0x48, 0xB8]);
    stub.extend((name_set_full as *const () as usize).to_le_bytes());
    // call rax; add rsp, 20h; ret
    stub.extend([0xFF, 0xD0, 0x48, 0x83, 0xC4, 0x20, 0xC3]);
    // Behind the stub's call: on to the function's end, 15Dh after this jump.
    let tail = [0xE9, 0x5D, 0x01, 0x00, 0x00];
    // SAFETY: the table is for this exact image; the code is compared first,
    // what follows it is reached by the stop alone, the function's end needs
    // rax and the stack as they are, and no title code runs yet.
    match unsafe { jaxe_loader::call_stub_with_tail(base + stop, &NAME_SET_STOP, &stub, &tail) } {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("hook: the title keeps its own stop over a full set of names: {e}");
            false
        }
    }
}

#[cfg(test)]
mod name_set_tests {
    use super::{NAME_SET_STOP, NamePlace, name_sets};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc,
        VirtualFree,
    };

    /// From the function's own first pushes to its own end, with the stop
    /// between: the caller learns that its name is not new, and gets its
    /// registers back.
    #[test]
    fn a_name_too_many_is_left_out() {
        const START: usize = 0x2B2_2560;
        const STOP: usize = 0x2B2_258F;
        const END: usize = 0x2B2_26F6;
        // push r15, r14, r13, r12, rsi, rdi, rbp, rbx; rax = rdx; r9 = rcx + 10h;
        // edx = [rcx]; ebx = esi = edi = ebp = 0; jmp STOP
        let start = [
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x89,
            0xD0, 0x4C, 0x8D, 0x49, 0x10, 0x8B, 0x11, 0x31, 0xDB, 0x31, 0xF6, 0x31, 0xFF, 0x31,
            0xED, 0xEB, 0x10,
        ];
        assert_eq!(START + start.len() + 0x10, STOP);
        // pop rbx, rbp, rdi, rsi, r12, r13, r14, r15; ret
        let end = [
            0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5C, 0x41, 0x5D, 0x41, 0x5E, 0x41, 0x5F, 0xC3,
        ];
        let hash = jaxe_game::KNOWN_BUILDS[0].blake3;
        // SAFETY: address space of the test's own with the code above in it.
        unsafe {
            let base = VirtualAlloc(std::ptr::null(), 0x2B2_3000, MEM_RESERVE, PAGE_NOACCESS);
            assert!(!base.is_null());
            let base = base as usize;
            let page = VirtualAlloc(
                (base + 0x2B2_2000) as *const _,
                0x1000,
                MEM_COMMIT,
                PAGE_EXECUTE_READWRITE,
            );
            assert!(!page.is_null());
            for (at, code) in [
                (START, &start[..]),
                (STOP, &NAME_SET_STOP[..]),
                (END, &end[..]),
            ] {
                std::ptr::copy_nonoverlapping(code.as_ptr(), (base + at) as *mut u8, code.len());
            }
            let stop = || std::slice::from_raw_parts((base + STOP) as *const u8, 12);

            assert!(!name_sets("another build", base));
            assert_eq!(stop(), NAME_SET_STOP, "left as it was");
            assert!(name_sets(hash, base));
            let insert: extern "system" fn(*const u32, *mut NamePlace) -> usize =
                std::mem::transmute(base + START);
            let set = [2u32, 27];
            let mut out = std::mem::MaybeUninit::<NamePlace>::uninit();
            let ptr = out.as_mut_ptr();
            assert_eq!(insert(set.as_ptr(), ptr), ptr as usize);
            // The patched overflow path initialized the output in full.
            let place = out.assume_init();
            let left_out = NamePlace {
                groups: set.as_ptr() as usize + 0x10,
                end: 32,
                at: 32,
                new: false,
            };
            assert_eq!(place, left_out);
            assert_eq!(set, [2, 27], "the set is as it was");
            assert!(!name_sets(hash, base), "the code is ours by now");
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
    }
}

/// `JAXE_TURN_LIMIT=0` removes the title's per-frame camera turn clamp (ported
/// from SAS 1.4.2, GPL-3.0-or-later). Off by default since 2026.12.10: with it
/// removed players saw the world smear while driving and turning (tail lights
/// trailing), which the builds that keep the title's own clamp do not show.
pub fn camera_turn_limit(blake3_hex: &str, base: usize) {
    let Some(l) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.camera_turn_limit.as_ref())
    else {
        tracing::warn!(
            "hook: none for this build (camera turn limit): fast-turn motion vectors stay clamped"
        );
        return;
    };
    if !std::env::var_os("JAXE_TURN_LIMIT").is_some_and(|v| v == "0") {
        tracing::info!(
            "hook: camera turn-rate clamp kept (the title's own; JAXE_TURN_LIMIT=0 removes it)"
        );
        return;
    }
    // SAFETY: exact build image mapped at `base`, before title code runs; `patch` checks `l.old`.
    match unsafe { jaxe_loader::patch(base + l.rva, l.old, l.new) } {
        Ok(()) => tracing::info!(
            "hook: motion vectors follow the camera through fast turns (title+{:#x})",
            l.rva
        ),
        Err(e) => tracing::warn!(
            "hook: camera turn-rate clamp at title+{:#x} not patched: {e}",
            l.rva
        ),
    }
}

/// Mip streaming's decisions as they were, for the diagnostics counts
/// (`jaxe_gpu::texevents::mips`): add entry, eligible, lower caps,
/// records' expiry, handle release, record init, owner band (the swap-in's
/// count is taken by its replacement, `crate::mips`).
#[cfg(feature = "diagnostics")]
static MIP_COUNTS: [AtomicUsize; 7] = [const { AtomicUsize::new(0) }; 7];

/// # Safety
/// Slot `i` of [`MIP_COUNTS`] holds the function as it was, of type `F`.
#[cfg(feature = "diagnostics")]
unsafe fn mip_original<F: Copy>(i: usize) -> F {
    let at = MIP_COUNTS[i].load(Ordering::Acquire);
    // SAFETY: by the contract, a function pointer of type `F`.
    unsafe { std::mem::transmute_copy(&at) }
}

/// In place of `tex_mip_job_add_entry_q(job, texinfo, target, prio)`:
/// four register arguments, nothing read above its return address; `rax`
/// (0 added, 1 the job's pages, 2 its ring) passed back.
#[cfg(feature = "diagnostics")]
extern "system" fn mip_add_entry(job: u64, texinfo: u64, target: u64, prio: u64) -> u64 {
    use jaxe_hle::texevents::mips;
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 = unsafe { mip_original(0) };
    let queued = mips::queued(texinfo as usize);
    let outcome = original(job, texinfo, target, prio);
    mips::asked(texinfo as usize, target as u8, queued, outcome as u32);
    outcome
}

/// In place of `tex_mip_request_eligible_q(class, slot, job, target,
/// force)`: the fifth argument is on the stack and is passed on there;
/// the result is al.
#[cfg(feature = "diagnostics")]
extern "system" fn mip_eligible(class: u64, slot: u64, job: u64, target: u64, force: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64, u64, u64, u64, u64) -> u64 = unsafe { mip_original(1) };
    let result = original(class, slot, job, target, force);
    jaxe_hle::texevents::mips::eligible(
        class as u32,
        slot as u16,
        job as usize,
        target as u8,
        force as u8 != 0,
        result as u8 != 0,
    );
    result
}

/// In place of `tex_stream_budget_lower_caps(&saved, shortfall, lo, hi)`.
#[cfg(feature = "diagnostics")]
extern "system" fn mip_lower_caps(saved: u64, shortfall: u64, lo: u64, hi: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 = unsafe { mip_original(2) };
    let read = || {
        if saved == 0 {
            return 0;
        }
        // SAFETY: the title's i64 the function adds to, alive through its call.
        unsafe { (saved as *const i64).read_unaligned() }
    };
    let before = read();
    let result = original(saved, shortfall, lo, hi);
    jaxe_hle::texevents::mips::lowered(shortfall as i64, read().wrapping_sub(before));
    result
}

/// In place of `tex_stream_records_expire_q(map)`: the thread marked while
/// it runs.
#[cfg(feature = "diagnostics")]
extern "system" fn mip_expire(map: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64) -> u64 = unsafe { mip_original(3) };
    jaxe_hle::texevents::mips::expiring(true);
    let result = original(map);
    jaxe_hle::texevents::mips::expiring(false);
    result
}

/// In place of `tex_stream_handle_release(&handle)`: a live handle counted
/// before the call (which clears it).
#[cfg(feature = "diagnostics")]
extern "system" fn mip_release(handle: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64) -> u64 = unsafe { mip_original(4) };
    // SAFETY: the title's handle dword, alive through its own call.
    if handle != 0 && unsafe { (handle as *const u32).read_unaligned() } & 0x1FFF_FFFF != 0 {
        jaxe_hle::texevents::mips::released();
    }
    original(handle)
}

/// In place of `tex_stream_record_init_q`: seven arguments, the last three
/// on the stack (the sixth a float, passed on by its bits).
#[cfg(feature = "diagnostics")]
extern "system" fn mip_record_init(a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64, u64, u64, u64, u64, u64, u64) -> u64 =
        unsafe { mip_original(5) };
    jaxe_hle::texevents::mips::record_made();
    original(a, b, c, d, e, f, g)
}

/// In place of `tex_stream_owner_set_band(owner, band)`: the owner's band
/// (+13 bits 4-6) read before the call.
#[cfg(feature = "diagnostics")]
extern "system" fn mip_set_band(owner: u64, band: u64) -> u64 {
    // SAFETY: the function as it was (`mip_counts`).
    let original: extern "system" fn(u64, u64) -> u64 = unsafe { mip_original(6) };
    // SAFETY: the title's owner, alive through its own call.
    let old = if owner != 0 {
        (unsafe { (owner as *const u8).add(13).read() } >> 4) & 7
    } else {
        4
    };
    jaxe_hle::texevents::mips::band_set(old, band as u8);
    original(owner, band)
}

/// Diagnostics builds: detours mip streaming's decisions and the stream
/// records' life in the image at `base`, if it is a build we have them
/// for, for the counts that follow each mip slot and the stream memory's
/// state (`jaxe_gpu::texevents::mips`). Call before the title runs.
#[cfg(feature = "diagnostics")]
pub fn mip_counts(blake3_hex: &str, base: usize) {
    let Some(m) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.mip_counts) else {
        tracing::debug!("hook: none for this build (mip counts): mip slots are not followed");
        return;
    };
    jaxe_hle::texevents::mips::hooked(jaxe_hle::texevents::mips::Globals {
        slots: base + m.slots,
        classes: base + m.classes,
        limits: base + m.limits,
        starved: base + m.starved,
        pressure: base + m.pressure,
        reserve: base + m.reserve,
        used: base + m.used,
        budget: base + m.budget,
        step: base + m.step,
        view: base + m.view,
        scales: base + m.scales,
        mip_bias: base + m.mip_bias,
        motion: base + m.motion,
    });
    let detours: [(&str, &jaxe_game::hooks::Function, usize); 7] = [
        (
            "tex_mip_job_add_entry_q",
            &m.add_entry,
            mip_add_entry as *const () as usize,
        ),
        (
            "tex_mip_request_eligible_q",
            &m.eligible,
            mip_eligible as *const () as usize,
        ),
        (
            "tex_stream_budget_lower_caps",
            &m.lower_caps,
            mip_lower_caps as *const () as usize,
        ),
        (
            "tex_stream_records_expire_q",
            &m.expire,
            mip_expire as *const () as usize,
        ),
        (
            "tex_stream_handle_release",
            &m.release,
            mip_release as *const () as usize,
        ),
        (
            "tex_stream_record_init_q",
            &m.record_init,
            mip_record_init as *const () as usize,
        ),
        (
            "tex_stream_owner_set_band",
            &m.set_band,
            mip_set_band as *const () as usize,
        ),
    ];
    for (i, (name, f, hook)) in detours.into_iter().enumerate() {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe {
            jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, &MIP_COUNTS[i])
        } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (mip counts)", f.rva),
            Err(e) => tracing::debug!(
                "hook: {name} at title+{:#x} not placed: {e} (mip counts)",
                f.rva
            ),
        }
    }
}

/// `tex_bink_writeback_frame_planes` as it was, and where its player's
/// fields are (`jaxe_game::hooks::VideoPlanes`).
static WRITEBACK: AtomicUsize = AtomicUsize::new(0);
static VIDEO_FIELDS: [AtomicUsize; 9] = [const { AtomicUsize::new(0) }; 9];

/// In place of `tex_bink_writeback_frame_planes(player)`: the function
/// itself (it only writes cache lines back), then, as it decides, the
/// present planes of the set just decoded are told to the texture events
/// (`jaxe_gpu::texevents::video_written`) with their window-A pointers,
/// or why it did nothing. Wrapped: one argument in rcx, nothing read above
/// its return address; the other argument registers are passed on as they
/// come and `rax` is passed back.
extern "system" fn planes_written_back(player: u64, b: u64, c: u64, d: u64) -> u64 {
    use jaxe_hle::texevents::VideoSkip;
    // SAFETY: the function as it was.
    let original: extern "system" fn(u64, u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(WRITEBACK.load(Ordering::Acquire)) };
    let result = if crate::native_render::commands::shared_active() {
        // Coherent PC memory needs the publication fence and texture
        // notification below, without the console plane flush loop.
        jaxe_gpu::list::native::command_recorded(19);
        std::sync::atomic::fence(Ordering::SeqCst);
        0
    } else {
        original(player, b, c, d)
    };
    let field = |i: usize| VIDEO_FIELDS[i].load(Ordering::Relaxed);
    let [
        no_textures_at,
        state_at,
        playing,
        set_at,
        sets_at,
        set_stride,
        plane_stride,
        sets,
        planes,
    ] = std::array::from_fn(field);
    let p = player as *const u8;
    if p.is_null() {
        return result;
    }
    // SAFETY: the player the title passed, alive through its own call; the
    // offsets are the build's (`VideoPlanes`).
    let (no_textures, state) = unsafe { (p.add(no_textures_at).read(), p.add(state_at).read()) };
    if no_textures != 0 {
        jaxe_hle::texevents::video_skipped(VideoSkip::NoTextures);
        return result;
    }
    if usize::from(state) != playing {
        jaxe_hle::texevents::video_skipped(VideoSkip::NotPlaying);
        return result;
    }
    // SAFETY: as above.
    let set = unsafe { p.add(set_at).cast::<u32>().read_unaligned() };
    if set as usize >= sets {
        jaxe_hle::texevents::video_skipped(VideoSkip::SetIndex);
        return result;
    }
    let mut present = Vec::with_capacity(planes);
    for plane in 0..planes {
        // SAFETY: as above: the set's planes, 16 bytes each.
        let (buffer, allocate) = unsafe {
            let at = p.add(sets_at + set_stride * set as usize + plane_stride * plane);
            (
                at.cast::<u64>().read_unaligned(),
                at.add(8).cast::<u32>().read_unaligned(),
            )
        };
        if allocate != 0 && buffer != 0 {
            present.push((plane as u32, buffer as usize));
        }
    }
    jaxe_hle::texevents::video_written(pager_windows(), player as usize, set, &present);
    result
}

pub(crate) fn native_recycling_ready() -> bool {
    WRITEBACK.load(Ordering::Acquire) != 0 && VIEW_POOL_FREE.load(Ordering::Acquire) != 0
}

/// Detours the video player's write-back of a decoded frame's planes in
/// the image at `base`, if it is a build we have it for and the pager's
/// windows are known (`streamed_final` placed its detours: the plane
/// pointers are window-A addresses): each plane of the set just decoded
/// goes up whole into the host textures at its window-B address
/// (`jaxe_gpu::texevents`). Call after `streamed_final`, before the
/// title runs.
pub fn video_planes(blake3_hex: &str, base: usize) {
    let Some(v) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.video_planes) else {
        tracing::warn!(
            "hook: none for this build (video planes): video planes get no statement of their write-back (texture events)"
        );
        return;
    };
    if WINDOW_GLOBALS[0].load(Ordering::Relaxed) == 0 {
        tracing::warn!(
            "hook: tex_bink_writeback_frame_planes not placed: the pager's windows are not known; video \
             planes get no statement of their write-back (texture events)"
        );
        return;
    }
    let fields = [
        v.no_textures_at,
        v.state_at,
        usize::from(v.playing),
        v.set_at,
        v.sets_at,
        v.set_stride,
        v.plane_stride,
        v.sets as usize,
        v.planes as usize,
    ];
    for (slot, value) in VIDEO_FIELDS.iter().zip(fields) {
        slot.store(value, Ordering::Relaxed);
    }
    let f = &v.writeback;
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`, and no title code runs yet.
    match unsafe {
        jaxe_loader::detour(
            base + f.rva,
            f.entry,
            f.rip_relative,
            planes_written_back as *const () as usize,
            &WRITEBACK,
        )
    } {
        Ok(()) => tracing::debug!(
            "hook: tex_bink_writeback_frame_planes at title+{:#x} (texture events)",
            f.rva
        ),
        Err(e) => tracing::warn!(
            "hook: tex_bink_writeback_frame_planes at title+{:#x} not placed: {e}; video planes get no \
             statement of their write-back (texture events)",
            f.rva
        ),
    }
}

/// TEMPORARY (phone audio): `aud_speech_line_play_q` and the two speech
/// prepares as they were.
#[cfg(feature = "diagnostics")]
static LINE_PLAY: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "diagnostics")]
static PREPARE_SOUND: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "diagnostics")]
static PREPARE_WITH_DSP: AtomicUsize = AtomicUsize::new(0);

/// A title string of at most 96 bytes, or `-` for a null pointer.
#[cfg(feature = "diagnostics")]
fn title_str(at: usize) -> String {
    if at == 0 {
        return "-".into();
    }
    // SAFETY: a string the title reads in the same function.
    let bytes = (0..96)
        .map(|i| unsafe { ((at + i) as *const u8).read() })
        .take_while(|&b| b != 0);
    String::from_utf8_lossy(&bytes.collect::<Vec<_>>()).into_owned()
}

/// In place of `aud_speech_line_play_q(line, params)`: the function, and a
/// line naming the line, its volume type and route, the player index the
/// route set, the result and the speech sound and owner it made, which the
/// prepare lines name.
#[cfg(feature = "diagnostics")]
extern "system" fn speech_line_play(line: usize, params: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize) -> u64 =
        unsafe { std::mem::transmute(LINE_PLAY.load(Ordering::Acquire)) };
    // SAFETY: the title's line and its sound parameters, which the function reads.
    let ((context, other, kind), route, player) = unsafe {
        let desc = ((line + 48) as *const usize).read();
        let names = if desc == 0 {
            ("-".to_string(), "-".to_string(), u32::MAX)
        } else {
            (
                title_str((desc as *const usize).read()),
                title_str(((desc + 8) as *const usize).read()),
                ((desc + 16) as *const u32).read(),
            )
        };
        (
            names,
            ((params + 96) as *const u32).read(),
            ((params + 404) as *const u8).read(),
        )
    };
    let result = original(line, params);
    // SAFETY: as above; the sound the function stored, live unless its state is 6.
    let (sound, owner) = unsafe {
        let sound = ((line + 24) as *const usize).read();
        let live = sound != 0 && ((sound + 532) as *const u32).read() != 6;
        (
            sound,
            if live {
                ((sound + 456) as *const usize).read()
            } else {
                0
            },
        )
    };
    tracing::debug!(
        %context,
        %other,
        volume_type = kind,
        route = format_args!("{route:#010x}"),
        player,
        played = result as u8,
        sound = format_args!("{sound:#x}"),
        owner = format_args!("{owner:#x}"),
        "speech line"
    );
    result
}

/// The last result each speech owner's prepare gave, by function.
#[cfg(feature = "diagnostics")]
fn speech_prepared(which: &'static str, owner: usize, slot: usize, result: u32) {
    static LAST: std::sync::Mutex<Option<std::collections::HashMap<(&'static str, usize), u32>>> =
        std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let before = last
        .get_or_insert_with(Default::default)
        .insert((which, owner), result);
    if before != Some(result) {
        tracing::debug!(
            owner = format_args!("{owner:#x}"),
            slot = format_args!("{slot:#x}"),
            before = ?before,
            result,
            "speech {which}: result changed (0 ready, 1 pending, 2 failed)"
        );
    }
}

#[cfg(feature = "diagnostics")]
extern "system" fn speech_prepare_sound(owner: usize, slot: usize, a3: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 =
        unsafe { std::mem::transmute(PREPARE_SOUND.load(Ordering::Acquire)) };
    let result = original(owner, slot, a3);
    speech_prepared("prepare", owner, slot, result as u32);
    result
}

#[cfg(feature = "diagnostics")]
extern "system" fn speech_prepare_with_dsp(owner: usize, slot: usize, a3: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize, usize) -> u64 =
        unsafe { std::mem::transmute(PREPARE_WITH_DSP.load(Ordering::Acquire)) };
    let result = original(owner, slot, a3);
    speech_prepared("prepare with DSP presets", owner, slot, result as u32);
    result
}

/// TEMPORARY (phone audio): detours the title's speech line play and its
/// speech prepares, in a diagnostics build, to log what each line does.
/// Call before the title runs.
#[cfg(feature = "diagnostics")]
pub fn speech(blake3_hex: &str, base: usize) {
    let Some(s) = jaxe_game::hooks::hooks(blake3_hex).and_then(|h| h.speech) else {
        tracing::warn!("hook: none for this build (speech): no speech lines are logged");
        return;
    };
    let hooks: [(&str, jaxe_game::hooks::Function, usize, &AtomicUsize); 3] = [
        (
            "aud_speech_line_play_q",
            s.line_play,
            speech_line_play as *const () as usize,
            &LINE_PLAY,
        ),
        (
            "aud_speech_prepare_sound_q",
            s.prepare_sound,
            speech_prepare_sound as *const () as usize,
            &PREPARE_SOUND,
        ),
        (
            "aud_speech_prepare_with_dsp_q",
            s.prepare_with_dsp,
            speech_prepare_with_dsp as *const () as usize,
            &PREPARE_WITH_DSP,
        ),
    ];
    for (name, f, hook, original) in hooks {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { jaxe_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) }
        {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (speech lines)", f.rva),
            Err(e) => tracing::warn!(
                "hook: {name} at title+{:#x} not placed: {e} (speech lines)",
                f.rva
            ),
        }
    }
}
