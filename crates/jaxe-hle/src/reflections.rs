//! Full-size reflections, build 1.0.2.1 only: the settings'
//! `full_size_reflections` row (F10: Picture, and Detail -> Reflections -> ultra
//! in the launcher).
//!
//! Ported from `sousanamain/larp` PR #46 (`full_size_reflections`, by `joeytho`,
//! GPL-3.0-or-later; teardown slot guard & upscale switch concept also from
//! `larp-more-better`).
//!
//! The title traces reflections in three layers: 0 opaque (car paint), 1
//! alpha (glass), 2 water. At global illumination quality High it traces each
//! at half the render size and upscales it; Ultra traces all three at full
//! size. On: High traces layer 0, car paint, at the full render size; glass
//! and water stay at half size.
//!
//! The presets are rows of 0x100 bytes from `+0x6b4d760`, one per quality (low,
//! medium, high, ultra). Their reflection shifts are three u32 log2 shrink
//! factors at `+0x20`, `+0x24` and `+0x28`, one per layer: the reflection setup
//! (`+0x1eea9e0`, their only reader) sizes each layer's traced buffer at the
//! render size >> its shift. Low, medium and high ship `1`, ultra `0`.
//!
//! The upscale switch (a byte at `+0x6b4df58`, 1 in the image, refreshed from
//! a tunable that defaults to its current value at `+0x15eb440`) picks one of
//! two paths for all three layers: 1 the half-to-full upscale, 0 the full-size
//! path. Only the full-size path runs layer 0's own reconstruction
//! (`+0x3596520`), which also reads the switch (`+0x4f942d0`). So the setup's
//! hook turns the switch off whenever layer 0 is full size. The half-to-full
//! path on a full-size layer 0 shows a grid of holes over cars; layer 0 at
//! full size beside layers 1 and 2 left on the upscale breaks car paint into
//! black and coloured patches. Layers 1 and 2 at half size on the full-size
//! path look as they do on the upscale (tested).
//!
//! Glass stays at half size because at full size it looks blocky, at High and
//! at Ultra alike: the full-size path smooths it less than the upscale does.
//! Running layer 0's reconstruction for glass does not help either (tested).
//!
//! A traced buffer as large as its full-size target gets no texture of its own:
//! the setup gives its slot (`+0x876e640/648/650`, `+0x876e660/668/670`) the
//! target's, 0x40 bytes on (`+0x1eece61`). The teardown (`+0x358d170`) frees
//! both slots, the same texture twice, so its hook clears a shared slot first.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering::Relaxed};

use jaxe_loader::callhook::{self, Regs};

/// The retail build these offsets are for (1.0.2.1, the BLAKE3 of the exe).
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// The global illumination presets: one row per quality, low to ultra.
const PRESETS: usize = 0x06B4_D760;
const PRESET_BYTES: usize = 0x100;
const HIGH: usize = 2;
/// In a preset: the three reflection shifts (u32).
const PRESET_SHIFTS: usize = 0x20;
/// In a preset: two u32 the pass recorder (`+0x358df90`) puts in its constants.
const PRESET_COUNTS: usize = 0x2C;
/// In a preset: four f32 (start, end) pairs the setup copies on.
const PRESET_RANGES: usize = 0x60;
/// High's shifts when on: layer 0 (car paint) full size, glass and water half.
const HIGH_SHIFTS_ON: [u32; 3] = [0, 1, 1];
/// High's row as the image has it, checked before anything changes.
const HIGH_STOCK_SHIFTS: [u32; 3] = [1, 1, 1];
const HIGH_STOCK_COUNTS: [u32; 2] = [2, 2];
const HIGH_STOCK_RANGES: [f32; 8] = [1.0, 2.0, 1.0, 1.0, 0.5, 0.75, 0.5, 0.5];

/// The title's reflection upscale switch (a byte; 1 runs the upscale).
const UPSCALE_SWITCH: usize = 0x06B4_DF58;
/// The reflection setup: push rbp ; push r15 ; push r14 ; push r13 ; push r12.
const SETUP: usize = 0x01EE_A9E0;
const SETUP_PROLOGUE: [u8; 9] = [0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
/// The setup does its work only while this byte is 1.
const SETUP_ARMED: usize = 0x0876_E10C;
/// In the setup's settings (`rcx`): the preset it sizes for (i32, clamped to 0..=3 by the title).
const SETUP_PRESET: usize = 0x58;
/// The reflection teardown: push r15 ; push r14 ; push r13.
const TEARDOWN: usize = 0x0358_D170;
const TEARDOWN_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
/// The traced slots, then (8 words on) their full-size targets.
const SLOTS: usize = 0x0876_E640;
/// The traced slots the setup can give their target's texture.
const SHARING_SLOTS: [usize; 6] = [0, 1, 2, 4, 5, 6];

/// How the patch stands ([`PLACED`]).
const PLACED_NOT_ASKED: u8 = 0;
const PLACED_YES: u8 = 1;
const PLACED_OTHER_BUILD: u8 = 2;
const PLACED_DIFFERS: u8 = 3;

/// The option as the run starts ([`set`]).
static ON: AtomicBool = AtomicBool::new(false);
/// One of the `PLACED_*`, from [`install`].
static PLACED: AtomicU8 = AtomicU8::new(PLACED_NOT_ASKED);
/// The title image, for the hooks.
static BASE: AtomicUsize = AtomicUsize::new(0);
/// Whether the setup's hook has turned the title's upscale switch off.
static UPSCALE_OFF: AtomicBool = AtomicBool::new(false);

/// The option's value as the run starts (`crate::settings`: the file);
/// `None` is its default, off. The patch is made at start only, so a change
/// in the menu is for the next start.
pub fn set(on: Option<bool>) {
    ON.store(on.unwrap_or(false), Relaxed);
}

pub fn on() -> bool {
    ON.load(Relaxed)
}

/// The option's line in the menu.
pub fn status() -> String {
    status_of(PLACED.load(Relaxed), on()).to_owned()
}

fn status_of(placed: u8, on: bool) -> &'static str {
    match (placed, on) {
        (PLACED_YES, true) => "active at global illumination quality High",
        (PLACED_YES, false) => "off from the next start",
        (PLACED_OTHER_BUILD, _) => "not for this game build (1.0.2.1 only)",
        (PLACED_DIFFERS, _) => "left out: the game's code is not as expected (see the log)",
        (_, true) => "on from the next start",
        _ => "",
    }
}

/// Makes High's reflection buffers full size and hooks the reflection setup
/// and teardown, in the image (BLAKE3 `blake3_hex`) at `base`, when the
/// option is on and the image is the retail build with every checked byte as
/// expected; else nothing. One line in the log either way.
///
/// # Safety
/// `base` is the mapped title image; no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    // SAFETY: the caller's promise.
    PLACED.store(unsafe { place(on(), blake3_hex, base) }, Relaxed);
}

/// [`install`] with the option's value given; how the patch stands after
/// (one of the `PLACED_*`). Reads nothing at `base` unless `wanted` and the
/// build is the retail one.
///
/// # Safety
/// As [`install`].
unsafe fn place(wanted: bool, blake3_hex: &str, base: usize) -> u8 {
    if !wanted {
        tracing::debug!(
            "full-size reflections: off (the full_size_reflections option or Reflections = ultra turns them on)"
        );
        return PLACED_NOT_ASKED;
    }
    if blake3_hex != RETAIL_BUILD {
        tracing::info!(
            "full-size reflections: not for this game build (1.0.2.1 only), nothing changed"
        );
        return PLACED_OTHER_BUILD;
    }
    let high = base + PRESETS + HIGH * PRESET_BYTES;
    // SAFETY: the exact retail image (its hash) at `base`: aligned reads of its `.data`.
    let (shifts, counts, ranges, switch) = unsafe {
        (
            *((high + PRESET_SHIFTS) as *const [u32; 3]),
            *((high + PRESET_COUNTS) as *const [u32; 2]),
            *((high + PRESET_RANGES) as *const [f32; 8]),
            *((base + UPSCALE_SWITCH) as *const u8),
        )
    };
    if shifts != HIGH_STOCK_SHIFTS
        || counts != HIGH_STOCK_COUNTS
        || ranges != HIGH_STOCK_RANGES
        || switch != 1
    {
        tracing::warn!(
            ?shifts,
            ?counts,
            ?ranges,
            switch,
            "full-size reflections: left out (the GI High preset or the upscale switch is not as the retail image has it)"
        );
        return PLACED_DIFFERS;
    }
    BASE.store(base, Relaxed);
    // The teardown first: should the setup's hook fail, High stays as it is, and the
    // teardown's guard alone only acts where slots are shared (Ultra).
    // SAFETY: the exact retail image, no title code runs yet; `hook_entry` checks each
    // prologue, pushes only, without a relative operand.
    let hooked = unsafe {
        callhook::hook_entry(base + TEARDOWN, &TEARDOWN_PROLOGUE, teardown_entered)
            .and_then(|()| callhook::hook_entry(base + SETUP, &SETUP_PROLOGUE, setup_entered))
    };
    if let Err(e) = hooked {
        tracing::warn!(
            "full-size reflections: left out (the reflection teardown or setup is not hooked): {e}"
        );
        return PLACED_DIFFERS;
    }
    // SAFETY: as the reads above; `.data` is writable before the title runs.
    unsafe { *((high + PRESET_SHIFTS) as *mut [u32; 3]) = HIGH_SHIFTS_ON };
    tracing::info!(
        "full-size reflections: on (global illumination High: car paint's reflections at the full render size, \
         without the title's upscale; glass and water at half size)"
    );
    PLACED_YES
}

/// Whether the upscale switch must be off for a preset's shifts: whenever
/// layer 0 is full size, see the module's notes.
fn upscale_off_for(shifts: [u32; 3]) -> bool {
    shifts[0] == 0
}

/// Entered at the reflection setup: for a preset whose layer 0 is full size,
/// turns the upscale off; for one whose layer 0 is not, after that, gives the
/// title's 1 back.
unsafe extern "C" fn setup_entered(regs: *mut Regs) {
    let base = BASE.load(Relaxed);
    // SAFETY: the exact retail image at `base` (`place`); the thunk passes its saved
    // registers; `rcx` is the setup's settings, which the setup itself reads at
    // `+0x58` once its armed byte is 1.
    unsafe {
        if *((base + SETUP_ARMED) as *const u8) != 1 {
            return;
        }
        let preset = (*(((*regs).rcx as usize + SETUP_PRESET) as *const i32)).clamp(0, 3) as usize;
        let shifts = *((base + PRESETS + preset * PRESET_BYTES + PRESET_SHIFTS) as *const [u32; 3]);
        let switch = (base + UPSCALE_SWITCH) as *mut u8;
        if upscale_off_for(shifts) {
            *switch = 0;
            if !UPSCALE_OFF.swap(true, Relaxed) {
                tracing::info!(
                    preset,
                    ?shifts,
                    "reflections: car paint's layer full size, the title's upscale turned off"
                );
            }
        } else if UPSCALE_OFF.swap(false, Relaxed) {
            *switch = 1;
            tracing::info!(
                preset,
                ?shifts,
                "reflections: car paint's layer reduced again, the title's upscale back on"
            );
        }
    }
}

/// Clears each traced slot that holds its full-size target's texture, so that
/// the teardown frees that texture once. Returns how many it cleared.
fn unshare_slots(slots: &mut [u64; 16]) -> usize {
    let mut cleared = 0;
    for i in SHARING_SLOTS {
        if slots[i] != 0 && slots[i] == slots[i + 8] {
            slots[i] = 0;
            cleared += 1;
        }
    }
    cleared
}

/// Entered at the reflection teardown: see [`unshare_slots`].
unsafe extern "C" fn teardown_entered(_regs: *mut Regs) {
    let base = BASE.load(Relaxed);
    // SAFETY: the exact retail image at `base`; the slots are 8-byte aligned `.data`
    // the teardown is about to read on this thread.
    let cleared = unshare_slots(unsafe { &mut *((base + SLOTS) as *mut [u64; 16]) });
    if cleared > 0 {
        tracing::info!(
            cleared,
            "reflections: teardown frees each full-size texture once (slots shared with it cleared)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_teardown_frees_a_shared_texture_once() {
        // Slots 0..8 traced, 8..16 their full-size targets.
        let mut slots = [0u64; 16];
        slots[0] = 0xA;
        slots[8] = 0xA; // shared: cleared
        slots[1] = 0xB;
        slots[9] = 0xC; // a texture of its own: kept
        slots[3] = 0xD;
        slots[11] = 0xD; // not a slot the setup shares: kept
        slots[6] = 0xE;
        slots[14] = 0xE; // shared: cleared
        // Slots 2/10 and 4/12 both empty: nothing to clear.
        assert_eq!(unshare_slots(&mut slots), 2);
        assert_eq!(slots[..8], [0, 0xB, 0, 0xD, 0, 0, 0, 0]);
        assert_eq!(slots[8..], [0xA, 0xC, 0, 0xD, 0, 0, 0xE, 0]);
        assert_eq!(unshare_slots(&mut slots), 0);
    }

    #[test]
    fn the_upscale_is_off_whenever_car_paint_is_full_size() {
        assert!(upscale_off_for(HIGH_SHIFTS_ON)); // High, on
        assert!(upscale_off_for([0, 0, 0])); // Ultra
        assert!(!upscale_off_for(HIGH_STOCK_SHIFTS)); // low to high as shipped
        // Only layer 0 decides: glass or water alone at full size keep the upscale.
        assert!(!upscale_off_for([1, 0, 0]));
        assert_eq!(HIGH_SHIFTS_ON[1..], [1, 1]);
    }

    #[test]
    fn nothing_is_read_when_off_or_on_another_build() {
        // A base of 0 would fault on any read: neither case may read the image.
        // SAFETY: both return before touching `base`.
        assert_eq!(unsafe { place(false, RETAIL_BUILD, 0) }, PLACED_NOT_ASKED);
        assert_eq!(
            unsafe { place(true, "another build", 0) },
            PLACED_OTHER_BUILD
        );
    }

    #[test]
    fn the_menu_line_says_how_it_stands() {
        assert_eq!(
            status_of(PLACED_YES, true),
            "active at global illumination quality High"
        );
        assert_eq!(status_of(PLACED_YES, false), "off from the next start");
        assert_eq!(status_of(PLACED_NOT_ASKED, true), "on from the next start");
        assert_eq!(status_of(PLACED_NOT_ASKED, false), "");
        assert_eq!(
            status_of(PLACED_DIFFERS, true),
            "left out: the game's code is not as expected (see the log)"
        );
        assert_eq!(
            status_of(PLACED_OTHER_BUILD, false),
            "not for this game build (1.0.2.1 only)"
        );
    }
}
