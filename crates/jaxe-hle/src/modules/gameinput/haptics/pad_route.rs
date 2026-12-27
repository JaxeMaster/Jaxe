//! Mono Pad mixer group adapted from ReVIctory haptics (6b2dec2).
//! Install once before startup. A route lookup reads current session state,
//! so unplugging the controller never needs to modify running code.
use super::{GROUP_COUNT, GROUP_SIZE, GROUPS, IMAGE, MANAGER, speaker_enabled};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
/// The mix-group creation function (`0x14180e380`) and its first 12 bytes
/// (`push r15; push r14; push rsi; push rdi; push rbp; push rbx; sub rsp, 0x38`).
const GROUP_CREATE: usize = 0x0180_e380;
const GROUP_CREATE_PROLOGUE: [u8; 12] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38,
];
/// The effect-route lookup (`0x4de7250`) and its jump table for routes 2..14
/// (`0x674f470`, one i32 displacement per route, relative to the table).
/// Route 7 returns the `PadHaptics` index; route 6, the PS5 build's pad-speaker
/// route, falls through and returns 0, so those sounds stay in the normal mix
/// (the TV). The PS5 build creates a mono `Pad` group and sends route 6 there.
const ROUTE_LOOKUP: usize = 0x4de_7250;
const ROUTE_TABLE: usize = 0x674_f470;
const ROUTE_FIRST: usize = 2;
const ROUTE_FALLBACK: usize = 0x4de_7317;
/// The effect route the PS5 build sends to the pad speaker.
const PAD_EFFECT_ROUTE: usize = 6;
/// Where the Xbox mixer turns a route-6 voice into a route-2 (`SFX Mix`)
/// voice (`mov edi, 2` at `0x4de69cf`; the immediate starts here), and the
/// route-6 special branch in the mixer (`je 0x4de6fbc` at `0x4de6bc0`). The
/// PS5 build keeps such voices on route 6, which reaches `Pad`; leaving the
/// Xbox remap in place mixes them into `SFX Mix` (the TV) instead.
const PAD_REMAP: usize = 0x4de_69d0;
const PAD_REMAP_FROM: u32 = 2;
const PAD_BRANCH: usize = 0x4de_6bc0;
const PAD_BRANCH_EXPECTED: [u8; 6] = [0x0f, 0x84, 0xf6, 0x03, 0x00, 0x00];
/// The mono mix-bus setup the title runs right after creating `HdSt`,
/// `ScannerPos` and the other routed groups (`0x83fcd0`: index, channel count,
/// flag). A group created without it crashes the mixer when a positional
/// voice is mixed into it.
const GROUP_CHAN_SETUP: usize = 0x83f_cd0;
/// The first 21 bytes of `GROUP_CHAN_SETUP`: the stack frame and the mono
/// channel config it builds. Verified before the function is called, so a
/// different build never reaches it.
const GROUP_CHAN_SETUP_PROLOGUE: [u8; 21] = [
    0x48, 0x83, 0xec, 0x38, 0x48, 0x8d, 0x44, 0x24, 0x2c, 0xc7, 0x00, 0x38, 0x00, 0x00, 0x03, 0x89,
    0x50, 0x04, 0x48, 0x89, 0xc2,
];
/// The PS5 build's controller-speaker mix group.
const PAD_NAME: &[u8] = b"Pad\0";
/// Lower-case joaat of `Pad`, the name hash the title stores at group+0x810.
const PAD_HASH: u32 = 0x4a0c_ad48;
const SFX_MIX_ID: usize = 0xaa3_6932;
/// In a group: its creation index and its name hash (both u32; the creator
/// writes the index with a 32-bit store).
const GROUP_INDEX: usize = 0x7d4;
const GROUP_HASH: usize = 0x810;
/// In the manager: the list of groups the mixer renders each frame, its count,
/// and the "list changed" flag the title sets when it appends to it.
const ACTIVE_DIRTY: usize = 0x1558;
const ACTIVE_LIST: usize = 0x1240;
const ACTIVE_COUNT: usize = 0x12d0;

// Never append past the inline pointer array into the following count.
const ACTIVE_MAX: usize = (ACTIVE_COUNT - ACTIVE_LIST) / size_of::<usize>();
/// The image's `SizeOfImage`, for bounds checks that happen after startup.
static IMAGE_SIZE: AtomicUsize = AtomicUsize::new(0);
static CREATE_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
/// Whether effect route 6 is sent to the `Pad` group (the controller speaker).
static PAD_ROUTE_ON: AtomicBool = AtomicBool::new(false);
/// The `Pad` group's creation index, or `u32::MAX` until it exists.
static PAD_INDEX: AtomicU32 = AtomicU32::new(u32::MAX);
/// The manager the current `Pad` group belongs to.
static PAD_MANAGER: AtomicUsize = AtomicUsize::new(0);

/// A group by the index logged at its creation.
///
/// # Safety
/// The title's image is mapped at `base`.
unsafe fn group_by_index(base: usize, index: usize) -> Option<usize> {
    // SAFETY: globals of the mapped image; the manager and its groups are the
    // title's, alive while its mixer runs.
    unsafe {
        let manager = std::ptr::read_volatile((base + MANAGER) as *const usize);
        if manager == 0 {
            return None;
        }
        let count = std::ptr::read_volatile((manager + GROUP_COUNT) as *const u32) as usize;
        let groups = std::ptr::read_volatile((manager + GROUPS) as *const usize);
        (index < count && groups != 0).then(|| groups + index * GROUP_SIZE)
    }
}

/// Adds `group` to the mixer's render list so the title mixes and calls its
/// output step, which it otherwise skips when no controller-speaker output
/// device exists.
///
/// # Safety
/// The title's manager and its render list are alive on the mixer thread.
unsafe fn activate(base: usize, group: usize) -> bool {
    // SAFETY: globals and fields of the mapped title, as in `group_by_id`.
    unsafe {
        let manager = std::ptr::read_volatile((base + MANAGER) as *const usize);
        if manager == 0 {
            return false;
        }
        let count_ptr = (manager + ACTIVE_COUNT) as *mut u32;
        let count = std::ptr::read_volatile(count_ptr) as usize;
        let list = (manager + ACTIVE_LIST) as *mut usize;
        if count > ACTIVE_MAX {
            return false;
        }
        for i in 0..count {
            if std::ptr::read_volatile(list.add(i)) == group {
                return true;
            }
        }
        if count >= ACTIVE_MAX {
            tracing::warn!(
                count,
                "audio: render list is unexpectedly large, not forcing the bus"
            );
            return false;
        }
        std::ptr::write_volatile(list.add(count), group);
        std::ptr::write_volatile(count_ptr, (count + 1) as u32);
        std::ptr::write_volatile((manager + ACTIVE_DIRTY) as *mut u8, 1);
        tracing::info!(
            group = format_args!("{group:#x}"),
            count = count + 1,
            "audio: put the controller-speaker bus on the mixer's render list"
        );
        true
    }
}

/// Creates the PS5 build's mono `Pad` group and points effect route 6 at it.
/// The Xbox build never makes this group, so route-6 sounds (the controller
/// speaker's phone, radio, GPS and mini-game audio) fall back into the normal
/// mix and play on the TV.
///
/// # Safety
/// Called on the thread that owns the title's mixer manager, from the
/// group-creation hook, after the manager and its group array are live.
unsafe fn create_pad_group(base: usize, manager: usize) {
    if !PAD_ROUTE_ON.load(Ordering::Relaxed) || base == 0 || manager == 0 {
        return;
    }
    // The mono mix-bus setup is a hardcoded RVA. Verify its prologue again
    // here, on the thread that is about to call it: a different build must
    // never reach a guessed function.
    let size = IMAGE_SIZE.load(Ordering::Acquire);
    if !group_chan_setup_ok(base, size) {
        tracing::warn!(
            "audio: the mono mix-bus setup is not the expected code; not creating the pad-speaker group"
        );
        return;
    }
    // Keep the group across a re-created `PadHaptics` while it is still the
    // group we made; recreate it if the manager was rebuilt.
    if PAD_MANAGER.load(Ordering::Relaxed) == manager {
        let index = PAD_INDEX.load(Ordering::Relaxed);
        if index != u32::MAX {
            // SAFETY: as `group_by_index`; the group, if present, is live.
            if let Some(group) = unsafe { group_by_index(base, index as usize) } {
                // SAFETY: the name hash field of a live title group.
                let hash = unsafe { std::ptr::read_volatile((group + GROUP_HASH) as *const u32) };
                if hash == PAD_HASH {
                    return;
                }
            }
        }
    }
    PAD_INDEX.store(u32::MAX, Ordering::Release);
    let trampoline = CREATE_TRAMPOLINE.load(Ordering::Relaxed);
    if trampoline == 0 {
        return;
    }
    // SAFETY: the trampoline runs the displaced prologue and the rest of the
    // title's group-creation function. Mono, like the PS5 build's `Pad`.
    let group = unsafe {
        std::mem::transmute::<
            usize,
            unsafe extern "system" fn(usize, *const u8, u32, u8, u32, u32) -> usize,
        >(trampoline)(manager, PAD_NAME.as_ptr(), 1, 1, 0, 0xffff_ffff)
    };
    if group == 0 {
        return;
    }
    // SAFETY: reject a replacement manager before publishing a bus index.
    if unsafe { std::ptr::read_volatile((base + MANAGER) as *const usize) } != manager {
        return;
    }
    // SAFETY: fields of the group the title just made.
    let index = unsafe { std::ptr::read_volatile((group + GROUP_INDEX) as *const u32) };
    if unsafe { group_by_index(base, index as usize) } != Some(group)
        || unsafe { std::ptr::read_volatile((group + GROUP_HASH) as *const u32) } != PAD_HASH
    {
        return;
    }
    // SAFETY: the prologue was just verified inside the image; this is the
    // title's own mono mix-bus setup, exactly as `HdSt` and `ScannerPos` get
    // it. Without it the mixer faults when a positional voice (cop scanner,
    // radio) is mixed into the group.
    unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(u32, u32, u8)>(
            base + GROUP_CHAN_SETUP,
        )(index, 1, 1)
    };

    // SAFETY: the title's manager and render list are live on this thread.
    let active = unsafe { activate(base, group) };

    if active {
        PAD_MANAGER.store(manager, Ordering::Relaxed);
        PAD_INDEX.store(index, Ordering::Release);
    }
    tracing::info!(
        index,
        group = format_args!("{group:#x}"),
        active,
        route = PAD_EFFECT_ROUTE,
        "audio: created the pad-speaker mix group; its effect route reaches it while the speaker plays"
    );
}

/// The group-creation hook: adds the pad-speaker group once the title has
/// created `PadHaptics`.
unsafe extern "system" fn group_create(
    manager: usize,
    name: *const u8,
    channels: u32,
    flag: u8,
    arg5: u32,
    arg6: u32,
) -> usize {
    let original = CREATE_TRAMPOLINE.load(Ordering::Relaxed);
    // SAFETY: calling the displaced prologue and the rest of the title's
    // function with its own arguments.
    let group = unsafe {
        std::mem::transmute::<
            usize,
            unsafe extern "system" fn(usize, *const u8, u32, u8, u32, u32) -> usize,
        >(original)(manager, name, channels, flag, arg5, arg6)
    };
    if group != 0 && !name.is_null() {
        // SAFETY: `name` is the title's NUL-terminated group name, valid for
        // this call.
        let text = unsafe {
            let mut len = 0;
            while len < 96 && *name.add(len) != 0 {
                len += 1;
            }
            std::str::from_utf8(std::slice::from_raw_parts(name, len)).unwrap_or("")
        };
        // The title creates `PadHaptics` near the end of its group setup. Add
        // the PS5 build's `Pad` group here: the manager is live, and appending
        // it now leaves every existing group index alone.
        if text.eq_ignore_ascii_case("PadHaptics") {
            // SAFETY: the title's manager is live on this thread.
            unsafe {
                create_pad_group(IMAGE.load(Ordering::Relaxed), manager);
            }
        }
    }
    group
}
fn checked_site(size: usize, rva: usize, len: usize) -> Option<usize> {
    let end = rva.checked_add(len)?;
    (end <= size).then_some(rva)
}

/// The route-6 patch sites, after bounds and byte checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PadRoutePlan {
    entry: usize,
    remap: usize,
    branch: usize,
    lookup: usize,
}

fn read_u32(bytes: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*bytes)
}

fn read_i32(bytes: &[u8; 4]) -> i32 {
    i32::from_le_bytes(*bytes)
}

/// Verifies every hardcoded RVA that [`install`] reads or writes and
/// the bytes found there. Nothing is patched unless the whole plan matches, so
/// another title build simply keeps the Xbox routing.
fn plan_pad_route(
    size: usize,
    entry: &[u8; 4],
    remap: &[u8; 4],
    branch: &[u8; 6],
) -> Option<PadRoutePlan> {
    // `ROUTE_TABLE + 20` is the end of the route-6 entry; check the whole span
    // the patcher relies on, not only the four bytes it writes.
    checked_site(size, ROUTE_TABLE, 20)?;
    let entry_at = checked_site(size, ROUTE_TABLE + (PAD_EFFECT_ROUTE - ROUTE_FIRST) * 4, 4)?;
    let remap_at = checked_site(size, PAD_REMAP, 4)?;
    let branch_at = checked_site(size, PAD_BRANCH, PAD_BRANCH_EXPECTED.len())?;
    // The dispatch function must be inside this mapping.
    let lookup_at = checked_site(size, ROUTE_LOOKUP, 1)?;
    let expected = i32::try_from(ROUTE_FALLBACK as i64 - ROUTE_TABLE as i64).ok()?;
    if read_i32(entry) != expected
        || read_u32(remap) != PAD_REMAP_FROM
        || branch != &PAD_BRANCH_EXPECTED
    {
        return None;
    }
    Some(PadRoutePlan {
        entry: entry_at,
        remap: remap_at,
        branch: branch_at,
        lookup: lookup_at,
    })
}

/// Whether the title's mono mix-bus setup at `GROUP_CHAN_SETUP` is the code we
/// know. `base` is the mapped image and `size` its `SizeOfImage`.
fn group_chan_setup_ok(base: usize, size: usize) -> bool {
    let Some(at) = checked_site(size, GROUP_CHAN_SETUP, GROUP_CHAN_SETUP_PROLOGUE.len()) else {
        return false;
    };
    let Some(at) = base.checked_add(at) else {
        return false;
    };
    // SAFETY: `at` was checked against the image's size and is mapped.
    let found =
        unsafe { std::slice::from_raw_parts(at as *const u8, GROUP_CHAN_SETUP_PROLOGUE.len()) };
    found == GROUP_CHAN_SETUP_PROLOGUE
}

fn select(playing: bool, pad: u32, sfx: u16) -> u32 {
    if playing && pad != u32::MAX {
        pad
    } else if sfx != u16::MAX {
        u32::from(sfx)
    } else {
        0
    }
}

// The dispatch target returns a group index just like the normal mixer cases.
extern "system" fn current_bus() -> u32 {
    let base = IMAGE.load(Ordering::Acquire);
    let index = PAD_INDEX.load(Ordering::Acquire);
    // SAFETY: the lookup runs on the mixer, with its manager and buses live.
    unsafe {
        let sfx = std::ptr::read_volatile((base + SFX_MIX_ID) as *const u16);
        let valid = speaker_enabled()
            && index != u32::MAX
            && std::ptr::read_volatile((base + MANAGER) as *const usize)
                == PAD_MANAGER.load(Ordering::Relaxed)
            && group_by_index(base, index as usize).is_some_and(|group| {
                std::ptr::read_volatile((group + GROUP_HASH) as *const u32) == PAD_HASH
            });
        select(valid, index, sfx)
    }
}

/// Requires the same idle mapped image as the parent audio install.
pub(super) unsafe fn install(base: usize, size: usize) -> bool {
    if base == 0
        || base.checked_add(size).is_none()
        || !group_chan_setup_ok(base, size)
        || checked_site(size, GROUP_CREATE, GROUP_CREATE_PROLOGUE.len()).is_none()
        || checked_site(size, SFX_MIX_ID, 2).is_none()
    {
        return false;
    }
    let entry = ROUTE_TABLE + (PAD_EFFECT_ROUTE - ROUTE_FIRST) * 4;
    // SAFETY: SFX_MIX_ID bounds all earlier sites. No title threads are running.
    unsafe {
        // Require the whole instruction, including the MOV EDI opcode.
        if *((base + PAD_REMAP - 1) as *const u8) != 0xbf {
            return false;
        }
        let old_entry = std::ptr::read_unaligned((base + entry) as *const [u8; 4]);
        let old_remap = std::ptr::read_unaligned((base + PAD_REMAP) as *const [u8; 4]);
        let old_branch = std::ptr::read_unaligned((base + PAD_BRANCH) as *const [u8; 6]);
        let Some(plan) = plan_pad_route(size, &old_entry, &old_remap, &old_branch) else {
            return false;
        };
        let Ok(dest) =
            jaxe_loader::table_displacement(base + ROUTE_TABLE, current_bus as *const () as usize)
        else {
            return false;
        };
        IMAGE_SIZE.store(size, Ordering::Release);
        if jaxe_loader::detour(
            base + GROUP_CREATE,
            &GROUP_CREATE_PROLOGUE,
            &[],
            group_create as *const () as usize,
            &CREATE_TRAMPOLINE,
        )
        .is_err()
        {
            return false;
        }
        // Install the fallback before allowing any voice to use route six.
        let new_entry = dest.to_le_bytes();
        let branch = [0x90; 6];
        if jaxe_loader::patch(base + plan.entry, &old_entry, &new_entry).is_err() {
            return false;
        }
        if jaxe_loader::patch(base + plan.branch, &old_branch, &branch).is_err() {
            let _ = jaxe_loader::patch(base + plan.entry, &new_entry, &old_entry);
            return false;
        }
        if jaxe_loader::patch(
            base + plan.remap,
            &old_remap,
            &(PAD_EFFECT_ROUTE as u32).to_le_bytes(),
        )
        .is_err()
        {
            let _ = jaxe_loader::patch(base + plan.branch, &branch, &old_branch);
            let _ = jaxe_loader::patch(base + plan.entry, &new_entry, &old_entry);
            return false;
        }
    }
    PAD_ROUTE_ON.store(true, Ordering::Release);
    true
}

#[test]
fn pad_route_needs_matching_image_and_active_session() {
    let disp = ((ROUTE_FALLBACK as i64 - ROUTE_TABLE as i64) as i32).to_le_bytes();
    let remap = PAD_REMAP_FROM.to_le_bytes();
    assert!(plan_pad_route(SFX_MIX_ID, &disp, &remap, &PAD_BRANCH_EXPECTED).is_some());
    assert!(plan_pad_route(SFX_MIX_ID, &disp, &remap, &[0; 6]).is_none());
    assert!(plan_pad_route(ROUTE_TABLE, &disp, &remap, &PAD_BRANCH_EXPECTED).is_none());
    assert_eq!(select(true, 12, 4), 12);
    assert_eq!(select(false, 12, 4), 4);
    assert_eq!(select(true, u32::MAX, 4), 4);
    assert_eq!(select(false, u32::MAX, u16::MAX), 0);
}
