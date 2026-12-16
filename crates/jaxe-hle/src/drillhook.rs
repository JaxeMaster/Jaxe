//! Whether the title is running its safe-drill minigame, read from its own input
//! mappings (build 1.0.2.1). Mouse and keyboard triggers are pressed gradually
//! while it is (`modules::gameinput::analog`).
//!
//! Ported from VODKA (<https://github.com/skuza-oss/vodka>, GPL-3.0-or-later),
//! `crates/larp-hle/src/native_actions.rs`, trigger detection only. VODKA credits
//! @Strykus for the drill-specific control hashes.
//!
//! On each of the title's input updates, under its control system's own lock, the
//! active and enabled mappings of the triggers and the left stick are read, nothing
//! is written. `INPUT_SCRIPT_LT` on LT with `INPUT_SCRIPT_RT` on RT is a scripted
//! trigger minigame; with one of [`DRILL_MARKERS`] beside them it is the drill
//! (workouts have the pair alone). Every change is logged.

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

use jaxe_loader::callhook::{self, Regs};

const KNOWN_BLAKE3: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

const INPUT_UPDATE: usize = 0x0223_2ff0;
const INPUT_UPDATE_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x48];
const LOCK_FN: usize = 0x0000_4b40;
const LOCK_FN_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57];
const UNLOCK_FN: usize = 0x04d9_dab0;
const UNLOCK_FN_PROLOGUE: [u8; 6] = [0x48, 0x8b, 0x01, 0xff, 0x49, 0x10];

const SYSTEM_LOCK: usize = 0x0ab7_7b98;
const CONTROLS_COUNT: usize = 0x0ab7_7bd4;
const SOURCES_CAP: usize = 0x0ab7_7e80;
const CONTROL_SIZE: usize = 0x160;
const CONTROL_HASH_OFFSET: u64 = 0x128;
const CONTROL_FLAGS_OFFSET: u64 = 0x158;
const CONTROL_ENABLED_BIT: u8 = 0x02;

const LEFT_X: u32 = 0x3010;
const LEFT_Y: u32 = 0x3011;
const LEFT_TRIGGER: u32 = 0x3009;
const RIGHT_TRIGGER: u32 = 0x300c;
/// joaat of `INPUT_SCRIPT_LT` and `INPUT_SCRIPT_RT`.
const HASH_SCRIPT_LT: u32 = 0x2b31_4a1e;
const HASH_SCRIPT_RT: u32 = 0x26e9_cd17;
const DRILL_MARKERS: [u32; 3] = [0x296A_FCEA, 0xB291_5FE0, 0x597C_337F];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum TriggerContext {
    #[default]
    Idle = 0,
    /// A scripted trigger minigame that is not the drill.
    Digital = 1,
    Drill = 2,
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static CONTEXT: AtomicU8 = AtomicU8::new(TriggerContext::Idle as u8);

pub(crate) fn context() -> TriggerContext {
    match CONTEXT.load(Ordering::Acquire) {
        1 => TriggerContext::Digital,
        2 => TriggerContext::Drill,
        _ => TriggerContext::Idle,
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Scan {
    script_lt: bool,
    script_rt: bool,
    marker: Option<u32>,
}

impl Scan {
    /// The marker can drop out during a squeeze: once seen, the drill lasts as long
    /// as the pair does, and through a pause.
    fn classify(self, on_foot: bool, paused: bool, previous: TriggerContext) -> TriggerContext {
        if !on_foot {
            TriggerContext::Idle
        } else if paused {
            previous
        } else if !(self.script_lt && self.script_rt) {
            TriggerContext::Idle
        } else if self.marker.is_some() || previous == TriggerContext::Drill {
            TriggerContext::Drill
        } else {
            TriggerContext::Digital
        }
    }
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

/// # Safety
/// `at` is readable for a `T`.
unsafe fn read<T: Copy>(at: u64) -> T {
    // SAFETY: the caller's promise.
    unsafe { (at as *const T).read_unaligned() }
}

/// # Safety
/// `base` is the mapped image of the known build (or memory laid out as it is), and
/// the control system is not changing under the read.
unsafe fn scan(base: u64, controls_seen: &mut Vec<(u32, u32)>) -> Scan {
    controls_seen.clear();
    let mut found = Scan::default();
    // SAFETY: the caller's promise; counts and pointers are checked before use.
    unsafe {
        let count = read::<u32>(base + CONTROLS_COUNT as u64) as usize;
        let controls = read::<u64>(base + CONTROLS_COUNT as u64 + 4);
        let groups = (read::<u32>(base + SOURCES_CAP as u64) & 0x0fff_ffff) as usize;
        let first = read::<u64>(base + SOURCES_CAP as u64 + 8);
        if count == 0
            || count >= 100_000
            || !ptr_ok(controls)
            || groups == 0
            || groups >= 4096
            || !ptr_ok(first)
        {
            return found;
        }
        for g in 0..groups {
            let block = first + (g * 0x790) as u64;
            for j in 0..16u64 {
                if read::<u8>(block + j) >= 0x80 {
                    continue;
                }
                let record = block + 0x10 + j * 0x78;
                let key = read::<u32>(record);
                // Every pad source is listed for the log; the drill is told from these four.
                if !(0x3000..=0x3013).contains(&key) {
                    continue;
                }
                let tells = matches!(key, LEFT_TRIGGER | RIGHT_TRIGGER | LEFT_X | LEFT_Y);
                for (count_at, list_at) in [(0x0c, 0x10), (0x1c, 0x20)] {
                    let n = read::<u32>(record + count_at) as usize;
                    let list = read::<u64>(record + list_at);
                    if n == 0 || n > 256 || !ptr_ok(list) {
                        continue;
                    }
                    for q in 0..n {
                        let mapping = read::<u64>(list + (q * 8) as u64);
                        if !ptr_ok(mapping) || read::<u8>(mapping + 0x41) != 1 {
                            continue;
                        }
                        let index = usize::from(read::<u16>(mapping + 0x18));
                        if index >= count {
                            continue;
                        }
                        let control = controls + (index * CONTROL_SIZE) as u64;
                        if read::<u8>(control + CONTROL_FLAGS_OFFSET) & CONTROL_ENABLED_BIT == 0 {
                            continue;
                        }
                        let hash = read::<u32>(control + CONTROL_HASH_OFFSET);
                        controls_seen.push((key, hash));
                        if !tells {
                            continue;
                        }
                        found.script_lt |= key == LEFT_TRIGGER && hash == HASH_SCRIPT_LT;
                        found.script_rt |= key == RIGHT_TRIGGER && hash == HASH_SCRIPT_RT;
                        if DRILL_MARKERS.contains(&hash) {
                            found.marker.get_or_insert(hash);
                        }
                    }
                }
            }
        }
    }
    controls_seen.sort_unstable();
    controls_seen.dedup();
    found
}

/// While a trigger minigame runs, a line each time its set of active controls
/// changes: the steps of a safe (drill, camera, hook, tension) differ in them.
fn log_controls(context: TriggerContext, seen: &[(u32, u32)]) {
    static LAST: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if context == TriggerContext::Idle {
        last.clear();
    } else if last.as_slice() != seen {
        let list: Vec<String> = seen.iter().map(|(k, h)| format!("{k:x}:{h:08x}")).collect();
        tracing::info!(?context, controls = %list.join(" "), "safe drill: active controls");
        seen.clone_into(&mut last);
    }
}

unsafe extern "C" fn input_update(_regs: *mut Regs) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let cause = crate::mousehook::menu_or_paused_cause();
        let paused = cause.is_some();
        let on_foot = match cause {
            Some("no_local_player") => false,
            Some(_) => true,
            None => crate::mousehook::vehicle_seat_with_menu(false)
                == crate::mousehook::VehicleSeat::None,
        };
        type LockFn = extern "win64" fn(usize);
        // SAFETY: both functions' bytes were compared at install; this is the title's
        // input-update thread, and the tables are read under the lock it uses for them.
        let mut seen = Vec::new();
        let found = unsafe {
            let lock: LockFn = std::mem::transmute(base + LOCK_FN);
            let unlock: LockFn = std::mem::transmute(base + UNLOCK_FN);
            lock(base + SYSTEM_LOCK);
            let found = scan(base as u64, &mut seen);
            unlock(base + SYSTEM_LOCK);
            found
        };
        let previous = context();
        let next = found.classify(on_foot, paused, previous);
        if !paused {
            log_controls(next, &seen);
        }
        if next != previous {
            CONTEXT.store(next as u8, Ordering::Release);
            tracing::info!(
                from = ?previous,
                to = ?next,
                script_lt = found.script_lt,
                script_rt = found.script_rt,
                marker = %found.marker.map_or_else(|| "none".to_owned(), |h| format!("{h:#010x}")),
                paused = cause.unwrap_or("no"),
                "safe drill: trigger context changed"
            );
        }
    });
}

/// Places the input-update hook, if mouse and keyboard hooks are wanted and the
/// image is the known build. Anything else and nothing is placed: the light-trigger
/// keys still work, only the automatic drill mode is off.
///
/// # Safety
/// `base` is the mapped title image and no title code runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if !crate::modules::gameinput::native_mouse_hooks_wanted() {
        return;
    }
    if !blake3_hex.eq_ignore_ascii_case(KNOWN_BLAKE3) {
        tracing::info!("safe drill detection off: not the known build");
        return;
    }
    let checks: [(usize, &[u8]); 3] = [
        (INPUT_UPDATE, &INPUT_UPDATE_PROLOGUE),
        (LOCK_FN, &LOCK_FN_PROLOGUE),
        (UNLOCK_FN, &UNLOCK_FN_PROLOGUE),
    ];
    for (at, want) in checks {
        // SAFETY: inside the mapped image (the caller's promise).
        let found = unsafe { std::slice::from_raw_parts((base + at) as *const u8, want.len()) };
        if found != want {
            tracing::warn!("safe drill detection off: bytes at title+{at:#x} are {found:02x?}");
            return;
        }
    }
    BASE.store(base, Ordering::Release);
    // SAFETY: the caller's promise; `hook_entry` compares the prologue again.
    match unsafe { callhook::hook_entry(base + INPUT_UPDATE, &INPUT_UPDATE_PROLOGUE, input_update) }
    {
        Ok(()) => tracing::info!("safe drill detection installed"),
        Err(e) => {
            BASE.store(0, Ordering::Release);
            tracing::warn!(error = %e, "safe drill detection off: hook not placed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TriggerContext::{Digital, Drill, Idle};
    use super::*;

    #[repr(align(8))]
    struct Aligned<T>(T);

    /// Scans a synthetic image holding one mapping per `(source, hash, enabled, active)`.
    fn scan_of(sources: &[(u32, u32, bool, bool)]) -> Scan {
        const MAP: usize = SOURCES_CAP - CONTROLS_COUNT;
        assert!(sources.len() <= 8);
        let mut headers = Box::new([0u8; MAP + 16]);
        let mut controls = Box::new(Aligned([[0u8; CONTROL_SIZE]; 8]));
        let mut mappings = Box::new(Aligned([[0u8; 0x60]; 8]));
        let mut lists = Box::new([0u64; 8]);
        let mut group = Box::new(Aligned([0xffu8; 0x790]));
        for (i, &(_, hash, enabled, active)) in sources.iter().enumerate() {
            controls.0[i][0x128..0x12c].copy_from_slice(&hash.to_le_bytes());
            if enabled {
                controls.0[i][0x158] = CONTROL_ENABLED_BIT;
            }
            mappings.0[i][0x18..0x1a].copy_from_slice(&(i as u16).to_le_bytes());
            mappings.0[i][0x41] = u8::from(active);
            lists[i] = mappings.0[i].as_ptr() as u64;
        }
        for (i, &(key, ..)) in sources.iter().enumerate() {
            group.0[i] = 1;
            let record = 0x10 + i * 0x78;
            group.0[record..record + 4].copy_from_slice(&key.to_le_bytes());
            group.0[record + 0x0c..record + 0x10].copy_from_slice(&1u32.to_le_bytes());
            group.0[record + 0x1c..record + 0x20].copy_from_slice(&0u32.to_le_bytes());
            let list = std::ptr::addr_of!(lists[i]) as u64;
            group.0[record + 0x10..record + 0x18].copy_from_slice(&list.to_le_bytes());
        }
        headers[..4].copy_from_slice(&(sources.len() as u32).to_le_bytes());
        headers[4..12].copy_from_slice(&(controls.0.as_ptr() as u64).to_le_bytes());
        headers[MAP..MAP + 4].copy_from_slice(&1u32.to_le_bytes());
        headers[MAP + 8..MAP + 16].copy_from_slice(&(group.0.as_ptr() as u64).to_le_bytes());
        let base = (headers.as_ptr() as u64).wrapping_sub(CONTROLS_COUNT as u64);
        // SAFETY: both headers and everything they point to live until the end of the call.
        unsafe { scan(base, &mut Vec::new()) }
    }

    const LT: (u32, u32, bool, bool) = (LEFT_TRIGGER, HASH_SCRIPT_LT, true, true);
    const RT: (u32, u32, bool, bool) = (RIGHT_TRIGGER, HASH_SCRIPT_RT, true, true);
    const MARKER: (u32, u32, bool, bool) = (LEFT_Y, DRILL_MARKERS[0], true, true);

    #[test]
    fn the_pair_alone_is_digital() {
        assert_eq!(scan_of(&[LT, RT]).classify(true, false, Idle), Digital);
    }

    #[test]
    fn a_marker_on_any_read_source_makes_it_the_drill() {
        for hash in DRILL_MARKERS {
            for key in [LEFT_TRIGGER, RIGHT_TRIGGER, LEFT_X, LEFT_Y] {
                let s = scan_of(&[LT, RT, (key, hash, true, true)]);
                assert_eq!(s.classify(true, false, Idle), Drill);
            }
        }
    }

    #[test]
    fn disabled_inactive_or_unread_mappings_do_not_count() {
        for extra in [
            (LEFT_Y, DRILL_MARKERS[0], false, true),
            (LEFT_Y, DRILL_MARKERS[0], true, false),
            (0x3012, DRILL_MARKERS[0], true, true),
        ] {
            assert_eq!(scan_of(&[LT, RT, extra]).classify(true, false, Idle), Digital);
        }
    }

    #[test]
    fn both_halves_are_needed_each_on_its_own_trigger() {
        assert_eq!(scan_of(&[LT, MARKER]).classify(true, false, Idle), Idle);
        assert_eq!(scan_of(&[RT, MARKER]).classify(true, false, Idle), Idle);
        let swapped = [
            (RIGHT_TRIGGER, HASH_SCRIPT_LT, true, true),
            (LEFT_TRIGGER, HASH_SCRIPT_RT, true, true),
        ];
        assert_eq!(scan_of(&swapped).classify(true, false, Idle), Idle);
    }

    #[test]
    fn the_drill_outlasts_its_marker_but_not_the_pair() {
        let paired = scan_of(&[LT, RT]);
        assert_eq!(paired.classify(true, false, Drill), Drill);
        assert_eq!(scan_of(&[LT]).classify(true, false, Drill), Idle);
    }

    #[test]
    fn a_pause_keeps_the_state_and_leaving_foot_clears_it() {
        assert_eq!(Scan::default().classify(true, true, Drill), Drill);
        assert_eq!(Scan::default().classify(false, true, Drill), Idle);
        assert_eq!(scan_of(&[LT, RT, MARKER]).classify(false, false, Drill), Idle);
    }
}
