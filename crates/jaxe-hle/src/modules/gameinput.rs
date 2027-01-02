//! `gameinput.dll`: input devices from the host. Gamepads (host slots 0-3)
//! come from SDL3 when its DLL is there and starts (`sdl`: XInput's pads
//! and the DualShock 4 and DualSense too), else from XInput (`host`);
//! while none is connected, the keyboard drives one
//! stand-in gamepad (`FALLBACK_BUTTONS`). The keyboard is a device of its own
//! too. A poll thread turns host state into readings (a new one per change)
//! and runs device callbacks on connect and disconnect. `JAXE_INPUT_SCRIPT`
//! plays a script of presses on host slot 0 (`script`).
#![allow(non_snake_case)]
// Title code calls these through the objects, passing pointers the real API
// would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use super::xasync::{E_INVALIDARG, E_NOTIMPL};
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleExport, HleModule};

mod analog;
mod haptics;
pub mod mnk;
mod prompts;

pub use prompts::{auto_prompts, enable_auto_prompts};
pub mod mouse;
mod native_mouse;
pub mod padcfg;
mod playstation;
mod ps5_trigger;
mod script;
mod sdl;
#[cfg(feature = "steam-input")]
mod steam_input;
mod stats;
#[cfg(any(windows, test))]
mod touchpad;

/// Whether a PlayStation pad (DualSense, DualSense Edge, or DualShock 4) is connected over HID.
pub fn playstation_pad_present() -> bool {
    playstation::present()
}

/// Whether PlayStation capacitive touchpad world-map navigation is on
/// (ported from upstream; Jaxe has no touchpad map camera, see `crate::mapmouse`).
#[allow(dead_code)]
pub(crate) fn playstation_touchpad_map_enabled() -> bool {
    playstation::touchpad_map_enabled()
}

/// Stops rumble and releases DualSense adaptive trigger resistance on all open
/// PlayStation pads before process exit.
pub fn stop_playstation_rumble() -> bool {
    #[cfg(windows)]
    {
        playstation::stop_rumble()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Installs the DualSense adaptive-trigger, R2 vehicle notch, PS5 rumble curve,
/// dynamic light bar, and USB PadHaptics audio hooks (ported from upstream), and
/// registers a console control handler so Ctrl+C / console close releases
/// active triggers cleanly.
pub fn install_dualsense_triggers() {
    #[cfg(windows)]
    {
        playstation::install_hook();
        haptics::install();
        install_console_ctrl_handler();
    }
}

/// Updates the DualSense light bar colour live (`None` or `"dynamic"`
/// returns control to the title's live light bar).
#[allow(dead_code)]
pub fn set_dualsense_lightbar(spec: Option<&str>) {
    playstation::set_live_lightbar(spec);
}

/// Toggles USB PadHaptics live when the mixer hook is active. Returns
/// `false` if haptics was disabled at startup and requires a restart.
#[allow(dead_code)]
pub fn set_dualsense_haptics(mode: &str) -> bool {
    #[cfg(windows)]
    {
        haptics::set_live_mode(mode)
    }
    #[cfg(not(windows))]
    {
        let _ = mode;
        false
    }
}

/// Whether the PadHaptics mixer hook is installed for live toggling.
#[allow(dead_code)]
pub fn dualsense_haptics_live() -> bool {
    #[cfg(windows)]
    {
        haptics::is_hooked()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Updates the USB PadHaptics actuator gain live in dB.
#[allow(dead_code)]
pub fn set_dualsense_haptics_gain_db(db: f32) {
    haptics::set_gain_db(db);
}

/// Updates the DualSense adaptive trigger effect intensity live
/// (`"strong"`, `"medium"`, `"weak"`, or `"off"`).
#[allow(dead_code)]
pub fn set_dualsense_trigger_intensity(spec: &str) {
    playstation::set_live_trigger_intensity(spec);
}

/// The F10 menu's "DualSense (PS5) effects" line (`crate::settings`): off releases the adaptive triggers (and with
/// them the R2 notch) and stops the haptics at once; on gives them back as the start set them. The plain rumble
/// stays either way. Nothing to do where the launcher started without them (its "DualSense (PS5)" Off).
static DUALSENSE_EFFECTS_OFF: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn set_dualsense_effects(on: bool) {
    let was_off = DUALSENSE_EFFECTS_OFF.swap(!on, Ordering::Relaxed);
    if on {
        playstation::clear_live_trigger_intensity();
    } else {
        playstation::set_live_trigger_intensity("off");
    }
    #[cfg(windows)]
    if haptics::is_hooked() && was_off == on {
        haptics::set_live_mode(if on { "auto" } else { "0" });
    }
    tracing::info!(on, "DualSense effects (F10)");
}

/// The line under the F10 menu's DualSense row.
pub fn dualsense_status() -> String {
    if !playstation::hooks_enabled() {
        jaxe_core::i18n::text("status.dualsense_not_loaded").to_owned()
    } else if DUALSENSE_EFFECTS_OFF.load(Ordering::Relaxed) {
        jaxe_core::i18n::text("status.dualsense_off").to_owned()
    } else if playstation_pad_present() {
        jaxe_core::i18n::text("status.dualsense_on").to_owned()
    } else {
        jaxe_core::i18n::text("status.dualsense_no_pad").to_owned()
    }
}

/// Releases DualSense adaptive triggers (`0x05`), stops rumble motors on all
/// connected PlayStation and XInput pads, and stops USB PadHaptics streaming.
/// Safe to call from any exit path.
pub fn shutdown() {
    #[cfg(windows)]
    {
        haptics::stop();
        playstation::stop_rumble();
        host::stop_xinput_rumble();
    }
}

#[cfg(windows)]
fn install_console_ctrl_handler() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }
    unsafe extern "system" fn on_ctrl(ctrl_type: u32) -> i32 {
        // CTRL_C_EVENT (0), CTRL_BREAK_EVENT (1), CTRL_CLOSE_EVENT (2).
        if ctrl_type <= 2 {
            shutdown();
        }
        0 // FALSE: continue to default handler after pads are released.
    }
    INSTALLED.call_once(|| {
        // SAFETY: valid process-lifetime console control handler.
        unsafe {
            SetConsoleCtrlHandler(Some(on_ctrl), 1);
        }
    });
}

pub use mnk::{printed_letters, prompt_keys, prompt_keys_driving, prompt_style};

/// The key a window message is about.
fn message_key(vk: u8, lparam: isize) -> KeyState {
    let scan = ((lparam >> 16) & 0xff) as u32;
    let extended = lparam & (1 << 24) != 0;
    KeyState {
        scan_code: if extended { 0xe000 | scan } else { scan },
        virtual_key: match vk {
            0x10 => if scan == 0x36 { 0xa1 } else { 0xa0 },
            0x11 => 0xa2 + u8::from(extended),
            0x12 => 0xa4 + u8::from(extended),
            _ => vk,
        },
        ..Default::default()
    }
}

/// Whether the player bound the key of a window message: it then has no function of ours.
pub(super) fn key_is_bound(vk: u8, lparam: isize) -> bool {
    native_mouse::is_bound(&mnk::current(), &message_key(vk, lparam))
}

pub(super) fn camera_key_down(vk: u8, lparam: isize) {
    if lparam & (1 << 30) != 0 || !(mnk::enabled() || native_mouse_enabled()) {
        return;
    }
    let key = message_key(vk, lparam);
    if native_mouse::camera_key_held(&[key]) {
        crate::firstperson::camera_press();
    }
}

pub use native_mouse::{
    MapDragStep, adjust_mouse_sensitivity, apply_effective_capture, cached_radial_wheel_active,
    has_pending_menu_hover, is_map_dragging, is_ui_map_button_held, map_drag_invert,
    map_drag_sensitivity, map_mouse_cursor_active, menu_mouse_enabled, mouse_captured,
    mouse_invert_y, mouse_sensitivity, native_mouse_enabled, native_mouse_hooks_wanted,
    on_client_lbutton_down, on_lbutton_up, on_mbutton_up, on_mouse_wheel, on_raw_input,
    on_rbutton_up, on_ui_mbutton_down, on_ui_mouse_move, on_ui_mouse_wheel, on_ui_rbutton_down,
    on_ui_xbutton_down, on_ui_xbutton_up, on_window_unfocused, refresh_cursor_clip,
    refresh_ui_cursor, register_raw_mouse, right_stick_mouse_active, set_map_mouse_cursor_active,
    take_map_cursor_if_moved, take_map_drag_step, take_map_zoom_wheel_delta,
    pending_mouse_delta, take_menu_hover_cursor_if_moved, take_mouse_delta_for_block, toggle_user_mouse_capture,
    ui_cursor_norm,
};
pub(crate) use native_mouse::{map_reticle_active, on_foot_held, set_map_reticle_active};
#[cfg(test)]
pub(crate) use native_mouse::{test_driver_motion, test_map_confirm, user_wants_capture_for_tests};

pub fn monotonic_us() -> u64 {
    now()
}

/// The documented errors.
pub const DEVICE_DISCONNECTED: HRESULT = 0x838A_0001_u32 as i32;
pub const DEVICE_NOT_FOUND: HRESULT = 0x838A_0002_u32 as i32;
pub const READING_NOT_FOUND: HRESULT = 0x838A_0003_u32 as i32;
pub const REFERENCE_TOO_OLD: HRESULT = 0x838A_0004_u32 as i32;
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;

/// Input kinds (bits) our devices have.
const KEYBOARD_KIND: u32 = 0x10;
const GAMEPAD_KIND: u32 = 0x4_0000;
/// Device status of a connected device: connected, input enabled.
const STATUS_CONNECTED: u32 = 0x3;
const ASYNC_ENUMERATION: u32 = 1;

/// Gamepad buttons; the title maps each bit to one of its pad buttons.
const MENU: u32 = 0x1;
const VIEW: u32 = 0x2;
const A: u32 = 0x4;
const B: u32 = 0x8;
const X: u32 = 0x10;
const Y: u32 = 0x20;
const UP: u32 = 0x40;
const DOWN: u32 = 0x80;
const LEFT: u32 = 0x100;
const RIGHT: u32 = 0x200;
const LEFT_SHOULDER: u32 = 0x400;
const RIGHT_SHOULDER: u32 = 0x800;
const LEFT_STICK: u32 = 0x1000;
const RIGHT_STICK: u32 = 0x2000;

/// Keep the device IDs. The joined host pads use device zero, followed
/// by the reserved host slots, the keyboard's stand-in pad and the keyboard.
const PADS: usize = 4;
const FALLBACK: usize = PADS;
const KEYBOARD: usize = PADS + 1;
const DEVICES: usize = PADS + 2;

/// Readings kept per device for next/previous lookups.
const HISTORY: usize = 32;
const POLL: Duration = Duration::from_millis(8);

/// The keyboard's stand-in gamepad (virtual key, button); README lists it.
/// Sticks: W/A/S/D left, I/J/K/L right; triggers Z and C.
const FALLBACK_BUTTONS: [(u8, u32); 14] = [
    (0x1B, MENU), // Esc
    (0x09, VIEW), // Tab
    (0x0D, A),    // Enter
    (0x08, B),    // Backspace
    (b'X', X),
    (b'Y', Y),
    (0x26, UP), // arrows
    (0x28, DOWN),
    (0x25, LEFT),
    (0x27, RIGHT),
    (b'Q', LEFT_SHOULDER),
    (b'E', RIGHT_SHOULDER),
    (b'F', LEFT_STICK),
    (b'H', RIGHT_STICK),
];

/// A gamepad reading: triggers 0 to 1, sticks -1 to 1 (up positive).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct PadState {
    buttons: u32,
    left_trigger: f32,
    right_trigger: f32,
    left_x: f32,
    left_y: f32,
    right_x: f32,
    right_y: f32,
}

impl PadState {
    /// Whether anything on the pad is pressed or held off its rest.
    fn pressed(&self) -> bool {
        self.buttons != 0
            || [
                self.left_trigger,
                self.right_trigger,
                self.left_x,
                self.left_y,
                self.right_x,
                self.right_y,
            ]
            .iter()
            .any(|v| v.abs() > 0.25)
    }
}

/// A pad of the host's (not the script, not the keyboard) has pressed
/// something since the start.
static HOST_PAD_USED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Per host slot: the times the host's state for it changed (its packet
/// number), since the last report.
static HOST_PACKETS: [AtomicU64; PADS] = [const { AtomicU64::new(0) }; PADS];
/// Per host slot: by how much its packet number rose, since the last
/// report (above [`HOST_PACKETS`]: the host's state changed more than once
/// between two polls).
static HOST_PACKET_STEPS: [AtomicU64; PADS] = [const { AtomicU64::new(0) }; PADS];

/// What a read of a host slot with a pad feeds besides its state, for
/// either host source: the counts of its packet number ([`HOST_PACKETS`],
/// [`HOST_PACKET_STEPS`]), a debug line per press and release, and
/// [`HOST_PAD_USED`].
#[derive(Default)]
struct Packets {
    /// The packet number last seen per slot.
    packet: [Option<u32>; PADS],
    /// Per slot, what was down when last read: XInput's button bits, and
    /// above them the two triggers past half way.
    down: [u32; PADS],
}

impl Packets {
    /// A read of `slot`: its packet number (a count of the host state's
    /// changes), what is down (in [`Packets::down`]'s layout), its state.
    fn read(&mut self, slot: usize, packet: u32, down: u32, pad: &PadState) {
        let steps = self.packet[slot].map_or(0, |before| packet.wrapping_sub(before));
        if self.packet[slot] != Some(packet) {
            self.packet[slot] = Some(packet);
            HOST_PACKETS[slot].fetch_add(1, Ordering::Relaxed);
            HOST_PACKET_STEPS[slot].fetch_add(u64::from(steps), Ordering::Relaxed);
        }
        // A line per press and release, with the log's own time: beside
        // the kernel's time for the same event (`evtest` on the pad) it
        // gives the delay below this read.
        if down != self.down[slot] {
            tracing::debug!(
                "input edge: host slot {slot} buttons {:#06x} -> {:#06x}, triggers down (left, right) {:?} -> {:?}, \
                 packet number up {steps}",
                self.down[slot] & 0xffff,
                down & 0xffff,
                (self.down[slot] >> 16 & 1, self.down[slot] >> 17 & 1),
                (down >> 16 & 1, down >> 17 & 1),
            );
            self.down[slot] = down;
        }
        if !HOST_PAD_USED.load(Ordering::Relaxed) && pad.pressed() {
            HOST_PAD_USED.store(true, Ordering::Relaxed);
            tracing::debug!(
                slot,
                "input: a host pad is in use, the keyboard no longer presses the pads"
            );
        }
    }

    /// `slot` was found empty: the next pad there starts a count of its own.
    fn gone(&mut self, slot: usize) {
        self.packet[slot] = None;
    }
}

/// One key held down: scan code (0xE0xx when extended), character, key.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct KeyState {
    scan_code: u32,
    code_point: u32,
    virtual_key: u8,
    dead_key: bool,
}

const _: () = assert!(size_of::<KeyState>() == 12 && size_of::<PadState>() == 28);

/// The host's input.
trait Source: Send {
    fn playstation(&self, slot: usize) -> bool;
    /// The pad in host slot `slot`, `None` when the slot is empty.
    fn pad(&mut self, slot: usize) -> Option<PadState>;
    /// Keys held down; none while the title's window lacks focus.
    fn keys(&mut self) -> Vec<KeyState>;
    /// What sets a pad's motor speeds on the host (slot; low frequency,
    /// left; high frequency, right). Apart from the source: the host's call
    /// can block, and must not hold up the readings.
    fn rumbler(&self) -> Rumbler;
}

type Rumbler = Box<dyn FnMut(usize, u16, u16, [u16; 2]) + Send>;

fn fallback(keys: &[KeyState]) -> PadState {
    if mouse::mnk_enabled() {
        return mouse::mnk_pad(keys);
    }
    let on = |vk: u8| {
        if keys.iter().any(|k| k.virtual_key == vk) {
            1.0
        } else {
            0.0
        }
    };
    PadState {
        buttons: FALLBACK_BUTTONS
            .iter()
            .filter(|(vk, _)| on(*vk) != 0.0)
            .fold(0, |all, (_, bit)| all | bit),
        left_trigger: on(b'Z'),
        right_trigger: on(b'C'),
        left_x: on(b'D') - on(b'A'),
        left_y: on(b'W') - on(b'S'),
        right_x: on(b'L') - on(b'J'),
        right_y: on(b'I') - on(b'K'),
    }
}

/// The host's pads as one, in the first slot: every button held on any, each trigger its furthest press, each stick
/// the one pushed furthest (how the title itself joins one player's devices). Nothing connected: none.
fn joined(pads: [Option<PadState>; PADS]) -> [Option<PadState>; PADS] {
    // Keep the title's device even when only a later host slot survives.
    let mut pads = pads.into_iter().flatten();
    let Some(mut all) = pads.next() else {
        return [None; PADS];
    };
    let reach = |x: f32, y: f32| x * x + y * y;
    for pad in pads {
        all.buttons |= pad.buttons;
        all.left_trigger = all.left_trigger.max(pad.left_trigger);
        all.right_trigger = all.right_trigger.max(pad.right_trigger);
        if reach(pad.left_x, pad.left_y) > reach(all.left_x, all.left_y) {
            (all.left_x, all.left_y) = (pad.left_x, pad.left_y);
        }
        if reach(pad.right_x, pad.right_y) > reach(all.right_x, all.right_y) {
            (all.right_x, all.right_y) = (pad.right_x, pad.right_y);
        }
    }
    let mut out = [None; PADS];
    out[0] = Some(all);
    out
}

#[cfg(test)]
mod joined_tests {
    use super::*;

    #[test]
    fn reconnect_announces_the_physical_pad_after_retiring_the_stand_in() {
        extern "system" fn observe(
            _: u64,
            _: *mut c_void,
            _: *const Device,
            _: u64,
            _: u32,
            _: u32,
        ) {
        }
        let devices = std::array::from_fn(Device::new);
        let mut state = State {
            confirm_down: false,
            slots: Default::default(),
            callbacks: vec![Registration {
                token: 1,
                device: 0,
                kind: GAMEPAD_KIND,
                status: STATUS_CONNECTED,
                context: 0,
                callback: observe,
            }],
            pending: Vec::new(),
            running: Vec::new(),
        };
        let mut changes = |pads| {
            state
                .poll(&devices, joined(pads), Vec::new(), Default::default())
                .into_iter()
                .map(|e| (e.device, e.current))
                .collect::<Vec<_>>()
        };
        let pad = Some(PadState::default());
        assert_eq!(changes([pad, None, None, None]), [(0, STATUS_CONNECTED)]);
        assert_eq!(
            changes([None; PADS]),
            [(0, 0), (FALLBACK, STATUS_CONNECTED)]
        );
        assert_eq!(
            changes([None, None, pad, None]),
            [(FALLBACK, 0), (0, STATUS_CONNECTED)]
        );
        assert!(changes([pad, None, pad, None]).is_empty());
        assert!(changes([None, None, pad, None]).is_empty());
    }

    #[test]
    fn removing_an_idle_pad_keeps_the_driving_pad_in_the_first_slot() {
        let driving = PadState {
            left_x: -0.75,
            right_x: 0.5,
            right_trigger: 0.875,
            ..Default::default()
        };
        let mut pads = [None; PADS];
        pads[0] = Some(PadState::default());
        pads[2] = Some(driving);
        let expected = [Some(driving), None, None, None];
        assert_eq!(joined(pads), expected);
        pads[0] = None;
        assert_eq!(joined(pads), expected);
        pads[2] = None;
        assert_eq!(joined(pads), [None; PADS]);
        pads[3] = Some(driving);
        assert_eq!(joined(pads), expected);
    }

    #[test]
    fn a_single_pad_in_a_later_slot_keeps_even_small_movements() {
        let pad = PadState {
            left_y: 0.1,
            left_trigger: 0.05,
            ..Default::default()
        };
        assert_eq!(
            joined([None, Some(pad), None, None]),
            [Some(pad), None, None, None]
        );
    }

    #[test]
    fn vibration_follows_the_first_connected_slot_and_stops_the_old_one() {
        static SENT: Mutex<Vec<(usize, u16, u16, [u16; 2])>> = Mutex::new(Vec::new());
        struct Host;
        impl Source for Host {
            fn playstation(&self, _: usize) -> bool {
                false
            }
            fn pad(&mut self, _: usize) -> Option<PadState> {
                None
            }
            fn keys(&mut self) -> Vec<KeyState> {
                Vec::new()
            }
            fn rumbler(&self) -> Rumbler {
                Box::new(|slot, low, high, triggers| {
                    lock(&SENT).push((slot, low, high, triggers))
                })
            }
        }
        let hub = Hub::new(Box::new(Host));
        let pad = Some(PadState::default());
        hub.route_rumble(&[None, None, pad, None]);
        let old = hub.active_motors().unwrap();
        old.store(packed(1, 2, [10, 20]), Ordering::Relaxed);
        hub.rumble();
        hub.route_rumble(&[pad, None, pad, None]);
        // Simulate an in-flight write that arrives after the automatic stop.
        old.store(packed(0, 3, [30, 40]), Ordering::Relaxed);
        hub.active_motors()
            .unwrap()
            .store(packed(0, 4, [0; 2]), Ordering::Relaxed);
        hub.rumble();
        hub.route_rumble(&[None; PADS]);
        assert!(hub.active_motors().is_none());
        hub.rumble();
        assert_eq!(
            *lock(&SENT),
            [
                (2, 1, 2, [10, 20]),
                (0, 0, 4, [0; 2]),
                (2, 0, 0, [0; 2]),
                (0, 0, 0, [0; 2]),
            ]
        );
    }
}

/// A pad with the keyboard's stand-in state on top: its buttons added, and
/// a trigger or stick the keys drive taking the keys' value while held.
fn with_keys(pad: PadState, keys: &PadState) -> PadState {
    let or = |pad: f32, key: f32| if key != 0.0 { key } else { pad };
    PadState {
        buttons: pad.buttons | keys.buttons,
        left_trigger: or(pad.left_trigger, keys.left_trigger),
        right_trigger: or(pad.right_trigger, keys.right_trigger),
        left_x: or(pad.left_x, keys.left_x),
        left_y: or(pad.left_y, keys.left_y),
        right_x: or(pad.right_x, keys.right_x),
        right_y: or(pad.right_y, keys.right_y),
    }
}

/// F1 cycles the performance panels. With Ctrl held, it marks the frame in the run log
/// and any active bench CSV. `JAXE_PERF_KEY` selects a different key. By default F9
/// and F3 pass through to the title and mods. Shift+2 copies the frame to the clipboard.
fn perf_key(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    static PERF_VK: std::sync::LazyLock<u8> =
        std::sync::LazyLock::new(|| perf_vk(std::env::var("JAXE_PERF_KEY").ok().as_deref()));
    let key = *PERF_VK;
    const TWO: u8 = b'2';
    static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static TWO_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static SWALLOW_TWO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // Check generic, left and right Ctrl only on a shortcut press.
    let ctrl = || {
        keys.iter()
            .any(|k| matches!(k.virtual_key, 0x11 | 0xA2 | 0xA3))
    };
    let held = keys.iter().any(|k| k.virtual_key == key);
    if HELD.swap(held, Ordering::Relaxed) != held && held {
        if ctrl() {
            jaxe_gpu::perflog::mark();
        } else {
            jaxe_gpu::overlay::perf::toggle();
        }
    }
    let shift = keys
        .iter()
        .any(|k| matches!(k.virtual_key, 0x10 | 0xA0 | 0xA1));
    let two = keys.iter().any(|k| k.virtual_key == TWO);
    let was_two = TWO_HELD.swap(two, Ordering::Relaxed);
    if !two {
        SWALLOW_TWO.store(false, Ordering::Relaxed);
    } else if shift && !was_two && !ctrl() && !mnk::capturing_rebind() {
        jaxe_gpu::screenshot::request();
        SWALLOW_TWO.store(true, Ordering::Relaxed);
    }
    let swallow_two = SWALLOW_TWO.load(Ordering::Relaxed);
    keys.retain(|k| k.virtual_key != key && !(swallow_two && k.virtual_key == TWO));
    keys
}

/// The performance panel's key: F1 unless `JAXE_PERF_KEY` names another key.
fn perf_vk(name: Option<&str>) -> u8 {
    const F1: u8 = 0x70;
    name.and_then(mouse::parse_vk).unwrap_or(F1)
}

#[cfg(test)]
#[test]
fn ctrl_shift_two_passes_through_and_only_shift_two_requests_a_copy() {
    // Isolate the key edges and the pending capture from other input tests.
    const CHILD: &str = "JAXE_TEST_SCREENSHOT_KEYS";
    if std::env::var_os(CHILD).is_some() {
        jaxe_core::logging::init();
        let key = |virtual_key| KeyState {
            virtual_key,
            ..KeyState::default()
        };
        let two = key(b'2');
        for (ctrl, shift) in [(0x11, 0x10), (0xa2, 0xa0), (0xa3, 0xa1)] {
            let chord = [key(ctrl), key(shift), two];
            assert_eq!(perf_key(chord.to_vec()), chord);
            // Releasing Ctrl with 2 still down isn't a new press.
            assert_eq!(perf_key(chord[1..].to_vec()), chord[1..]);
            perf_key(Vec::new());
        }
        let shift = key(0xa0);
        assert_eq!(perf_key(vec![shift, two]), [shift]);
        assert_eq!(perf_key(vec![shift, two]), [shift]);
        jaxe_core::logging::flush();
        return;
    }
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--nocapture",
            "--exact",
            "modules::gameinput::ctrl_shift_two_passes_through_and_only_shift_two_requests_a_copy",
        ])
        .env(CHILD, "1")
        .env_remove("JAXE_PERF_KEY")
        .env("JAXE_LOG", "info")
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&child.stderr);
    assert!(child.status.success(), "{log}");
    assert_eq!(
        log.matches("screenshot: asked (Shift+2)").count(),
        1,
        "{log}"
    );
}

#[cfg(test)]
#[test]
fn ctrl_perf_key_logs_one_frame_snapshot_per_press_without_a_bench() {
    // Isolate both the keyboard edge state and the process-wide logger.
    const CHILD: &str = "JAXE_TEST_MARK_CHILD";
    if std::env::var_os(CHILD).is_some() {
        jaxe_core::logging::init();
        use jaxe_gpu::overlay::perf;
        let (key, free) = if std::env::var(CHILD).unwrap() == "default" {
            (0x70, 0x78)
        } else {
            (0x78, 0x70)
        };
        let panel = perf::state();
        let other = [free, 0x72].map(|virtual_key| KeyState {
            virtual_key,
            ..KeyState::default()
        });
        let (_, passed) = held_at_menu(menu_input([None; PADS], perf_key(other.to_vec())));
        assert_eq!(passed, other);
        assert_eq!(perf::state(), panel);
        let press = |modifier| {
            let keys = [modifier, key, b'W'].map(|virtual_key| KeyState {
                virtual_key,
                ..KeyState::default()
            });
            assert_eq!(perf_key(keys.to_vec()), [keys[0], keys[2]]);
        };
        press(0xa2);
        press(0xa2);
        perf_key(Vec::new());
        tracing::warn!("example warning between marks");
        jaxe_gpu::perflog::set_category(2);
        press(0xa3);
        assert_eq!(jaxe_gpu::overlay::perf::state(), panel);
        perf_key(Vec::new());
        for mode in [perf::FULL, perf::COMPACT, perf::STRIP, perf::FPS_ONLY, 0] {
            press(b'A');
            press(b'A');
            assert_eq!(perf::state(), mode);
            perf_key(Vec::new());
        }
        jaxe_core::logging::flush();
        return;
    }
    for case in ["default", "override"] {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.env_remove("JAXE_PERF_KEY");
        if case == "override" {
            cmd.env("JAXE_PERF_KEY", "F9");
        }
        let child = cmd
            .args([
                "--nocapture",
                "--exact",
                "modules::gameinput::ctrl_perf_key_logs_one_frame_snapshot_per_press_without_a_bench",
            ])
            .env(CHILD, case)
            .env_remove("JAXE_PERF_OVERLAY")
            .env("JAXE_LOG", "info")
            .env("NO_COLOR", "1")
            .env_remove("JAXE_PERF_LOG")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&child.stderr);
        assert!(child.status.success(), "{case}: {stderr}");
        let marks: Vec<_> = stderr
            .lines()
            .filter(|line| line.contains("perf log: mark"))
            .collect();
        assert_eq!(marks.len(), 2, "{stderr}");
        for (i, line) in marks.iter().enumerate() {
            assert!(line.contains(&format!("mark={} frame=0", i + 1)), "{line}");
            assert!(
                line.contains("pipelines_pending=0 dropped_since_reset=0 shader_misses=0"),
                "{line}"
            );
            assert!(line.contains(&format!("errors=0 warnings={i}")), "{line}");
            let category = ["general", "audio"][i];
            assert!(line.contains(&format!("category={category}")), "{line}");
        }
    }
}

/// Diagnostics: F7 captures the next frame with its targets
/// (`jaxe_gpu::capture::key`); F8, while the pass recorder is on
/// (`jaxe_gpu::passrec`), starts or stops its continuous recording. The
/// title is not given a key taken here.
#[cfg(feature = "diagnostics")]
fn record_keys(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    const KEYS: [u8; 2] = [0x76, 0x77];
    static HELD: [std::sync::atomic::AtomicBool; 2] =
        [const { std::sync::atomic::AtomicBool::new(false) }; 2];
    let taken = [true, jaxe_gpu::passrec::on()];
    for (i, key) in KEYS.into_iter().enumerate() {
        if !taken[i] {
            continue;
        }
        let held = keys.iter().any(|k| k.virtual_key == key);
        if HELD[i].swap(held, Ordering::Relaxed) != held && held {
            if i == 0 {
                jaxe_gpu::capture::key();
            } else {
                jaxe_gpu::passrec::key();
            }
        }
    }
    keys.retain(|k| {
        !KEYS
            .iter()
            .zip(taken)
            .any(|(&key, taken)| taken && k.virtual_key == key)
    });
    keys
}

/// Alt+Enter switches the window ([`jaxe_gpu::alt_enter`]) and presses nothing: an Enter pressed
/// with Alt down stays out until it is let go. Enter alone, or Alt added to a held Enter, passes.
/// Windows reports Enter with Ctrl and Alt (AltGr) as an ordinary key, which switches nothing.
fn without_alt_enter(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    const ENTER: u8 = 0x0D;
    /// Up, down for the title, or down for the window.
    static ENTER_IS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    let down = |any: &[u8]| keys.iter().any(|k| any.contains(&k.virtual_key));
    let was = ENTER_IS.load(Ordering::Relaxed);
    let is = match (down(&[ENTER]), was) {
        (false, _) => 0,
        (true, 0) if down(&[0xA4, 0xA5]) && !down(&[0xA2, 0xA3]) => 2,
        (true, 0) => 1,
        (true, was) => was,
    };
    if is != was {
        ENTER_IS.store(is, Ordering::Relaxed);
    }
    if is == 2 {
        keys.retain(|k| k.virtual_key != ENTER);
    }
    keys
}

#[test]
fn alt_enter_presses_nothing_until_enter_is_let_go() {
    if mnk::alone(
        "modules::gameinput::alt_enter_presses_nothing_until_enter_is_let_go",
        None,
        &[],
    )
    .is_none()
    {
        return;
    }
    static DOWN: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    struct Host;
    impl Source for Host {
        fn playstation(&self, _: usize) -> bool {
            false
        }
        fn pad(&mut self, _: usize) -> Option<PadState> {
            None
        }
        fn keys(&mut self) -> Vec<KeyState> {
            let key = |&virtual_key: &u8| KeyState { virtual_key, ..Default::default() };
            lock(&DOWN).iter().map(key).collect()
        }
        fn rumbler(&self) -> Rumbler {
            Box::new(|_, _, _, _| {})
        }
    }
    let hub = Hub::new(Box::new(Host));
    let a = |down: &[u8]| {
        *lock(&DOWN) = down.to_vec();
        hub.poll();
        let state = hub.state();
        match &state.slots[FALLBACK].history.back().unwrap().value {
            Value::Pad(pad) => pad.buttons & A != 0,
            Value::Keys(_) => unreachable!(),
        }
    };
    const ENTER: u8 = 0x0D;
    const ALT: u8 = 0xA4;
    const ALT_GR: [u8; 2] = [0xA2, 0xA5];
    assert!(!a(&[ALT]));
    assert!(!a(&[ALT, ENTER]));
    assert!(!a(&[ENTER]), "Alt let go first");
    assert!(!a(&[]));
    assert!(!a(&[ENTER, ALT]), "both in one poll");
    assert!(!a(&[]));
    assert!(a(&[ENTER]), "Enter alone confirms");
    assert!(a(&[ENTER, ALT]), "Alt later steers the stick");
    assert!(!a(&[ALT]));
    assert!(a(&[ALT, 0x20]), "Space with Alt still jumps");
    assert!(!a(&[]));
    assert!(a(&[ALT_GR[0], ALT_GR[1], ENTER]), "AltGr switches nothing");
}

fn movement_only(pad: PadState) -> PadState {
    PadState { buttons: 0, ..pad }
}

#[test]
fn quick_menu_only_passes_movement_to_gameplay() {
    let pad = movement_only(PadState { left_x: 0.8, left_y: -0.5,
        right_x: 0.75, right_y: -0.25, left_trigger: 0.5, right_trigger: 1.0, buttons: UP | A | VIEW });
    assert_eq!((pad.left_x, pad.left_y), (0.8, -0.5));
    assert_eq!((pad.right_x, pad.right_y), (0.75, -0.25));
    assert_eq!(
        (pad.left_trigger, pad.right_trigger, pad.buttons),
        (0.5, 1.0, 0)
    );
}

fn quick_chord(value: &str) -> u32 {
    let mut mask = 0;
    for name in value.split('+') {
        mask |= match name.trim().to_ascii_lowercase().as_str() {
            "lb" => LEFT_SHOULDER, "rb" => RIGHT_SHOULDER, "view" => VIEW,
            "menu" => MENU, "a" => A, "b" => B, "x" => X, "y" => Y,
            _ => return 0,
        };
    }
    if mask.count_ones() >= 2 && mask & (VIEW | MENU) != VIEW | MENU { mask } else { 0 }
}

#[test]
fn shortcuts_need_two_buttons_and_reserve_the_main_menu() {
    assert_eq!(quick_chord("view + rb"), VIEW | RIGHT_SHOULDER);
    for bad in ["A", "A+A", "view+menu", "bad+rb"] {
        assert_eq!(quick_chord(bad), 0);
    }
}

fn menu_chord(buttons: u32) -> u32 {
    use crate::settings::{QUICK, TOGGLE};
    const QUICK_CHORD: u32 = LEFT_SHOULDER | RIGHT_SHOULDER | VIEW;
    static CHORD: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let chord = *CHORD.get_or_init(|| std::env::var("JAXE_QUICK_CHORD").ok()
        .map(|s| quick_chord(&s)).filter(|&mask| mask != 0).unwrap_or(QUICK_CHORD));
    if buttons & chord == chord {
        TOGGLE | QUICK
    } else if buttons & (VIEW | MENU) == (VIEW | MENU) {
        TOGGLE
    } else {
        0
    }
}

#[test]
fn quick_menu_needs_both_bumpers_and_view_on_one_pad() {
    use crate::settings::{QUICK, TOGGLE};
    for buttons in [LEFT_SHOULDER | VIEW, RIGHT_SHOULDER | VIEW, LEFT_SHOULDER | RIGHT_SHOULDER] {
        assert_eq!(menu_chord(buttons), 0);
    }
    assert_eq!(menu_chord(MENU | VIEW), TOGGLE);
    let quick = LEFT_SHOULDER | RIGHT_SHOULDER | VIEW;
    assert_eq!(menu_chord(quick), TOGGLE | QUICK);
    assert_eq!(menu_chord(quick | MENU), TOGGLE | QUICK);
}

/// The settings menu's share of a poll (`crate::settings`): the actions
/// held on the host's pads and keyboard. While the menu takes the input
/// the title gets pads at rest and no keys.
fn menu_input(
    pads: [Option<PadState>; PADS],
    keys: Vec<KeyState>,
) -> ([Option<PadState>; PADS], Vec<KeyState>) {
    use crate::settings as menu;
    // Virtual keys: F10, the arrows, Enter, Escape, Tab, Page Up, Page Down. (F7 no longer switches first person: V
    // reaches it, and a mod menu's F7 (favorite) would switch it too.)
    const KEYS: [(u8, u32); 10] = [
        (0x79, menu::TOGGLE),
        (0x26, menu::UP),
        (0x28, menu::DOWN),
        (0x25, menu::LEFT),
        (0x27, menu::RIGHT),
        (0x0D, menu::CONFIRM),
        (0x1B, menu::BACK),
        (0x09, menu::NEXT_PAGE),
        (0x21, menu::PREV_PAGE),
        (0x22, menu::NEXT_PAGE),
    ];
    const BUTTONS: [(u32, u32); 8] = [
        (UP, menu::UP),
        (DOWN, menu::DOWN),
        (LEFT, menu::LEFT),
        (RIGHT, menu::RIGHT),
        (A, menu::CONFIRM),
        (B, menu::BACK),
        (LEFT_SHOULDER, menu::PREV_PAGE),
        (RIGHT_SHOULDER, menu::NEXT_PAGE),
    ];
    let mut held = KEYS
        .iter()
        .filter(|(vk, _)| keys.iter().any(|k| k.virtual_key == *vk))
        .fold(0, |all, (_, action)| all | action);
    for pad in pads.iter().flatten() {
        // Controller toggle for the F10 settings menu (Issue #32):
        // View + Menu (Back+Start / Create+Options) or LB + RB + View.
        held |= menu_chord(pad.buttons);
        held |= BUTTONS
            .iter()
            .filter(|(bit, _)| pad.buttons & bit != 0)
            .fold(0, |all, (_, action)| all | action);
        // The Quick page uses the d-pad while the left stick drives the player.
        if menu::quick_open() { continue; }
        // The left stick as a d-pad.
        for (on, action) in [
            (pad.left_y > 0.5, menu::UP),
            (pad.left_y < -0.5, menu::DOWN),
            (pad.left_x < -0.5, menu::LEFT),
            (pad.left_x > 0.5, menu::RIGHT),
        ] {
            if on {
                held |= action;
            }
        }
    }
    if jaxe_gpu::frame::needs_phase() {
        let loading = jaxe_gpu::pipeline::holding_input() || crate::mousehook::awaiting_player();
        jaxe_gpu::frame::set_phase(!loading && crate::mousehook::pause_for_cap(), loading);
    }
    let raw_vks: Vec<u8> = keys.iter().map(|k| k.virtual_key).collect();
    let anything = !keys.is_empty() || pads.iter().flatten().any(PadState::pressed);
    padcfg::set_menu_raw(pads.iter().flatten().fold(0, |b, p| b | p.buttons));
    let was_open = menu::menu_open();
    let taken = menu::input_with_rebind(held, anything, &raw_vks, |i| {
        mnk::BoundKey::captured(&keys[i])
    });
    // Closed: the title gets its input back at once, but buttons and keys still held as the menu closed (its
    // chord, confirm, back) wait for their release; sticks and triggers pass (a drifting stick no longer kept
    // the pad from the title after F10 closed).
    let mut held_at_close = HELD_AT_CLOSE.lock().unwrap_or_else(|e| e.into_inner());
    if was_open && !menu::menu_open() {
        held_at_close.0 = pads.map(|p| p.map_or(0, |p| p.buttons));
        held_at_close.1.clone_from(&raw_vks);
    }
    if taken {
        if menu::quick_open() {
            return (pads.map(|p| p.map(movement_only)), Vec::new());
        }
        return (pads.map(|p| p.map(|_| PadState::default())), Vec::new());
    }
    let (mut pads, mut keys) = (pads, keys);
    keep_held_at_close(&mut pads, &mut keys, &mut held_at_close);
    (pads, keys)
}

#[test]
fn azerty_comma_and_m_only_trigger_the_selected_key_after_reload() {
    let Some(path) = mnk::alone(
        "modules::gameinput::azerty_comma_and_m_only_trigger_the_selected_key_after_reload",
        Some(b"Y = M\n"),
        &[],
    ) else {
        return;
    };
    let key = |scan_code, virtual_key| KeyState {
        scan_code,
        virtual_key,
        ..Default::default()
    };
    let comma = key(0x32, 0xBC);
    let m = key(0x27, b'M');
    // An old M has no record of which of the two the player pressed.
    let old = mnk::current();
    assert_eq!(old.keys_for("Y"), [b'M']);
    for k in [comma, m] {
        assert!(native_mouse::presses(&old, "Y", k));
    }
    for (layout, pressed, other) in [
        ("US M", key(0x32, b'M'), key(0x33, 0xBC)),
        ("US comma", key(0x33, 0xBC), key(0x32, b'M')),
        ("QWERTZ Z", key(0x15, b'Z'), key(0x2C, b'Y')),
        ("QWERTZ Y", key(0x2C, b'Y'), key(0x15, b'Z')),
        ("AZERTY comma", comma, m),
        ("AZERTY M", m, comma),
    ] {
        crate::settings::listen_for_rebind("Y");
        menu_input([None; PADS], vec![pressed]);
        menu_input([None; PADS], Vec::new());
        let b = mnk::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let acts = |key: KeyState| native_mouse::presses(&b, "Y", key);
        assert!(acts(pressed), "{layout}: {:?}", b.keys_for("Y"));
        assert!(!acts(other), "{layout}: {:?}", b.keys_for("Y"));
        assert!(native_mouse::presses(&mnk::current(), "Y", pressed));
        assert!(!native_mouse::presses(&mnk::current(), "Y", other));
    }
}

#[test]
fn a_letter_outside_the_us_letter_rows_does_not_steal_another_key() {
    let Some(path) = mnk::alone(
        "modules::gameinput::a_letter_outside_the_us_letter_rows_does_not_steal_another_key",
        None,
        &[],
    ) else {
        return;
    };
    // On Dvorak, O is at the US S position, and S at the semicolon position.
    let o = message_key(b'O', 0x1F << 16);
    let s = message_key(b'S', 0x27 << 16);
    let num = message_key(0x62, 0x50 << 16);
    let down = message_key(0x28, (0x50 << 16) | (1 << 24));
    for (selected, other) in [(num, down), (down, num), (s, o), (o, s)] {
        crate::settings::listen_for_rebind("Camera");
        menu_input([None; PADS], vec![selected]);
        menu_input([None; PADS], Vec::new());
        let b = mnk::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(native_mouse::presses(&b, "Camera", selected));
        assert!(!native_mouse::presses(&b, "Camera", other));
        assert!(native_mouse::camera_key_held(&[selected]));
        assert!(!native_mouse::camera_key_held(&[other]));
    }
}

#[test]
fn a_rebound_key_is_the_one_pressed_on_every_keyboard_layout() {
    if mnk::alone(
        "modules::gameinput::a_rebound_key_is_the_one_pressed_on_every_keyboard_layout",
        None,
        &[],
    )
    .is_none()
    {
        return;
    }
    let key = |scan_code, virtual_key| KeyState {
        scan_code,
        virtual_key,
        ..Default::default()
    };
    // The key pressed (scan code and the layout's virtual key), and another whose place or
    // letter it could be taken for.
    for (layout, pressed, other) in [
        ("US Z", key(0x2C, b'Z'), key(0x15, b'Y')),
        ("QWERTZ Z", key(0x15, b'Z'), key(0x2C, b'Y')),
        ("QWERTZ Y", key(0x2C, b'Y'), key(0x15, b'Z')),
        ("AZERTY A", key(0x10, b'A'), key(0x1E, b'Q')),
        ("AZERTY W", key(0x2C, b'W'), key(0x11, b'Z')),
        ("AZERTY comma", key(0x32, 0xBC), key(0x31, b'N')),
        ("AZERTY M", key(0x27, b'M'), key(0x26, b'L')),
        ("Space", key(0x39, 0x20), key(0x32, b'M')),
    ] {
        crate::settings::listen_for_rebind("Y");
        menu_input([None; PADS], vec![pressed]);
        menu_input([None; PADS], Vec::new());
        let b = mnk::current();
        let acts = |key: KeyState| native_mouse::presses(&b, "Y", key);
        assert!(acts(pressed), "{layout}: {:?}", b.keys_for("Y"));
        assert!(!acts(other), "{layout}: {:?}", b.keys_for("Y"));
    }
    // The menu's own keys while it listens.
    mnk::rebind_control("Y", mnk::BoundKey::plain(b'F')).unwrap();
    crate::settings::listen_for_rebind("Y");
    menu_input([None; PADS], vec![key(1, 0x1B)]);
    assert_eq!(mnk::current().keys_for("Y"), [b'F']);
}

/// Takes from `pads` and `keys` what `held` (held at the menu's close) still holds; forgets what was let go.
fn keep_held_at_close(
    pads: &mut [Option<PadState>; PADS],
    keys: &mut Vec<KeyState>,
    held: &mut ([u32; PADS], Vec<u8>),
) {
    let (buttons, vks) = held;
    for (pad, mask) in pads.iter_mut().zip(buttons.iter_mut()) {
        match pad {
            Some(pad) => {
                *mask &= pad.buttons;
                pad.buttons &= !*mask;
            }
            None => *mask = 0,
        }
    }
    vks.retain(|vk| keys.iter().any(|k| k.virtual_key == *vk));
    if !vks.is_empty() {
        keys.retain(|k| !vks.contains(&k.virtual_key));
    }
}

/// What [`menu_input`] keeps from the title after the settings menu closed: per pad the buttons, and the keys,
/// held at the close and not let go since.
static HELD_AT_CLOSE: std::sync::Mutex<([u32; PADS], Vec<u8>)> =
    std::sync::Mutex::new(([0; PADS], Vec::new()));

#[cfg(test)]
pub(crate) fn check_pause_press(mnk: bool, enabled: bool) {
    let devices = std::array::from_fn(Device::new);
    let mut state = State {
        confirm_down: false,
        slots: Default::default(),
        callbacks: Vec::new(),
        pending: Vec::new(),
        running: Vec::new(),
    };
    for source in 0..if mnk { 3 } else { 1 } {
        let mut pads = [None; PADS];
        let mut keys = Vec::new();
        let mut overlay = native_mouse::PadOverlay::default();
        match source {
            0 => {
                pads[0] = Some(PadState {
                    buttons: A,
                    ..Default::default()
                })
            }
            1 => keys.push(KeyState {
                virtual_key: 0x0d,
                ..Default::default()
            }),
            _ => overlay.pad.buttons = A,
        }
        let (pads, keys) = menu_input(pads, keys);
        state.poll(&devices, pads, keys, overlay);
        let slot = if source == 0 { 0 } else { FALLBACK };
        let reading = state.slots[slot].history.back().unwrap();
        let Value::Pad(pad) = &reading.value else {
            panic!("expected pad")
        };
        assert_eq!(pad.buttons & A, if enabled { 0 } else { A });
        if enabled && let Some(r) = state.slots[KEYBOARD].history.back() {
            assert!(matches!(&r.value, Value::Keys(keys) if keys.is_empty()));
        }
        let (pads, keys) = menu_input([None; PADS], Vec::new());
        assert_eq!(crate::settings::menu_open(), enabled);
        state.poll(&devices, pads, keys, Default::default());
        if enabled {
            menu_input([None; PADS], Vec::new());
            menu_input(
                [None; PADS],
                vec![KeyState {
                    virtual_key: 0x1b,
                    ..Default::default()
                }],
            );
            menu_input([None; PADS], Vec::new());
            assert!(!crate::settings::menu_open());
            assert!(!crate::mousehook::confirm_wanted());
        }
        let mut moving = [None; PADS];
        moving[0] = Some(PadState {
            left_y: 1.0,
            ..Default::default()
        });
        let (pads, keys) = menu_input(moving, Vec::new());
        state.poll(&devices, pads, keys, Default::default());
        let latest = state.slots[0].history.back().unwrap();
        let mut out = PadState::default();
        assert!(gamepad_state(&**latest, &mut out));
        assert_eq!(out.left_y, 1.0);
        assert_eq!(out.buttons, 0);
    }
}

/// Exercise the keyboard-to-pad path after both modal flows in the isolated
/// native slot test. Only the title itself can decide whether to move a player.
#[cfg(test)]
pub(crate) fn check_movement_after_prompts() {
    fn sample(vks: &[u8]) -> PadState {
        let keys = vks
            .iter()
            .map(|&virtual_key| KeyState {
                virtual_key,
                ..KeyState::default()
            })
            .collect();
        let (_, keys) = held_at_menu(menu_input([None; PADS], keys));
        native_mouse::fallback_for_seat(&keys, crate::mousehook::VehicleSeat::None, false)
    }
    crate::settings::ask_quit();
    assert_eq!(sample(&[0x0d]), PadState::default());
    sample(&[]);
    assert_eq!(sample(&[0x1b]), PadState::default());
    sample(&[]);
    assert!(!crate::settings::menu_open());
    for end in [0x1b, 0x0d] {
        sample(&[0x71]);
        sample(&[]);
        assert!(crate::settings::menu_open());
        assert_eq!(sample(b"W"), PadState::default());
        sample(&[]);
        assert_eq!(sample(&[end]), PadState::default());
        assert_eq!(sample(&[end]), PadState::default());
        sample(&[]);
        assert!(!crate::settings::menu_open());
        for (vk, x, y) in [
            (b'W', 0., 1.),
            (b'A', -1., 0.),
            (b'S', 0., -1.),
            (b'D', 1., 0.),
        ] {
            let pad = sample(&[vk]);
            assert_eq!((pad.left_x, pad.left_y), (x, y));
            assert_eq!(sample(&[]), PadState::default());
        }
    }
}

#[cfg(test)]
mod held_at_close_tests {
    use super::*;

    #[test]
    fn only_what_was_held_at_the_close_waits_for_its_release() {
        let mut held = ([0; PADS], vec![0x79]);
        held.0[0] = VIEW | MENU;
        let mut pads = [None; PADS];
        pads[0] = Some(PadState {
            buttons: VIEW | MENU | A,
            right_trigger: 1.0,
            left_x: 0.4,
            ..PadState::default()
        });
        let mut keys = vec![
            KeyState {
                virtual_key: 0x79,
                ..KeyState::default()
            },
            KeyState {
                virtual_key: 0x57,
                ..KeyState::default()
            },
        ];
        keep_held_at_close(&mut pads, &mut keys, &mut held);
        let p = pads[0].expect("pad");
        assert_eq!(p.buttons, A);
        assert_eq!(p.right_trigger, 1.0);
        assert_eq!(p.left_x, 0.4);
        assert_eq!(
            keys.iter().map(|k| k.virtual_key).collect::<Vec<_>>(),
            vec![0x57]
        );
        // VIEW let go: pressed again, it reaches the title; MENU still held, still kept.
        pads[0] = Some(PadState {
            buttons: MENU,
            ..PadState::default()
        });
        keep_held_at_close(&mut pads, &mut Vec::new(), &mut held);
        assert_eq!(pads[0].expect("pad").buttons, 0);
        pads[0] = Some(PadState {
            buttons: VIEW | MENU,
            ..PadState::default()
        });
        keep_held_at_close(&mut pads, &mut Vec::new(), &mut held);
        assert_eq!(pads[0].expect("pad").buttons, VIEW);
    }
}

/// While the layer makes the title's pipelines the title gets pads at
/// rest and no keys (`jaxe_gpu::pipeline::holding_input`): it stands at
/// its menu, and its world starts with a press made after the last
/// pipeline. The layer's own menu and keys are served before this.
fn held_at_menu(
    (pads, keys): ([Option<PadState>; PADS], Vec<KeyState>),
) -> ([Option<PadState>; PADS], Vec<KeyState>) {
    if jaxe_gpu::pipeline::holding_input() {
        (pads.map(|p| p.map(|_| PadState::default())), Vec::new())
    } else {
        (pads, keys)
    }
}

#[repr(C)]
struct Table<const N: usize>([*const (); N]);
// SAFETY: function addresses only.
unsafe impl<const N: usize> Sync for Table<N> {}

/// The input object; one per hub.
#[repr(C)]
pub struct Object {
    vtable: &'static Table<22>,
    hub: *const Hub,
}

#[repr(C)]
pub struct Device {
    vtable: &'static Table<21>,
    hub: *const Hub,
    index: usize,
    info: DeviceInfo,
}

/// What a device says about itself. The title reads `id` (+0x20); the rest
/// follows the public layout and is zero where we have nothing to say.
#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // read by title code
struct DeviceInfo {
    size: u32,
    vendor: u16,
    product: u16,
    revision: u16,
    interface: u8,
    collection: u8,
    usage: [u16; 2],
    versions: [u16; 8],
    id: [u8; 32],
    root_id: [u8; 32],
    family: i32,
    capabilities: u32,
    supported_input: u32,
    rumble_motors: u32,
    /// Counts and optional detail pointers.
    rest: [u64; 26],
}

const _: () = assert!(std::mem::offset_of!(DeviceInfo, id) == 0x20);

fn kind(index: usize) -> u32 {
    if index == KEYBOARD {
        KEYBOARD_KIND
    } else {
        GAMEPAD_KIND
    }
}

impl Device {
    fn new(index: usize) -> Device {
        let mut id = [0; 32];
        id[..4].copy_from_slice(b"jaxe");
        id[31] = index as u8 + 1;
        let info = DeviceInfo {
            size: size_of::<DeviceInfo>() as u32,
            id,
            root_id: id,
            supported_input: kind(index),
            // Low and high frequency.
            rumble_motors: if index < PADS {
                if playstation::hooks_enabled() {
                    0xF
                } else {
                    0x3
                }
            } else {
                0
            },
            ..Default::default()
        };
        Device {
            vtable: &DEVICE,
            hub: std::ptr::null(),
            index,
            info,
        }
    }

    fn hub(&self) -> &'static Hub {
        // SAFETY: set by `Hub::new`; hubs are never freed.
        unsafe { &*self.hub }
    }
}

#[derive(PartialEq)]
enum Value {
    Pad(PadState),
    Keys(Vec<KeyState>),
}

#[repr(C)]
pub struct Reading {
    vtable: &'static Table<25>,
    refs: AtomicU32,
    device: *const Device,
    sequence: u64,
    timestamp: u64,
    value: Value,
}

impl Reading {
    fn kind(&self) -> u32 {
        match self.value {
            Value::Pad(_) => GAMEPAD_KIND,
            Value::Keys(_) => KEYBOARD_KIND,
        }
    }
}

/// A counted reference to a reading.
struct Ref(NonNull<Reading>);

impl Ref {
    fn new(reading: Reading) -> Ref {
        Ref(NonNull::from(Box::leak(Box::new(reading))))
    }

    /// Another reference, for the title.
    fn share(&self) -> *const Reading {
        reading_add_ref(self.0.as_ptr());
        self.0.as_ptr()
    }
}

impl Deref for Ref {
    type Target = Reading;
    fn deref(&self) -> &Reading {
        // SAFETY: we hold a reference, so it is alive.
        unsafe { self.0.as_ref() }
    }
}

impl Drop for Ref {
    fn drop(&mut self) {
        reading_release(self.0.as_ptr());
    }
}

type DeviceCallback = extern "system" fn(u64, *mut c_void, *const Device, u64, u32, u32);

#[derive(Clone, Copy)]
struct Registration {
    token: u64,
    /// One device's address, or 0 for any.
    device: usize,
    kind: u32,
    status: u32,
    context: usize,
    callback: DeviceCallback,
}

impl Registration {
    fn matches(&self, devices: &[Device; DEVICES], index: usize) -> bool {
        kind(index) & self.kind != 0
            && (self.device == 0 || self.device == &devices[index] as *const Device as usize)
    }

    fn event(&self, device: usize, timestamp: u64, current: u32, previous: u32) -> Event {
        Event {
            registration: *self,
            device,
            timestamp,
            current,
            previous,
        }
    }
}

struct Event {
    registration: Registration,
    device: usize,
    timestamp: u64,
    current: u32,
    previous: u32,
}

#[derive(Default)]
struct Slot {
    connected: bool,
    sequence: u64,
    history: VecDeque<Ref>,
}

struct State {
    confirm_down: bool,
    slots: [Slot; DEVICES],
    callbacks: Vec<Registration>,
    /// Asynchronous enumerations, delivered by the next poll.
    pending: Vec<Event>,
    /// Device callbacks running now: token and thread.
    running: Vec<(u64, ThreadId)>,
}

pub struct Hub {
    object: Object,
    devices: [Device; DEVICES],
    /// Apart from the state: XInput can be slow, and the title reads
    /// readings every frame.
    source: Mutex<(Box<dyn Source>, prompts::Activity)>,
    /// Sets motor speeds on the host; taken by the rumble thread alone.
    rumbler: Mutex<Rumbler>,
    /// Physical recipient of the joined gamepad's feedback. PADS means none.
    rumble_slot: AtomicUsize,
    /// The motor levels the title asked for last on each pad and the rumble
    /// thread has not set yet, including both triggers (see [`packed`]).
    rumble: [AtomicU64; PADS],
    state: Mutex<State>,
    /// A device callback returned.
    returned: Condvar,
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// SAFETY: the back pointers are set before the hub is shared and never
// change; what changes sits behind the mutex or is atomic.
unsafe impl Send for Hub {}
// SAFETY: as above.
unsafe impl Sync for Hub {}

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Microseconds, the clock of every timestamp we hand out.
fn now() -> u64 {
    START.elapsed().as_micros() as u64
}

impl Hub {
    fn new(source: Box<dyn Source>) -> &'static Hub {
        let hub = Box::into_raw(Box::new(Hub {
            object: Object {
                vtable: &INPUT,
                hub: std::ptr::null(),
            },
            devices: std::array::from_fn(Device::new),
            rumbler: Mutex::new(source.rumbler()),
            rumble_slot: AtomicUsize::new(PADS),
            rumble: [const { AtomicU64::new(0) }; PADS],
            source: Mutex::new((source, prompts::Activity::default())),
            state: Mutex::new(State {
                confirm_down: false,
                slots: Default::default(),
                callbacks: Vec::new(),
                pending: Vec::new(),
                running: Vec::new(),
            }),
            returned: Condvar::new(),
        }));
        // SAFETY: just allocated and never freed; nothing else sees it yet.
        unsafe {
            (*hub).object.hub = hub;
            for device in &mut (*hub).devices {
                device.hub = hub;
            }
            &*hub
        }
    }

    /// A hub over the host's input, polled from now on.
    fn start(source: Box<dyn Source>) -> &'static Hub {
        let hub = Hub::new(source);
        jaxe_gpu::on_every_report(stats::report);
        jaxe_gpu::queue::on_present(stats::presented);
        hub.poll();
        std::thread::spawn(move || {
            jaxe_tracy::thread_name("gameinput: poll");
            super::placement::title_thread();
            loop {
                std::thread::sleep(POLL);
                hub.poll();
            }
        });
        std::thread::spawn(move || {
            jaxe_tracy::thread_name("gameinput: rumble");
            loop {
                std::thread::sleep(POLL);
                hub.rumble();
            }
        });
        hub
    }

    /// The poll thread alone changes the route. Stop the previous motors
    /// even if the title sees no device change and never sends a stop.
    fn route_rumble(&self, pads: &[Option<PadState>; PADS]) {
        let next = pads.iter().position(Option::is_some).unwrap_or(PADS);
        let previous = self.rumble_slot.load(Ordering::Relaxed);
        if next != previous {
            self.rumble_slot.store(next, Ordering::Release);
            if let Some(old) = self.rumble.get(previous) {
                old.store(RUMBLE_SET, Ordering::Release);
            }
        }
    }

    fn active_motors(&self) -> Option<&AtomicU64> {
        self.rumble.get(self.rumble_slot.load(Ordering::Acquire))
    }

    /// Sets on the host the motor levels the title asked for since the last
    /// time, the newest per pad.
    fn rumble(&self) {
        for (slot, wanted) in self.rumble.iter().enumerate() {
            let wanted = wanted.swap(0, Ordering::Acquire);
            if wanted & RUMBLE_SET != 0 {
                // A request already in flight can arrive after the route changed.
                let wanted = if slot == self.rumble_slot.load(Ordering::Acquire) {
                    wanted
                } else {
                    0
                };
                let (low, high, triggers) = unpacked(wanted);
                (lock(&self.rumbler))(slot, low, high, triggers);
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Reads the host once; device callbacks run on the calling thread.
    fn poll(&self) {
        stats::poll_begins();
        let poll_start = Instant::now();
        let (pads, keys) = {
            let asked = Instant::now();
            let mut input = lock(&self.source);
            let (source, activity) = &mut *input;
            let wait = asked.elapsed();
            let mut pads: [_; PADS] = std::array::from_fn(|slot| source.pad(slot));
            // `JAXE_TRAINER=1`: publish host pad buttons to a mod menu's shared page and hold menu buttons while open.
            let all_buttons = pads.iter().flatten().fold(0u32, |b, p| b | p.buttons);
            let held_by_trainer = menu_share::exchange(all_buttons);
            if held_by_trainer != 0 {
                for pad in pads.iter_mut().flatten() {
                    pad.buttons &= !held_by_trainer;
                }
            }
            let typed = Instant::now();
            let keys = source.keys();
            if auto_prompts() {
                activity.poll(&pads, &keys, source.as_ref());
            }
            stats::poll_host(wait, typed.elapsed());
            (pads, keys)
        };
        #[cfg(feature = "diagnostics")]
        let keys = record_keys(keys);
        let keys = without_alt_enter(keys);
        let sampled = Instant::now();
        let (mut pads, keys) = held_at_menu(menu_input(pads, perf_key(keys)));
        // JAXE_DRIVE_BENCH's presses (off: one load). With no pad plugged in (keyboard players) the bench's presses
        // need a pad of their own from the start: without it the title showed "controller disconnected".
        if pads[0].is_none() && crate::benchfly::on() {
            pads[0] = Some(PadState::default());
        }
        if let Some(pad) = pads[0].as_mut() {
            crate::benchfly::pad_hold(&mut pad.buttons, &mut pad.left_y, A);
        }
        // F10 > Pad: the buttons as the player bound them, the sticks past its dead zone (after the menu, which reads
        // the pad as it is).
        let pads = padcfg::apply(pads);
        self.route_rumble(&pads);
        // Every host pad joined into the first: the title's one player gets any of them (a second pad-like device,
        // a wheel or a remapper's virtual pad no longer leaves the real one unseen).
        let pads = joined(pads);
        // Frame warp turns the shown picture by the right stick too (a controller turn a frame sooner).
        if jaxe_gpu::framewarp::on() {
            jaxe_gpu::framewarp::set_pad_right(native_mouse::warp_stick(pads[0]));
        }
        let mut overlay = native_mouse::sample_overlay(&pads, &keys);
        // Seat changes also affect forced keyboard prompts, independently of device switching.
        jaxe_game::prompts::driving_keys(overlay.seat == crate::mousehook::VehicleSeat::Driver);
        if jaxe_gpu::pipeline::holding_input() {
            overlay.pad = PadState::default();
            overlay.lt_override = None;
            overlay.rt_override = None;
        }
        let acquire = Instant::now();
        let mut state = self.state();
        let publish = Instant::now();
        let events = state.poll(&self.devices, pads, keys, overlay);
        drop(state);
        stats::polled();
        let callbacks = Instant::now();
        self.deliver(events);
        stats::phases([
            sampled - poll_start,
            acquire - sampled,
            publish - acquire,
            callbacks - publish,
            callbacks.elapsed(),
        ]);
    }

    /// Runs callbacks, never under our lock: they call back into us. One
    /// unregistered since the event was taken does not run, and
    /// `UnregisterCallback` waits for one that runs.
    fn deliver(&self, events: Vec<Event>) {
        let me = std::thread::current().id();
        for e in events {
            let r = e.registration;
            {
                let mut state = self.state();
                if !state.callbacks.iter().any(|c| c.token == r.token) {
                    continue;
                }
                state.running.push((r.token, me));
            }
            (r.callback)(
                r.token,
                r.context as *mut c_void,
                &self.devices[e.device],
                e.timestamp,
                e.current,
                e.previous,
            );
            let mut state = self.state();
            if let Some(i) = state.running.iter().position(|&x| x == (r.token, me)) {
                state.running.swap_remove(i);
            }
            self.returned.notify_all();
        }
    }

    fn index(&self, device: *const Device) -> Option<usize> {
        self.devices.iter().position(|d| std::ptr::eq(d, device))
    }
}

impl State {
    fn poll(
        &mut self,
        devices: &[Device; DEVICES],
        pads: [Option<PadState>; PADS],
        keys: Vec<KeyState>,
        overlay: native_mouse::PadOverlay,
    ) -> Vec<Event> {
        let now = now();
        let mut events = std::mem::take(&mut self.pending);
        // joined() leaves at most one physical gamepad, always in slot zero.
        let host = pads[0];
        let mnk_active = mnk::enabled() || native_mouse::native_mouse_enabled();
        let mut overlay = overlay;
        let mut typed = if crate::settings::menu_open() || jaxe_gpu::pipeline::holding_input() {
            PadState::default()
        } else if mnk_active {
            native_mouse::fallback_for_seat(&keys, overlay.seat, overlay.cinematic)
        } else if HOST_PAD_USED.load(Ordering::Relaxed) {
            PadState::default()
        } else {
            fallback(&keys)
        };
        // Before any host pad is merged in: a controller's triggers stay its own.
        native_mouse::analog_triggers(&keys, overlay.seat, &mut typed, &mut overlay.pad);
        // The pause menu's store entry as Exit to Desktop (`crate::mousehook::watch_store_page`): A (the OK of the
        // store page's message) held for the title while its store page is closed.
        crate::mousehook::watch_store_page();
        let confirm = crate::mousehook::confirm_wanted();
        // Only poll fallback windows. The title window handles even sub-frame taps directly.
        crate::firstperson::camera(
            mnk_active
                && (native_mouse::camera_key_held(&keys) || native_mouse::camera_button_held())
                && !super::lifecycle::foreground_receives_key_messages(),
        );
        let mut pad = match host {
            Some(p) if mnk_active => native_mouse::merged(p, typed),
            Some(p) => with_keys(p, &typed),
            None => typed,
        };
        if mnk_active {
            pad = native_mouse::apply_trigger_overrides(
                native_mouse::merged(pad, overlay.pad),
                overlay.lt_override,
                overlay.rt_override,
            );
        }
        // This is the first point where the mouse click, typed bindings and
        // physical controller share a single A button. Keep the matching key
        // out of the separate keyboard reading too.
        let mut keys = keys;
        let down = pad.buttons & A != 0;
        if down && !self.confirm_down && !confirm && crate::mousehook::take_pause_quit() {
            pad = PadState::default();
            keys.clear();
        }
        self.confirm_down = down;
        if confirm {
            pad.buttons |= A;
        }
        // Retire the outgoing gamepad first. Reconnecting a controller must
        // not end with a disconnect callback for the keyboard's stand-in.
        let (outgoing, active) = if host.is_some() {
            (FALLBACK, 0)
        } else {
            (0, FALLBACK)
        };
        self.update(devices, outgoing, None, now, &mut events);
        self.update(devices, active, Some(Value::Pad(pad)), now, &mut events);
        // The title's own keyboard support takes the keyboard as the device in use beside the pad and then drives
        // vehicles from it (RT did nothing, a car crept forward, a bicycle only reversed). Controller only: never
        // given; otherwise withheld while the pad is in use, and reconnected with the next key press.
        static LAST_PAD: AtomicU64 = AtomicU64::new(0);
        static LAST_KEY: AtomicU64 = AtomicU64::new(0);
        let keyboard = keyboard_value(
            mouse::controls_mode(),
            host.is_some(),
            host.as_ref().is_some_and(PadState::pressed),
            now,
            keys,
            &LAST_PAD,
            &LAST_KEY,
        );
        self.update(devices, KEYBOARD, keyboard, now, &mut events);
        events
    }

    /// Records a device's state: a reading when it changed, callbacks when
    /// the device came or went.
    fn update(
        &mut self,
        devices: &[Device; DEVICES],
        index: usize,
        value: Option<Value>,
        now: u64,
        events: &mut Vec<Event>,
    ) {
        let slot = &mut self.slots[index];
        let was = slot.connected;
        slot.connected = value.is_some();
        if let Some(value) = value
            && (!was || slot.history.back().is_none_or(|r| r.value != value))
        {
            slot.sequence += 1;
            if let Value::Pad(pad) = &value {
                stats::changed(index, slot.sequence, now, pad);
            }
            if slot.history.len() == HISTORY {
                slot.history.pop_front();
            }
            slot.history.push_back(Ref::new(Reading {
                vtable: &READING,
                refs: AtomicU32::new(1),
                device: &devices[index],
                sequence: slot.sequence,
                timestamp: now,
                value,
            }));
        }
        if was != slot.connected {
            tracing::debug!(
                device = index,
                connected = !was,
                "input device: connection changed"
            );
            let (current, previous) = if was {
                (0, STATUS_CONNECTED)
            } else {
                (STATUS_CONNECTED, 0)
            };
            events.extend(
                self.callbacks
                    .iter()
                    .filter(|r| r.matches(devices, index) && r.status & STATUS_CONNECTED != 0)
                    .map(|r| r.event(index, now, current, previous)),
            );
        }
    }
}

/// The host's input: pads from SDL when it starts, else from XInput; the
/// keyboard either way.
fn host() -> Box<dyn Source> {
    if std::env::var("JAXE_INPUT_BACKEND").is_ok_and(|v| v.eq_ignore_ascii_case("steam-controller-support")) {
        #[cfg(feature = "steam-input")]
        match steam_input::start() {
            Ok(source) => return source,
            Err(why) => tracing::warn!("Steam Controller Support unavailable; trying SDL/XInput: {why}"),
        }
        #[cfg(not(feature = "steam-input"))]
        tracing::warn!("Steam Controller Support requested but this build lacks the steam-input feature; trying SDL/XInput");
    }
    match sdl::start() {
        Ok(sdl) => sdl,
        Err(why) => {
            tracing::warn!("host pads: from XInput, which sees no DualShock 4 or DualSense: {why}");
            Box::new(host::Host::default())
        }
    }
}

static HUB: LazyLock<&'static Hub> = LazyLock::new(|| Hub::start(script::wrap(host())));

type This = *const Object;
type Out = *mut *const c_void;

/// The DLL's only export (ordinal 1): the input object, static and shared.
pub extern "system" fn GameInputCreate(out: *mut This) -> HRESULT {
    tracing::debug!("GameInputCreate: called");
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes room for a pointer.
    unsafe { out.write(&HUB.object) };
    S_OK
}

fn hub(this: This) -> &'static Hub {
    // SAFETY: `this` is a hub's object; hubs are never freed.
    unsafe { &*(*this).hub }
}

/// Clears a COM out pointer and returns `hr`.
fn fail(out: Out, hr: HRESULT) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null; the title passes room for a pointer.
        unsafe { out.write(std::ptr::null()) };
    }
    hr
}

/// Gives the title a reference to `reading`, or fails as with none.
fn hand(out: Out, reading: Option<&Ref>) -> HRESULT {
    match reading {
        _ if out.is_null() => E_INVALIDARG,
        Some(reading) => {
            // SAFETY: checked non-null; the title passes room for a pointer.
            unsafe { out.write(reading.share().cast()) };
            S_OK
        }
        None => fail(out, READING_NOT_FOUND),
    }
}

extern "system" fn no_interface(_: *const c_void, _iid: *const c_void, out: Out) -> HRESULT {
    tracing::warn!("input: QueryInterface not implemented");
    fail(out, E_NOINTERFACE)
}
/// The input object and devices live as long as the process.
extern "system" fn add_ref(_: *const c_void) -> u32 {
    1
}

extern "system" fn timestamp(_: This) -> u64 {
    stats::timestamp();
    now()
}

extern "system" fn current_reading(
    this: This,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    stats::call(stats::Call::Current, hub.index(device));
    let state = hub.state();
    let newest = |i: usize| {
        state.slots[i]
            .history
            .back()
            .filter(|r| r.kind() & kind != 0)
    };
    let found = if device.is_null() {
        (0..DEVICES)
            .filter(|&i| state.slots[i].connected)
            .filter_map(newest)
            .max_by_key(|r| r.timestamp)
    } else {
        match hub.index(device) {
            None => return fail(out, E_INVALIDARG),
            Some(i) if !state.slots[i].connected => return fail(out, DEVICE_DISCONNECTED),
            Some(i) => newest(i),
        }
    };
    tracing::trace!(
        kind = format_args!("{kind:#x}"),
        device = ?hub.index(device),
        sequence = found.map(|r| r.sequence),
        "input: current reading"
    );
    counted(&state, hub.index(device), found, true);
    hand(out, found)
}

/// Counts what a reading call on `device` answers (`stats`).
fn counted(state: &State, device: Option<usize>, found: Option<&Ref>, current: bool) {
    match found {
        Some(r) if matches!(r.value, Value::Pad(_)) => {
            // SAFETY: our readings name one of the hub's devices.
            let index = unsafe { (*r.device).index };
            let newest = state.slots[index].sequence;
            stats::pad_reading(index, r.sequence, r.timestamp, newest, current);
        }
        Some(_) => {}
        None => stats::failed(device, false),
    }
}

/// The reading after (`forward`) or before `reference` on its device.
fn relative(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
    forward: bool,
) -> HRESULT {
    if reference.is_null() {
        return fail(out, E_INVALIDARG);
    }
    let hub = hub(this);
    // SAFETY: a reading we handed out and the title still holds.
    let reference = unsafe { &*reference };
    let call = if forward {
        stats::Call::Next
    } else {
        stats::Call::Previous
    };
    stats::call(call, hub.index(reference.device));
    // shortcut: with no device given only the reference's device is walked,
    // not every device's readings in time order; the title walks
    // only keyboard readings (one device) and the current pad's previous one.
    let Some(index) = hub.index(reference.device) else {
        return fail(out, E_INVALIDARG);
    };
    if !device.is_null() && !std::ptr::eq(device, reference.device) {
        return fail(out, E_INVALIDARG);
    }
    let state = hub.state();
    let history = &state.slots[index].history;
    if history
        .front()
        .is_none_or(|oldest| reference.sequence < oldest.sequence)
    {
        stats::failed(Some(index), true);
        return fail(out, REFERENCE_TOO_OLD);
    }
    let wanted = |r: &&Ref| r.kind() & kind != 0;
    let found = if forward {
        history
            .iter()
            .filter(|r| r.sequence > reference.sequence)
            .find(wanted)
    } else {
        history
            .iter()
            .rev()
            .filter(|r| r.sequence < reference.sequence)
            .find(wanted)
    };
    counted(&state, Some(index), found, false);
    hand(out, found)
}
extern "system" fn next_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, true)
}
extern "system" fn previous_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, false)
}
/// The device's reading at `time`, among those still kept.
extern "system" fn temporal_reading(
    this: This,
    time: u64,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    stats::call(stats::Call::Temporal, hub.index(device));
    let Some(index) = hub.index(device) else {
        return fail(out, E_INVALIDARG);
    };
    let state = hub.state();
    let history = &state.slots[index].history;
    let found = history.iter().rev().find(|r| r.timestamp <= time);
    counted(&state, Some(index), found, false);
    hand(out, found)
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn token(out: *mut u64) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)) };
    }
    S_OK
}

// shortcut: reading callbacks never run; the title registers none
// (it polls).
extern "system" fn register_reading(
    _: This,
    _device: *const c_void,
    _kind: u32,
    _threshold: f32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    tracing::warn!("input: reading callbacks are never called");
    token(out)
}

/// Device callbacks run on our poll thread when a device comes or goes.
/// Enumeration reports the devices already there: blocking on the caller's
/// thread before we return (the title registers holding a lock its callback
/// takes again), asynchronous on the next poll.
extern "system" fn register_device(
    this: This,
    device: *const Device,
    kind: u32,
    status: u32,
    enumeration: u32,
    context: *mut c_void,
    callback: Option<DeviceCallback>,
    out: *mut u64,
) -> HRESULT {
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let hub = hub(this);
    let registration = Registration {
        token: NEXT_TOKEN.fetch_add(1, Ordering::Relaxed),
        device: device as usize,
        kind,
        status,
        context: context as usize,
        callback,
    };
    let mut found = Vec::new();
    {
        let mut state = hub.state();
        if enumeration != 0 && status & STATUS_CONNECTED != 0 {
            let now = now();
            found = (0..DEVICES)
                .filter(|&i| state.slots[i].connected && registration.matches(&hub.devices, i))
                .map(|i| registration.event(i, now, STATUS_CONNECTED, 0))
                .collect();
        }
        tracing::debug!(
            kind = format_args!("{kind:#x}"),
            enumeration,
            devices = found.len(),
            "input: device callback registered"
        );
        state.callbacks.push(registration);
        if enumeration == ASYNC_ENUMERATION {
            state.pending.append(&mut found);
        }
    }
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(registration.token) };
    }
    hub.deliver(found);
    S_OK
}
/// Guide button and keyboard layout callbacks: neither ever changes here.
extern "system" fn register_other(
    _: This,
    _device: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    token(out)
}

fn forget(this: This, token: u64) {
    let mut state = hub(this).state();
    state.callbacks.retain(|r| r.token != token);
    state.pending.retain(|e| e.registration.token != token);
}
extern "system" fn stop_callback(this: This, token: u64) {
    forget(this, token);
}
/// Stops the callback, then waits up to `timeout` µs for a call of it that
/// is running; false on time-out, or from inside that callback (it cannot
/// wait for itself), as documented. Either way it is never called again.
extern "system" fn unregister_callback(this: This, token: u64, timeout: u64) -> bool {
    forget(this, token);
    let hub = hub(this);
    let me = std::thread::current().id();
    let deadline = Instant::now().checked_add(Duration::from_micros(timeout));
    let mut state = hub.state();
    loop {
        let running = state.running.iter().filter(|r| r.0 == token);
        if running.clone().any(|r| r.1 == me) {
            return false;
        }
        if running.count() == 0 {
            return true;
        }
        state = match deadline {
            None => hub
                .returned
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner),
            Some(deadline) => {
                let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                let waited = hub.returned.wait_timeout(state, left);
                waited.unwrap_or_else(PoisonError::into_inner).0
            }
        };
    }
}

/// Dispatcher and aggregate device: no title of ours asks for them.
extern "system" fn create_dispatcher(_: This, out: Out) -> HRESULT {
    tracing::warn!("input: dispatcher not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn create_aggregate(_: This, _kind: u32, out: Out) -> HRESULT {
    tracing::warn!("input: aggregate device not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn find_by_id(this: This, id: *const [u8; 32], out: Out) -> HRESULT {
    if id.is_null() || out.is_null() {
        return fail(out, E_INVALIDARG);
    }
    // SAFETY: checked non-null; the title passes a device id.
    let id = unsafe { &*id };
    match hub(this).devices.iter().find(|d| d.info.id == *id) {
        Some(device) => {
            // SAFETY: checked non-null.
            unsafe { out.write((device as *const Device).cast()) };
            S_OK
        }
        None => fail(out, DEVICE_NOT_FOUND),
    }
}
/// Lookup by object, platform handle or platform string: our devices have
/// none of these.
extern "system" fn find_device(_: This, _value: *const c_void, out: Out) -> HRESULT {
    fail(out, DEVICE_NOT_FOUND)
}
extern "system" fn enable_oem_device(
    _: This,
    _vendor: u16,
    _product: u16,
    _interface: u8,
    _collection: u8,
) -> HRESULT {
    S_OK
}
extern "system" fn set_focus_policy(_: This, _policy: u32) {}

static INPUT: Table<22> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    timestamp as *const (),           // 0x18
    current_reading as *const (),     // 0x20
    next_reading as *const (),        // 0x28
    previous_reading as *const (),    // 0x30
    temporal_reading as *const (),    // 0x38
    register_reading as *const (),    // 0x40
    register_device as *const (),     // 0x48
    register_other as *const (),      // 0x50 guide button
    register_other as *const (),      // 0x58 keyboard layout
    stop_callback as *const (),       // 0x60
    unregister_callback as *const (), // 0x68
    create_dispatcher as *const (),   // 0x70
    create_aggregate as *const (),    // 0x78
    find_by_id as *const (),          // 0x80
    find_device as *const (),         // 0x88 by object
    find_device as *const (),         // 0x90 by platform handle
    find_device as *const (),         // 0x98 by platform string
    enable_oem_device as *const (),   // 0xa0
    set_focus_policy as *const (),    // 0xa8
]);

extern "system" fn device_info(this: *const Device) -> *const DeviceInfo {
    // SAFETY: one of our devices.
    unsafe { &(*this).info }
}
extern "system" fn device_status(this: *const Device) -> u32 {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    if device.hub().state().slots[device.index].connected {
        STATUS_CONNECTED
    } else {
        0
    }
}
// The triggers' own motors: SDL drives them on the pads that have them
// (`SDL_RumbleGamepadTriggers`: Xbox One and Series). XInput has no call for
// them. Off with `JAXE_TRIGGER_RUMBLE=0`. By DexterZoo.
// The title sends trigger levels in slot 0x50.
extern "system" fn set_rumble(this: *const Device, params: *const [f32; 4]) {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    if device.index >= PADS {
        return;
    }
    let [low, high, left_trigger, right_trigger] = if params.is_null() {
        [0.0; 4]
    } else {
        // SAFETY: checked non-null; four motor levels.
        unsafe { *params }
    };
    if playstation::enabled() {
        playstation::set_levels(left_trigger, right_trigger);
    }
    let speed = |level: f32| (padcfg::scaled(level).clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
    // The call returns at once, as the API's does: the levels are left for
    // the rumble thread, which sets the newest on the host. The title calls
    // this from its input update; the host's call can block, and under the
    // source's lock it held up the readings as well.
    let asked = Instant::now();
    let triggers = if trigger_rumble() {
        [speed(left_trigger), speed(right_trigger)]
    } else {
        [0; 2]
    };
    let wanted = packed(speed(low), speed(high), triggers);
    if let Some(motors) = device.hub().active_motors() {
        motors.store(wanted, Ordering::Relaxed);
    }
    stats::rumble(asked.elapsed());
}

/// Levels are asked for (the other bits: [`packed`]).
const RUMBLE_SET: u64 = 1 << 63;

/// A pad's levels as one word, so the newest replaces the last whole: the
/// high motor's in the low 16 bits, the low motor's above it, then the two
/// triggers' in 15 bits each.
fn packed(low: u16, high: u16, triggers: [u16; 2]) -> u64 {
    RUMBLE_SET
        | u64::from(high)
        | u64::from(low) << 16
        | u64::from(triggers[0] >> 1) << 32
        | u64::from(triggers[1] >> 1) << 47
}

fn unpacked(word: u64) -> (u16, u16, [u16; 2]) {
    let trigger = |at: u32| {
        let level = (word >> at & 0x7FFF) as u16;
        // (full stays full)
        level << 1 | level >> 14
    };
    ((word >> 16) as u16, word as u16, [trigger(32), trigger(47)])
}

/// `JAXE_TRIGGER_RUMBLE`, on unless `0` or `off`.
fn trigger_rumble() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("JAXE_TRIGGER_RUMBLE")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off"))
    })
}

#[cfg(test)]
mod trigger_rumble_tests {
    use super::{RUMBLE_SET, packed, unpacked};

    #[test]
    fn the_levels_come_back_and_none_is_mistaken_for_another() {
        for (low, high, triggers) in [
            (0, 0, [0, 0]),
            (u16::MAX, 0, [0, 0]),
            (0, u16::MAX, [0, 0]),
            (0, 0, [u16::MAX, 0]),
            (0, 0, [0, u16::MAX]),
            (1, 2, [u16::MAX, u16::MAX]),
        ] {
            let word = packed(low, high, triggers);
            assert_ne!(word & RUMBLE_SET, 0);
            assert_eq!(unpacked(word), (low, high, triggers));
        }
        let (_, _, [left, right]) = unpacked(packed(0, 0, [30_000, 12_345]));
        assert!(left.abs_diff(30_000) <= 1 && right.abs_diff(12_345) <= 1);
    }
}

/// F10 > Pad's vibration test: half a second on the first pad at the strength picked, then still.
pub fn test_rumble() {
    test_rumble_on(*HUB);
}

fn test_rumble_on(hub: &'static Hub) {
    let Some(motors) = hub.active_motors() else {
        return;
    };
    let speed = (padcfg::scaled(0.6).clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
    let triggers = if trigger_rumble() { [speed; 2] } else { [0; 2] };
    motors.store(packed(speed, speed, triggers), Ordering::Relaxed);
    let _ = std::thread::Builder::new()
        .name("gameinput: rumble test".to_owned())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            motors.store(RUMBLE_SET, Ordering::Relaxed);
        });
}
extern "system" fn unsupported<const SLOT: usize>(_: *const c_void) -> HRESULT {
    tracing::warn!(
        slot = format_args!("{SLOT:#x}"),
        "input device: method not implemented"
    );
    E_NOTIMPL
}

static DEVICE: Table<21> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    device_info as *const (),         // 0x18
    device_status as *const (),       // 0x20
    unsupported::<0x28> as *const (), // battery
    unsupported::<0x30> as *const (), // force feedback
    unsupported::<0x38> as *const (), //
    unsupported::<0x40> as *const (), //
    unsupported::<0x48> as *const (), // haptics
    set_rumble as *const (),          // 0x50
    unsupported::<0x58> as *const (), // input synchronization
    unsupported::<0x60> as *const (), //
    unsupported::<0x68> as *const (), // power off
    unsupported::<0x70> as *const (), // raw device access
    unsupported::<0x78> as *const (), //
    unsupported::<0x80> as *const (), //
    unsupported::<0x88> as *const (), //
    unsupported::<0x90> as *const (), //
    unsupported::<0x98> as *const (), //
    unsupported::<0xa0> as *const (), //
]);

fn reading<'a>(this: *const Reading) -> &'a Reading {
    // SAFETY: a reading we handed out and the title still holds.
    unsafe { &*this }
}
extern "system" fn reading_add_ref(this: *const Reading) -> u32 {
    reading(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}
extern "system" fn reading_release(this: *const Reading) -> u32 {
    let left = reading(this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference is gone; `Ref::new` boxed it.
        drop(unsafe { Box::from_raw(this.cast_mut()) });
    }
    left
}
extern "system" fn input_kind(this: *const Reading) -> u32 {
    reading(this).kind()
}
extern "system" fn sequence_number(this: *const Reading, kind: u32) -> u64 {
    let reading = reading(this);
    if reading.kind() & kind != 0 {
        reading.sequence
    } else {
        0
    }
}
extern "system" fn reading_timestamp(this: *const Reading) -> u64 {
    reading(this).timestamp
}
extern "system" fn reading_device(this: *const Reading, out: *mut *const Device) {
    if !out.is_null() {
        // SAFETY: checked non-null; devices need no reference.
        unsafe { out.write(reading(this).device) };
    }
}
extern "system" fn key_count(this: *const Reading) -> u32 {
    match &reading(this).value {
        Value::Keys(keys) => keys.len() as u32,
        Value::Pad(_) => 0,
    }
}
extern "system" fn key_state(this: *const Reading, count: u32, out: *mut KeyState) -> u32 {
    let Value::Keys(keys) = &reading(this).value else {
        return 0;
    };
    if out.is_null() {
        return 0;
    }
    let n = keys.len().min(count as usize);
    // SAFETY: the title passes room for `count` keys.
    unsafe { std::ptr::copy_nonoverlapping(keys.as_ptr(), out, n) };
    n as u32
}
extern "system" fn gamepad_state(this: *const Reading, out: *mut PadState) -> bool {
    let r = reading(this);
    match &r.value {
        Value::Pad(state) if !out.is_null() => {
            native_mouse::note_pad_delivered(r.timestamp);
            // SAFETY: checked non-null.
            unsafe { out.write(*state) };
            true
        }
        _ => false,
    }
}
/// Kinds our devices do not have: no count, no state.
extern "system" fn nothing(_: *const c_void) -> usize {
    0
}

static READING: Table<25> = Table([
    no_interface as *const (),      // 0x00
    reading_add_ref as *const (),   // 0x08
    reading_release as *const (),   // 0x10
    input_kind as *const (),        // 0x18
    sequence_number as *const (),   // 0x20
    reading_timestamp as *const (), // 0x28
    reading_device as *const (),    // 0x30
    nothing as *const (),           // 0x38 raw report
    nothing as *const (),           // 0x40 controller axes, buttons, switches
    nothing as *const (),           // 0x48
    nothing as *const (),           // 0x50
    nothing as *const (),           // 0x58
    nothing as *const (),           // 0x60
    nothing as *const (),           // 0x68
    key_count as *const (),         // 0x70
    key_state as *const (),         // 0x78
    nothing as *const (),           // 0x80 mouse
    nothing as *const (),           // 0x88 touch
    nothing as *const (),           // 0x90
    nothing as *const (),           // 0x98 motion
    nothing as *const (),           // 0xa0 arcade stick
    nothing as *const (),           // 0xa8 flight stick
    gamepad_state as *const (),     // 0xb0
    nothing as *const (),           // 0xb8 racing wheel
    nothing as *const (),           // 0xc0 UI navigation
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "gameinput",
        dlls: &["gameinput.dll"],
        // Titles import it by ordinal only.
        exports: vec![HleExport {
            name: "#1",
            address: GameInputCreate as *const () as usize,
        }],
    }
}

/// Host input: XInput pads, the keyboard while our process has focus.
mod host {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW,
    };
    use windows_sys::Win32::UI::Input::XboxController::{
        XINPUT_GAMEPAD, XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B, XINPUT_GAMEPAD_BACK,
        XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT, XINPUT_GAMEPAD_DPAD_RIGHT,
        XINPUT_GAMEPAD_DPAD_UP, XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_LEFT_THUMB,
        XINPUT_GAMEPAD_RIGHT_SHOULDER, XINPUT_GAMEPAD_RIGHT_THUMB, XINPUT_GAMEPAD_START,
        XINPUT_GAMEPAD_X, XINPUT_GAMEPAD_Y, XINPUT_STATE, XINPUT_VIBRATION, XInputGetState,
        XInputSetState,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    use super::*;

    /// Asking XInput about an empty slot is slow (up to 67 ms),
    /// so a thread of its own does it, this often
    /// ([`empty_slots`]); the poll thread asks only about slots with a pad.
    const EMPTY_SLOT_RECHECK: Duration = Duration::from_secs(1);
    /// Per host slot: a pad was there when it was last asked about.
    static CONNECTED: [std::sync::atomic::AtomicBool; PADS] =
        [const { std::sync::atomic::AtomicBool::new(false) }; PADS];
    /// A trigger pressed past this counts as down in the edge lines.
    const TRIGGER_DOWN: u8 = 128;

    /// Asks XInput about every slot that had no pad when last asked.
    fn empty_slots() {
        for (slot, connected) in CONNECTED.iter().enumerate() {
            if connected.load(Ordering::Relaxed) {
                continue;
            }
            let mut state = XINPUT_STATE::default();
            let asked = Instant::now();
            // SAFETY: room for the state.
            let found = unsafe { XInputGetState(slot as u32, &mut state) } == 0;
            stats::get_state(asked.elapsed(), false);
            connected.store(found, Ordering::Relaxed);
        }
    }

    const BUTTONS: [(u16, u32); 14] = [
        (XINPUT_GAMEPAD_START, MENU),
        (XINPUT_GAMEPAD_BACK, VIEW),
        (XINPUT_GAMEPAD_A, A),
        (XINPUT_GAMEPAD_B, B),
        (XINPUT_GAMEPAD_X, X),
        (XINPUT_GAMEPAD_Y, Y),
        (XINPUT_GAMEPAD_DPAD_UP, UP),
        (XINPUT_GAMEPAD_DPAD_DOWN, DOWN),
        (XINPUT_GAMEPAD_DPAD_LEFT, LEFT),
        (XINPUT_GAMEPAD_DPAD_RIGHT, RIGHT),
        (XINPUT_GAMEPAD_LEFT_SHOULDER, LEFT_SHOULDER),
        (XINPUT_GAMEPAD_RIGHT_SHOULDER, RIGHT_SHOULDER),
        (XINPUT_GAMEPAD_LEFT_THUMB, LEFT_STICK),
        (XINPUT_GAMEPAD_RIGHT_THUMB, RIGHT_STICK),
    ];

    /// Raw values, no dead zone: titles apply their own.
    pub(super) fn convert(pad: &XINPUT_GAMEPAD) -> PadState {
        let stick = |v: i16| (f32::from(v) / 32767.0).max(-1.0);
        PadState {
            buttons: BUTTONS
                .iter()
                .filter(|(host, _)| pad.wButtons & host != 0)
                .fold(0, |all, (_, bit)| all | bit),
            left_trigger: f32::from(pad.bLeftTrigger) / 255.0,
            right_trigger: f32::from(pad.bRightTrigger) / 255.0,
            left_x: stick(pad.sThumbLX),
            left_y: stick(pad.sThumbLY),
            right_x: stick(pad.sThumbRX),
            right_y: stick(pad.sThumbRY),
        }
    }

    /// Our button bits as XInput's.
    pub(super) fn xinput_buttons(buttons: u32) -> u16 {
        BUTTONS
            .iter()
            .filter(|(_, bit)| buttons & bit != 0)
            .fold(0, |all, (host, _)| all | host)
    }

    /// Native PlayStation HID pad IDs currently assigned to each slot.
    static PS_SLOT_IDS: [AtomicU64; PADS] = [const { AtomicU64::new(u64::MAX) }; PADS];

    #[derive(Default)]
    pub(super) struct Host {
        packets: Packets,
        ps_cache: Vec<(u64, PadState)>,
    }

    impl Source for Host {
        fn playstation(&self, slot: usize) -> bool {
            PS_SLOT_IDS[slot].load(Ordering::Relaxed) != u64::MAX
        }

        fn pad(&mut self, slot: usize) -> Option<PadState> {
            // The slots are asked about once here, so that the first poll
            // sees the pads there are, then by a thread of their own.
            static EMPTY: std::sync::Once = std::sync::Once::new();
            EMPTY.call_once(|| {
                empty_slots();
                std::thread::spawn(|| {
                    jaxe_tracy::thread_name("gameinput: empty slots");
                    loop {
                        std::thread::sleep(EMPTY_SLOT_RECHECK);
                        empty_slots();
                    }
                });
            });
            if slot == 0 {
                if super::playstation::mode() == super::playstation::Mode::Off {
                    self.ps_cache.clear();
                } else {
                    super::playstation::pads_into(&mut self.ps_cache);
                }
            }
            if CONNECTED[slot].load(Ordering::Relaxed) {
                let mut state = XINPUT_STATE::default();
                let asked = Instant::now();
                // SAFETY: room for the state.
                let failed = unsafe { XInputGetState(slot as u32, &mut state) } != 0;
                stats::get_state(asked.elapsed(), !failed);
                if !failed {
                    PS_SLOT_IDS[slot].store(u64::MAX, Ordering::Relaxed);
                    let down = u32::from(state.Gamepad.wButtons)
                        | (u32::from(state.Gamepad.bLeftTrigger >= TRIGGER_DOWN) << 16)
                        | (u32::from(state.Gamepad.bRightTrigger >= TRIGGER_DOWN) << 17);
                    let pad = convert(&state.Gamepad);
                    self.packets.read(slot, state.dwPacketNumber, down, &pad);
                    return Some(pad);
                }
                CONNECTED[slot].store(false, Ordering::Relaxed);
                self.packets.gone(slot);
            }
            // Fall back to native PlayStation HID pads (DualSense / DualShock 4) in empty slots.
            let empty_before = (0..slot)
                .filter(|&i| !CONNECTED[i].load(Ordering::Relaxed))
                .count();
            if let Some(&(ps_id, ps_pad)) = self.ps_cache.get(empty_before) {
                PS_SLOT_IDS[slot].store(ps_id, Ordering::Relaxed);
                return Some(ps_pad);
            }
            PS_SLOT_IDS[slot].store(u64::MAX, Ordering::Relaxed);
            None
        }

        fn keys(&mut self) -> Vec<KeyState> {
            keys()
        }

        fn rumbler(&self) -> Rumbler {
            Box::new(|slot, low, high, _| {
                let ps_id = PS_SLOT_IDS[slot].load(Ordering::Relaxed);
                if ps_id != u64::MAX {
                    super::playstation::rumble(ps_id, low, high);
                    return;
                }
                let speeds = XINPUT_VIBRATION {
                    wLeftMotorSpeed: low,
                    wRightMotorSpeed: high,
                };
                let asked = Instant::now();
                // SAFETY: a valid vibration; an empty slot just fails.
                unsafe { XInputSetState(slot as u32, &speeds) };
                stats::set_state(asked.elapsed());
            })
        }
    }

    /// Stops motors on any connected XInput pad on exit (idempotent; no-op when
    /// no XInput slot was marked connected).
    pub(super) fn stop_xinput_rumble() {
        let zero = XINPUT_VIBRATION {
            wLeftMotorSpeed: 0,
            wRightMotorSpeed: 0,
        };
        for (slot, connected) in CONNECTED.iter().enumerate() {
            if connected.swap(false, Ordering::AcqRel) {
                // SAFETY: plain struct; an empty slot just fails.
                unsafe { XInputSetState(slot as u32, &zero) };
            }
        }
    }

    /// Keys held down while our process has focus, none without it.
    pub(super) fn keys() -> Vec<KeyState> {
        let mut down = Vec::new();
        if focused() {
            // Left/right modifier keys only, as devices report them; no
            // mouse buttons (below 0x08).
            let held: Vec<u8> = (0x08..=0xFE_u8)
                .filter(|vk| !(0x10..=0x12).contains(vk) && !down.contains(vk))
                // SAFETY: plain queries.
                .filter(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0)
                .collect();
            down.extend(held);
            super::mnk::take_taps(&mut down);
        } else {
            super::mnk::forget_taps();
        }
        down.into_iter()
            .map(|vk| KeyState {
                // SAFETY: plain query.
                scan_code: unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) },
                virtual_key: vk,
                // shortcut: no characters (code point 0);
                // the title reads scan codes and virtual keys only.
                ..Default::default()
            })
            .collect()
    }

    /// The foreground window is one of ours (the title's or our fallback).
    fn focused() -> bool {
        let mut process = 0;
        // SAFETY: plain queries; a null window gives process 0.
        unsafe {
            GetWindowThreadProcessId(GetForegroundWindow(), &mut process);
            process == GetCurrentProcessId()
        }
    }
}

/// `JAXE_TRAINER=1` (off by default): a page shared with a mod menu running inside the title
/// (a mod menu). We publish the host pads' buttons there, and while the menu says it is
/// open, the buttons that drive it (D-pad, A, B, LB, RB) are held back from the title, so they
/// move the menu and not the game. The menu writes a heartbeat; one that stops (the menu gone)
/// ends the hold within a second. Without the switch no page is mapped and nothing changes.
///
/// Ported from a GPL-3.0 patch.
mod menu_share {
    use super::{A, B, DOWN, LEFT, LEFT_SHOULDER, RIGHT, RIGHT_SHOULDER, UP};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{LazyLock, Mutex};
    use std::time::{Duration, Instant};

    /// "ZROX" in the address, 64 KiB aligned; the menu looks for the page here.
    pub const ADDRESS: usize = 0x5A52_4F58_0000;
    const MAGIC: u32 = 0x5A52_4F58;
    const MENU_BUTTONS: u32 = UP | DOWN | LEFT | RIGHT | A | B | LEFT_SHOULDER | RIGHT_SHOULDER;

    #[repr(C)]
    struct Page {
        magic: AtomicU32,
        version: AtomicU32,
        buttons: AtomicU32,
        menu_open: AtomicU32,
        heartbeat: AtomicU32,
    }

    static PAGE: LazyLock<Option<&'static Page>> =
        LazyLock::new(|| if super::super::trainer() { map() } else { None });
    static BEAT: Mutex<(u32, Option<Instant>)> = Mutex::new((0, None));

    #[cfg(windows)]
    fn map() -> Option<&'static Page> {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc,
        };
        // SAFETY: a fresh committed page at a fixed address, or null if it is taken.
        let at = unsafe {
            VirtualAlloc(
                ADDRESS as *const _,
                4096,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        };
        if at as usize != ADDRESS {
            tracing::info!("trainer menu page not mapped (address taken)");
            return None;
        }
        // SAFETY: committed, zeroed, ours for the process' life; only atomics live there.
        let page = unsafe { &*(at as *const Page) };
        page.version.store(1, Ordering::Relaxed);
        page.magic.store(MAGIC, Ordering::Release);
        tracing::info!("trainer menu page mapped (JAXE_TRAINER=1)");
        Some(page)
    }

    #[cfg(not(windows))]
    fn map() -> Option<&'static Page> {
        None
    }

    /// Publishes the host pads' `buttons`; returns the buttons to hold back from the title.
    pub fn exchange(buttons: u32) -> u32 {
        let Some(page) = *PAGE else { return 0 };
        page.buttons.store(buttons, Ordering::Release);
        if page.menu_open.load(Ordering::Acquire) != 1 {
            return 0;
        }
        let beat = page.heartbeat.load(Ordering::Acquire);
        let mut last = BEAT.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if last.0 != beat || last.1.is_none() {
            *last = (beat, Some(now));
        }
        if last
            .1
            .is_some_and(|t| now.duration_since(t) > Duration::from_secs(1))
        {
            return 0;
        }
        MENU_BUTTONS
    }
}

/// Decides what the title sees on the virtual `KEYBOARD` device for this poll.
fn keyboard_value(
    mode: mouse::ControlsMode,
    any_pad: bool,
    pad_pressed: bool,
    now: u64,
    keys: Vec<KeyState>,
    last_pad: &AtomicU64,
    last_key: &AtomicU64,
) -> Option<Value> {
    if pad_pressed {
        last_pad.store(now, Ordering::Relaxed);
    }
    if !keys.is_empty() {
        last_key.store(now, Ordering::Relaxed);
    }
    match mode {
        mouse::ControlsMode::Pad => None,
        mouse::ControlsMode::Mnk => Some(Value::Keys(keys)),
        mouse::ControlsMode::Auto => {
            let pad_in_use =
                any_pad && last_pad.load(Ordering::Relaxed) > last_key.load(Ordering::Relaxed);
            (!pad_in_use).then_some(Value::Keys(keys))
        }
    }
}

#[cfg(test)]
mod keyboard_value_tests {
    use super::*;

    fn key_a() -> KeyState {
        KeyState {
            scan_code: 0x1E,
            code_point: b'a' as u32,
            virtual_key: b'A',
            dead_key: false,
        }
    }

    #[test]
    fn pad_mode_never_connects_keyboard() {
        let lp = AtomicU64::new(0);
        let lk = AtomicU64::new(0);
        assert!(
            keyboard_value(
                mouse::ControlsMode::Pad,
                true,
                false,
                10,
                vec![key_a()],
                &lp,
                &lk
            )
            .is_none()
        );
    }

    #[test]
    fn mnk_mode_keeps_keyboard_even_when_pad_pressed() {
        let lp = AtomicU64::new(0);
        let lk = AtomicU64::new(0);
        assert!(
            keyboard_value(
                mouse::ControlsMode::Mnk,
                true,
                true,
                10,
                Vec::new(),
                &lp,
                &lk
            )
            .is_some()
        );
        assert!(
            keyboard_value(
                mouse::ControlsMode::Mnk,
                true,
                true,
                20,
                vec![key_a()],
                &lp,
                &lk
            )
            .is_some()
        );
    }

    #[test]
    fn auto_mode_withholds_keyboard_while_pad_active_and_reconnects_on_key() {
        let lp = AtomicU64::new(0);
        let lk = AtomicU64::new(0);
        // Initially connected.
        assert!(
            keyboard_value(
                mouse::ControlsMode::Auto,
                true,
                false,
                10,
                Vec::new(),
                &lp,
                &lk
            )
            .is_some()
        );
        // Pad input disconnects keyboard and keeps it disconnected when stick returns to rest.
        assert!(
            keyboard_value(
                mouse::ControlsMode::Auto,
                true,
                true,
                20,
                Vec::new(),
                &lp,
                &lk
            )
            .is_none()
        );
        assert!(
            keyboard_value(
                mouse::ControlsMode::Auto,
                true,
                false,
                30,
                Vec::new(),
                &lp,
                &lk
            )
            .is_none()
        );
        // Any key reconnects it, and key release stays connected.
        assert!(
            keyboard_value(
                mouse::ControlsMode::Auto,
                true,
                false,
                40,
                vec![key_a()],
                &lp,
                &lk
            )
            .is_some()
        );
        assert!(
            keyboard_value(
                mouse::ControlsMode::Auto,
                true,
                false,
                50,
                Vec::new(),
                &lp,
                &lk
            )
            .is_some()
        );
        // Pressing pad again disconnects it again.
        assert!(
            keyboard_value(
                mouse::ControlsMode::Auto,
                true,
                true,
                60,
                Vec::new(),
                &lp,
                &lk
            )
            .is_none()
        );
    }
}

#[cfg(test)]
mod perf_key_tests {
    #[test]
    fn perf_panel_key_defaults_to_f1_and_accepts_a_named_key() {
        assert_eq!(super::perf_vk(None), 0x70);
        assert_eq!(super::perf_vk(Some("F9")), 0x78);
        assert_eq!(super::perf_vk(Some("not a key")), 0x70);
    }
}

#[cfg(test)]
mod response_diagnostic {
    use super::native_mouse::{probe_elapsed as elapsed, probe_input as motion};
    use super::*;
    use crate::mousehook::probe_camera_turn as turn;
    use std::sync::{Arc, Barrier, atomic::AtomicBool};
    struct Probe {
        pad: Arc<Mutex<PadState>>,
        block: Arc<AtomicBool>,
        gate: Arc<Barrier>,
    }
    impl Source for Probe {
        fn playstation(&self, _: usize) -> bool {
            false
        }
        fn pad(&mut self, slot: usize) -> Option<PadState> {
            (slot == 0).then(|| *lock(&self.pad))
        }
        fn keys(&mut self) -> Vec<KeyState> {
            if self.block.load(Ordering::Acquire) {
                self.gate.wait();
                self.gate.wait();
            }
            Vec::new()
        }
        fn rumbler(&self) -> Rumbler {
            Box::new(|_, _, _, _| {})
        }
    }
    fn probe() -> (
        &'static Hub,
        Arc<Mutex<PadState>>,
        Arc<AtomicBool>,
        Arc<Barrier>,
    ) {
        let pad = Arc::new(Mutex::new(PadState::default()));
        let block = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(Barrier::new(2));
        let hub = Hub::new(Box::new(Probe {
            pad: pad.clone(),
            block: block.clone(),
            gate: gate.clone(),
        }));
        motion(0, 0);
        hub.poll();
        assert_eq!(
            native_mouse::mouse_captured(),
            native_mouse::native_mouse_enabled()
        );
        (hub, pad, block, gate)
    }
    fn observe(h: &Hub) -> PadState {
        let mut ptr = std::ptr::null();
        assert_eq!(
            current_reading(&h.object, GAMEPAD_KIND, std::ptr::null(), &mut ptr),
            S_OK
        );
        let mut out = PadState::default();
        assert!(gamepad_state(ptr.cast(), &mut out));
        reading_release(ptr.cast());
        out
    }
    #[test]
    fn response_probe_fresh_counts_reach_resumed_camera() {
        if mnk::alone("modules::gameinput::response_diagnostic::response_probe_fresh_counts_reach_resumed_camera",None,&[]).is_none(){return;}
        let (hub, source, _, _) = probe();
        let _ = turn();
        std::thread::sleep(Duration::from_millis(400));
        let sense = native_mouse::mouse_sensitivity();
        let expected = [-12.0 * sense, 4.0 * sense];
        let mut observed = Vec::new();
        for us in [25_000, 75_000, 255_000, 365_000] {
            elapsed(us);
            hub.poll();
            assert_eq!(observe(hub).right_x, 0.0);
            motion(12, -4);
            assert_eq!(native_mouse::pending_mouse_delta(), (12, -4));
            let out = turn();
            let pending = native_mouse::pending_mouse_delta();
            hub.poll();
            let pad = observe(hub);
            let next = turn();
            eprintln!(
                "camera gap {us} us, first {out:?}, pending {pending:?}, pad ({}, {}), second {next:?}",
                pad.right_x, pad.right_y
            );
            assert_eq!((pad.right_x, pad.right_y), (0.0, 0.0));
            assert_eq!(next, [0.0; 2]);
            observed.push(out);
        }
        lock(&source).right_x = 0.625;
        elapsed(365_000);
        hub.poll();
        assert_eq!(observe(hub).right_x, 0.625);
        assert_eq!(turn(), [0.0; 2]);
        assert_eq!(observed, vec![expected; 4]);
    }
    /// The mouse moves while one frame takes this long. The input poll that
    /// runs in the meantime leaves the movement to the camera.
    #[test]
    fn response_probe_slow_frame_keeps_its_mouse_turn() {
        if mnk::alone("modules::gameinput::response_diagnostic::response_probe_slow_frame_keeps_its_mouse_turn",None,&[]).is_none(){return;}
        let (hub, _, _, _) = probe();
        let _ = turn();
        std::thread::sleep(Duration::from_millis(400));
        let sense = native_mouse::mouse_sensitivity();
        let mut observed = Vec::new();
        for us in [20_000, 70_000, 90_000, 150_000, 240_000, 300_000] {
            elapsed(us);
            motion(12, -4);
            hub.poll();
            let pad = observe(hub);
            observed.push((us, pad.right_x != 0.0, turn()));
            hub.poll();
        }
        eprintln!("frame time us, moved the stick, camera turn: {observed:?}");
        let camera = [-12.0 * sense, 4.0 * sense];
        assert_eq!(
            observed,
            [
                (20_000, false, camera),
                (70_000, false, camera),
                (90_000, false, camera),
                (150_000, false, camera),
                (240_000, false, camera),
                // A camera that has not asked for this long is locked.
                (300_000, true, [0.0; 2]),
            ]
        );
    }
    #[test]
    fn response_probe_stick_fallback_does_not_repeat_motion() {
        if mnk::alone("modules::gameinput::response_diagnostic::response_probe_stick_fallback_does_not_repeat_motion",None,&[]).is_none(){return;}
        let (hub, _, _, _) = probe();
        let _ = turn();
        std::thread::sleep(Duration::from_millis(270));
        motion(18, 0);
        hub.poll();
        let pad = observe(hub);
        assert!(pad.right_x > 0.0);
        assert_eq!(native_mouse::pending_mouse_delta(), (0, 0));
        assert_eq!(turn(), [0.0; 2]);
        hub.poll();
        assert_eq!(observe(hub).right_x, 0.0);
        motion(18, 0);
        assert_eq!(turn(), [-18.0 * native_mouse::mouse_sensitivity(), 0.0]);
    }
    #[test]
    fn response_probe_pad_waits_for_keyboard_then_publishes_newest() {
        if mnk::alone("modules::gameinput::response_diagnostic::response_probe_pad_waits_for_keyboard_then_publishes_newest",None,&[]).is_none(){return;}
        let (hub, source, block, gate) = probe();
        let before = observe(hub);
        assert_eq!(before.right_x, 0.0);
        *lock(&source) = PadState {
            right_x: 0.75,
            buttons: A,
            ..Default::default()
        };
        block.store(true, Ordering::Release);
        let poller = std::thread::spawn(move || hub.poll());
        gate.wait();
        let during = observe(hub);
        gate.wait();
        poller.join().unwrap();
        let after = observe(hub);
        assert_eq!(during, before);
        assert_eq!((after.right_x, after.buttons), (0.75, A));
        block.store(false, Ordering::Release);
        for x in [0.5, -0.75, 0.25] {
            lock(&source).right_x = x;
            hub.poll();
        }
        assert_eq!(observe(hub).right_x, 0.25);
    }
    #[test]
    fn response_probe_real_pause_delivers_only_new_motion() {
        if mnk::alone("modules::gameinput::response_diagnostic::response_probe_real_pause_delivers_only_new_motion",None,&[]).is_none(){return;}
        let (hub, _, _, _) = probe();
        let _ = turn();
        std::thread::sleep(Duration::from_millis(270));
        motion(18, 0);
        hub.poll();
        assert!(observe(hub).right_x > 0.0);
        assert_eq!(native_mouse::pending_mouse_delta(), (0, 0));
        motion(-9, 3);
        let heading = turn();
        hub.poll();
        assert_eq!(observe(hub).right_x, 0.0);
        assert_eq!(turn(), [0.0; 2]);
        assert_eq!(
            heading,
            [
                9.0 * native_mouse::mouse_sensitivity(),
                -3.0 * native_mouse::mouse_sensitivity()
            ]
        );
    }
    #[test]
    fn response_probe_explicit_stick_exit_stays_neutral() {
        if mnk::alone("modules::gameinput::response_diagnostic::response_probe_explicit_stick_exit_stays_neutral",Some(b"RightStickMouse = C\n"),&[]).is_none(){return;}
        let (hub, _, _, _) = probe();
        let _ = turn();
        let keys = [KeyState {
            virtual_key: b'C',
            ..Default::default()
        }];
        native_mouse::sample_overlay(&[None; PADS], &keys);
        motion(22, 0);
        let virtual_pad = native_mouse::sample_overlay(&[None; PADS], &keys).pad;
        assert!(virtual_pad.right_x > 0.0);
        assert_eq!(turn(), [0.0; 2]);
        motion(13, -6);
        hub.poll();
        assert_eq!(observe(hub).right_x, 0.0);
        assert_eq!(turn(), [0.0; 2]);
        motion(3, 0);
        assert_eq!(turn(), [-3.0 * native_mouse::mouse_sensitivity(), 0.0]);
    }
    #[test]
    fn response_probe_controller_only_waits_for_keyboard_too() {
        if mnk::alone("modules::gameinput::response_diagnostic::response_probe_controller_only_waits_for_keyboard_too",None,&[("JAXE_MNK","0"),("JAXE_CONTROLS","pad")]).is_none(){return;}
        let (hub, source, block, gate) = probe();
        assert!(!native_mouse::mouse_captured());
        assert!(matches!(mouse::controls_mode(), mouse::ControlsMode::Pad));
        let before = observe(hub);
        *lock(&source) = PadState {
            right_x: -0.75,
            buttons: B,
            ..Default::default()
        };
        block.store(true, Ordering::Release);
        let poller = std::thread::spawn(move || hub.poll());
        gate.wait();
        let during = observe(hub);
        gate.wait();
        poller.join().unwrap();
        let after = observe(hub);
        assert_eq!(during, before);
        assert_eq!((after.right_x, after.buttons), (-0.75, B));
    }
}
