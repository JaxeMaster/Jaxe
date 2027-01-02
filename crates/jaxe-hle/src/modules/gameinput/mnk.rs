//! Mouse and keyboard bindings (`bindings.ini`, live F10 Controls editor).
//!
//! Ported from another GPL-3.0 project (//! GPL-3.0-or-later) and extended with live in-game rebinding and persistence
//! for `jaxe`'s F10 menu.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    UI::{Input::KeyboardAndMouse::GetAsyncKeyState, WindowsAndMessaging as wm},
};

use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PadState, RIGHT, RIGHT_SHOULDER,
    RIGHT_STICK, UP, VIEW, X, Y,
};

pub(crate) const DEFAULT_NATIVE_SENS: f32 = 0.0015;
pub(crate) const MIN_NATIVE_SENS: f32 = 0.0002;
pub(crate) const MAX_NATIVE_SENS: f32 = 0.015;

/// Metadata for each bindable control shown in `F10 -> Controls`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ControlMeta {
    pub(crate) key: &'static str,
    pub(crate) label: &'static str,
    pub(crate) about: &'static str,
    pub(crate) default_text: &'static str,
}

/// Ordered list of all controls editable in the `F10 -> Controls` menu.
pub(crate) const CONTROLS: &[ControlMeta] = &[
    ControlMeta {
        key: "MoveUp",
        label: "Move forward / Gas",
        about: "Move forward on foot, or accelerate in a vehicle.",
        default_text: "W",
    },
    ControlMeta {
        key: "MoveDown",
        label: "Move backward / Brake",
        about: "Move backward on foot, or brake/reverse in a vehicle.",
        default_text: "S",
    },
    ControlMeta {
        key: "MoveLeft",
        label: "Move left / Steer left",
        about: "Strafe left on foot, or steer left in a vehicle.",
        default_text: "A",
    },
    ControlMeta {
        key: "MoveRight",
        label: "Move right / Steer right",
        about: "Strafe right on foot, or steer right in a vehicle.",
        default_text: "D",
    },
    ControlMeta {
        key: "RT",
        label: "Shoot / Fire (RT)",
        about: "Right trigger: fire weapon on foot (in driver seat, fires vehicle weapon).",
        default_text: "Mouse1",
    },
    ControlMeta {
        key: "LT",
        label: "Aim / Fine aim (LT)",
        about: "Left trigger: aim weapon on foot (in driver seat, aims from vehicle).",
        default_text: "Mouse2",
    },
    ControlMeta {
        key: "A",
        label: "Jump / Confirm (A)",
        about: "Xbox A: jump/climb on foot, confirm in menus.",
        default_text: "Space, Enter",
    },
    ControlMeta {
        key: "B",
        label: "Crouch / Back (B)",
        about: "Xbox B: crouch on foot, back in menus.",
        default_text: "Ctrl, Backspace",
    },
    ControlMeta {
        key: "X",
        label: "Reload / Melee (X)",
        about: "Xbox X: reload and melee on foot, switch vehicle weapon, or hold for Auto Drive in cinematic mode.",
        default_text: "R, X",
    },
    ControlMeta {
        key: "Handbrake",
        label: "Handbrake (Drive)",
        about: "Vehicle handbrake: sends Xbox A while driving (yields back to X in cinematic mode for Auto Drive).",
        default_text: "Space",
    },
    ControlMeta {
        key: "Y",
        label: "Enter / Hijack (Y)",
        about: "Xbox Y: enter, hijack, or exit vehicles.",
        default_text: "F",
    },
    ControlMeta {
        key: "LB",
        label: "Weapon wheel (LB)",
        about: "Left bumper: hold to open the weapon/item wheel.",
        default_text: "Tab",
    },
    ControlMeta {
        key: "RB",
        label: "Cover / Car fire (RB)",
        about: "Right bumper: take cover on foot, fire weapon from vehicle.",
        default_text: "Q",
    },
    ControlMeta {
        key: "LS",
        label: "Sprint / Horn (LS)",
        about: "Left stick click. By default, Shift sprints on foot and H clicks the stick while driving.",
        default_text: "Shift, H",
    },
    ControlMeta {
        key: "RS",
        label: "Look behind (RS)",
        about: "Right stick click: look behind you.",
        default_text: "Mouse3, C",
    },
    ControlMeta {
        key: "Camera",
        label: "Camera distance / first person",
        about: "Cycles through available third-person distances, then first person. Controller View opens the map.",
        default_text: "V",
    },
    ControlMeta {
        key: "Focus",
        label: "Focus / Special (LS+RS)",
        about: "Presses LS + RS together in one button (Focus / Special ability).",
        default_text: "CapsLock, Mouse4",
    },
    ControlMeta {
        key: "Menu",
        label: "Pause menu (Menu)",
        about: "Xbox Menu button: opens the pause menu.",
        default_text: "Esc",
    },
    ControlMeta {
        key: "View",
        label: "Map (View)",
        about: "Xbox View button: opens the map.",
        default_text: "M",
    },
    ControlMeta {
        key: "DpadUp",
        label: "Phone (D-pad Up)",
        about: "D-pad Up: open phone / menu up.",
        default_text: "Up, 1",
    },
    ControlMeta {
        key: "DpadDown",
        label: "D-pad Down",
        about: "D-pad Down: character/HUD actions / menu down.",
        default_text: "Down, 2",
    },
    ControlMeta {
        key: "DpadLeft",
        label: "Radio (D-pad Left)",
        about: "D-pad Left: radio in vehicles / menu left.",
        default_text: "Z, Left, 3",
    },
    ControlMeta {
        key: "DpadRight",
        label: "Interact / D-pad Right",
        about: "D-pad Right: interact / context actions / menu right.",
        default_text: "E, Right, 4",
    },
    ControlMeta {
        key: "RightStickMouse",
        label: "Mouse -> Right stick",
        about: "Hold to steer the analog Right Stick with your mouse (carjacking, lockpicking, fishing).",
        default_text: "Alt",
    },
    ControlMeta {
        key: "LookUp",
        label: "Right stick Up",
        about: "Push/hold the Right Stick up from keyboard (carjacking, fishing, minigames).",
        default_text: "I",
    },
    ControlMeta {
        key: "LookDown",
        label: "Right stick Down",
        about: "Push/hold the Right Stick down from keyboard (carjacking, fishing, minigames).",
        default_text: "K",
    },
    ControlMeta {
        key: "LookLeft",
        label: "Right stick Left",
        about: "Push/hold the Right Stick left from keyboard (carjacking, fishing, minigames).",
        default_text: "J",
    },
    ControlMeta {
        key: "LookRight",
        label: "Right stick Right",
        about: "Push/hold the Right Stick right from keyboard (carjacking, fishing, minigames).",
        default_text: "L",
    },
    ControlMeta {
        key: "LightLT",
        label: "Light LT (hold)",
        about: "Hold for a half pull of the left trigger, for drilling safes and similar.",
        default_text: "U",
    },
    ControlMeta {
        key: "LightRT",
        label: "Light RT (hold)",
        about: "Hold for the selected throttle while driving or a half pull of the right trigger on foot.",
        default_text: "O",
    },
    ControlMeta {
        key: "LTLess",
        label: "Light LT: softer",
        about: "While Light LT is held, eases the left trigger off.",
        default_text: "7",
    },
    ControlMeta {
        key: "LTMore",
        label: "Light LT: harder",
        about: "While Light LT is held, pulls the left trigger further.",
        default_text: "8",
    },
    ControlMeta {
        key: "RTLess",
        label: "Light RT: softer",
        about: "Ease off Light RT. While driving, tap for 2 percentage points less or hold for a gradual change.",
        default_text: "9",
    },
    ControlMeta {
        key: "RTMore",
        label: "Light RT: harder",
        about: "Increase Light RT. While driving, tap for 2 percentage points more or hold for a gradual change.",
        default_text: "0",
    },
    ControlMeta {
        key: "FullRT",
        label: "Safe: hook (full RT)",
        about: "An instant full pull of the right trigger while cracking a safe, for hooking the cable.",
        default_text: "G",
    },
    ControlMeta {
        key: "AircraftThrottleUp",
        label: "Aircraft throttle up",
        about: "Throttle up while piloting a plane or helicopter (right trigger).",
        default_text: "W",
    },
    ControlMeta {
        key: "AircraftThrottleDown",
        label: "Aircraft throttle down",
        about: "Throttle down / brake while piloting (left trigger).",
        default_text: "S",
    },
    ControlMeta {
        key: "AircraftYawLeft",
        label: "Aircraft yaw left",
        about: "Rudder left while piloting (sends Xbox X).",
        default_text: "A",
    },
    ControlMeta {
        key: "AircraftYawRight",
        label: "Aircraft yaw right",
        about: "Rudder right while piloting (sends Xbox B).",
        default_text: "D",
    },
    ControlMeta {
        key: "AircraftPitchDown",
        label: "Aircraft nose down",
        about: "Pitch forward while piloting (left stick up).",
        default_text: "Num8",
    },
    ControlMeta {
        key: "AircraftPitchUp",
        label: "Aircraft nose up",
        about: "Pitch back while piloting (left stick down).",
        default_text: "Num5",
    },
    ControlMeta {
        key: "AircraftRollLeft",
        label: "Aircraft roll left",
        about: "Roll left while piloting (left stick left).",
        default_text: "Num4",
    },
    ControlMeta {
        key: "AircraftRollRight",
        label: "Aircraft roll right",
        about: "Roll right while piloting (left stick right).",
        default_text: "Num6",
    },
    ControlMeta {
        key: "AircraftGear",
        label: "Aircraft landing gear",
        about: "Toggle the landing gear while piloting (left stick click).",
        default_text: "G",
    },
    ControlMeta {
        key: "OnFootHold",
        label: "menu.controls.on_foot.label",
        about: "menu.controls.on_foot.about",
        default_text: "none",
    },
];

/// Default PC-style `bindings.ini` contents.
pub(crate) const DEFAULT_BINDINGS: &str = "\
# Mouse & Keyboard settings and key bindings for jaxe.
# You can edit every setting and keybind live in-game via F10 -> Controls,
# or edit this file directly. Multiple keys per action are comma-separated.
# Key names: A-Z, 0-9, Mouse1..Mouse5, WheelUp, WheelDown, Shift, Ctrl, Alt,
# Space, Tab, Enter, Esc, Backspace, Up, Down, Left, Right, F1..F12, or 0xXX.
Enabled = on
MouseSensitivity = 0.0015
InvertY = off
VehicleAutoCenter = auto
MenuMouse = on
Prompts = auto
Sensitivity = 0.135
MoveUp = W
MoveDown = S
MoveLeft = A
MoveRight = D
RT = Mouse1
LT = Mouse2
A = Space, Enter
B = Ctrl, Backspace
X = R, X
Handbrake = Space
Y = F
LB = Tab
RB = Q
LS = Shift, H
RS = Mouse3, C
Focus = CapsLock, Mouse4
Menu = Esc
View = M
Camera = V
DpadUp = Up, 1
DpadDown = Down, 2
DpadLeft = Z, Left, 3
DpadRight = E, Right, 4
RightStickMouse = Alt
LookUp = I
LookDown = K
LookLeft = J
LookRight = L
LightLT = U
LightRT = O
LTLess = 7
LTMore = 8
RTLess = 9
RTMore = 0
FullRT = G
AircraftThrottleUp = W
AircraftThrottleDown = S
AircraftYawLeft = A
AircraftYawRight = D
AircraftPitchDown = Num8
AircraftPitchUp = Num5
AircraftRollLeft = Num4
AircraftRollRight = Num6
AircraftGear = G
";

/// US-QWERTY scan codes of the letters used for layout-independent controls
/// (so WASD/Q/E/F/R/V/etc. stay on the same physical keys on AZERTY/QWERTZ).
pub(super) const LETTER_POSITIONS: &[(u32, u8)] = &[
    (0x10, b'Q'),
    (0x11, b'W'),
    (0x12, b'E'),
    (0x13, b'R'),
    (0x14, b'T'),
    (0x15, b'Y'),
    (0x16, b'U'),
    (0x17, b'I'),
    (0x18, b'O'),
    (0x19, b'P'),
    (0x1E, b'A'),
    (0x1F, b'S'),
    (0x20, b'D'),
    (0x21, b'F'),
    (0x22, b'G'),
    (0x23, b'H'),
    (0x24, b'J'),
    (0x25, b'K'),
    (0x26, b'L'),
    (0x2C, b'Z'),
    (0x2D, b'X'),
    (0x2E, b'C'),
    (0x2F, b'V'),
    (0x30, b'B'),
    (0x31, b'N'),
    (0x32, b'M'),
];

pub(super) fn letter_in_layout(vk: u8, map_scan_to_vk: impl FnOnce(u32) -> u32) -> u8 {
    let Some(&(scan, _)) = LETTER_POSITIONS.iter().find(|&&(_, letter)| letter == vk) else {
        return vk;
    };
    let mapped = map_scan_to_vk(scan);
    if (1..=254).contains(&mapped) {
        mapped as u8
    } else {
        vk
    }
}

/// A US letter position takes precedence over the layout's virtual key.
pub(super) fn legacy_vk(key: &super::KeyState) -> u8 {
    LETTER_POSITIONS
        .iter()
        .find(|&&(scan, _)| scan == key.scan_code)
        .map_or(key.virtual_key, |&(_, letter)| letter)
}

/// The key name understood by older engines, plus the physical position for a letter
/// or punctuation key chosen in F10. A zero scan retains the original matching rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BoundKey {
    pub(crate) vk: u8,
    pub(super) scan: u16,
}

impl BoundKey {
    pub(crate) fn plain(vk: u8) -> Self {
        Self { vk, scan: 0 }
    }

    pub(super) fn captured(key: &super::KeyState) -> Self {
        let vk = normalize_rebind_vk(legacy_vk(key));
        let scan = u16::try_from(key.scan_code).unwrap_or_default();
        Self::with_scan(vk, scan)
    }

    fn with_scan(vk: u8, scan: u16) -> Self {
        // Letters and OEM punctuation can trade places. Keep modifier pairs, mouse
        // buttons, the wheel and numpad keys on their existing virtual-key paths.
        if vk.is_ascii_uppercase() || matches!(vk, 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2) {
            Self { vk, scan }
        } else {
            Self::plain(vk)
        }
    }

    /// Two exact bindings overlap only at the same position.
    pub(super) fn overlaps(self, other: Self) -> bool {
        if self.scan != 0 && other.scan != 0 {
            self.scan == other.scan
        } else {
            self.vk == other.vk
        }
    }

    fn in_layout(self, map: impl FnOnce(u32) -> u32) -> u8 {
        if self.scan == 0 {
            let printed = letter_in_layout(self.vk, map);
            // Plain letters retain their historical label when that position has no letter.
            return if self.vk.is_ascii_uppercase() && !printed.is_ascii_uppercase() {
                self.vk
            } else {
                printed
            };
        }
        let vk = map(u32::from(self.scan));
        if (1..=254).contains(&vk) { vk as u8 } else { self.vk }
    }
}

/// Whether `vk` names a mouse button (`Mouse1`..`Mouse5` are Windows VK 1, 2, 4, 5, 6).
pub(super) fn is_mouse_button(vk: u8) -> bool {
    matches!(vk, 1..=6)
}

/// Normalizes left/right modifier keys captured during rebinding to generic
/// `Shift`/`Ctrl`/`Alt` so either side works cleanly.
pub(crate) fn normalize_rebind_vk(vk: u8) -> u8 {
    match vk {
        0xA0 | 0xA1 => 0x10, // Shift
        0xA2 | 0xA3 => 0x11, // Ctrl
        0xA4 | 0xA5 => 0x12, // Alt
        _ => vk,
    }
}

/// Formats a virtual key or pseudo-key into its `bindings.ini` name.
pub(crate) fn vk_name(vk: u8) -> String {
    match vk {
        1 => "Mouse1".to_owned(),
        2 => "Mouse2".to_owned(),
        4 => "Mouse3".to_owned(),
        5 => "Mouse4".to_owned(),
        6 => "Mouse5".to_owned(),
        WHEEL_UP => "WheelUp".to_owned(),
        WHEEL_DOWN => "WheelDown".to_owned(),
        8 => "Backspace".to_owned(),
        9 => "Tab".to_owned(),
        13 => "Enter".to_owned(),
        16 | 0xA0 | 0xA1 => "Shift".to_owned(),
        17 | 0xA2 | 0xA3 => "Ctrl".to_owned(),
        18 | 0xA4 | 0xA5 => "Alt".to_owned(),
        20 => "CapsLock".to_owned(),
        27 => "Esc".to_owned(),
        32 => "Space".to_owned(),
        33 => "PageUp".to_owned(),
        34 => "PageDown".to_owned(),
        35 => "End".to_owned(),
        36 => "Home".to_owned(),
        37 => "Left".to_owned(),
        38 => "Up".to_owned(),
        39 => "Right".to_owned(),
        40 => "Down".to_owned(),
        45 => "Insert".to_owned(),
        46 => "Delete".to_owned(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
        b'A'..=b'Z' | b'0'..=b'9' => (vk as char).to_string(),
        other => format!("0x{other:02X}"),
    }
}

/// Resolve the label only for display. In particular a letter outside the US letter
/// rows must not be translated a second time via the position of its fallback letter.
fn printed_vk(key: BoundKey) -> u8 {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VSC_TO_VK, MapVirtualKeyW};
    // SAFETY: plain query of the calling thread's keyboard layout.
    key.in_layout(|scan| unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK) })
}

fn printed_name(vk: u8) -> String {
    match vk {
        0xBC => ",".to_owned(),
        _ => vk_name(vk),
    }
}

/// The keys as F10 shows them, printed the way the player's keyboard prints them.
pub(crate) fn key_text(keys: &[BoundKey]) -> String {
    let names: Vec<_> = keys.iter().map(|&key| printed_name(printed_vk(key))).collect();
    names.join(", ")
}

#[test]
fn key_names_in_f10_are_the_printed_letters() {
    let us: [u8; 26] = std::array::from_fn(|i| b'A' + i as u8);
    let layout = |swaps: &[(u8, u8)]| {
        let mut map = us;
        for &(place, letter) in swaps {
            map[usize::from(place - b'A')] = letter;
        }
        map
    };
    let qwertz = layout(&[(b'Y', b'Z'), (b'Z', b'Y')]);
    let azerty = layout(&[(b'Q', b'A'), (b'A', b'Q'), (b'W', b'Z'), (b'Z', b'W'), (b'M', 0xBC)]);
    let show = |keys: &[u8], map: &[u8; 26]| {
        keys.iter().map(|&vk| {
            let key = BoundKey::plain(vk);
            printed_name(key.in_layout(|_| u32::from(map[usize::from(vk - b'A')])))
        }).collect::<Vec<_>>()
    };
    assert_eq!(show(b"WASDYZ", &us), ["W", "A", "S", "D", "Y", "Z"]);
    assert_eq!(show(b"YZF", &qwertz), ["Z", "Y", "F"]);
    assert_eq!(show(b"WASDM", &azerty), ["Z", "Q", "S", "D", "M"]);
    assert_eq!(show(&[32, 1, 0x64, b'1'], &azerty), ["Space", "Mouse1", "Num4", "1"]);
    let azerty = |scan| match scan {
        0x32 => 0xBC,
        0x27 => u32::from(b'M'),
        _ => 0,
    };
    let b = parse("Y = M # jaxe-scan M:32\nX = M # jaxe-scan M:27").unwrap();
    let label = |name| printed_name(b.bound_keys(name)[0].in_layout(azerty));
    assert_eq!(label("Y"), ",");
    assert_eq!(label("X"), "M");
    // On a US keyboard the comma is outside the letter rows. Its position also survives
    // switching to a layout with another key at that position.
    let mut b = Bindings::default();
    let comma = super::message_key(0xBC, 0x33 << 16);
    b.set_bound_keys("Y", vec![BoundKey::captured(&comma)]);
    let b = parse(&b.to_ini()).unwrap();
    assert!(super::native_mouse::presses(&b, "Y", super::message_key(0xBE, 0x33 << 16)));
    assert!(!super::native_mouse::presses(&b, "Y", super::message_key(0xBC, 0x32 << 16)));
}

/// Mouse buttons the window's message loop has seen down, one bit per VK.
static LATCHED: AtomicU32 = AtomicU32::new(0);
/// Set while `F10 -> Controls` is listening for the next key/mouse/wheel press.
static CAPTURING_REBIND: AtomicBool = AtomicBool::new(false);
/// Pending mouse button or scroll wheel VK captured for `F10 -> Controls` rebinding.
static REBIND_MOUSE_VK: AtomicU8 = AtomicU8::new(0);

/// Lock-free hot-path caches synced on boot and inside `mnk::update` so
/// per-frame camera/UI hooks and high-polling mouse messages never touch
/// `store()`'s `Mutex` or the Windows environment lock.
static FAST_INIT: AtomicBool = AtomicBool::new(false);
static FAST_ENABLED: AtomicBool = AtomicBool::new(true);
static FAST_SENS_BITS: AtomicU32 = AtomicU32::new(DEFAULT_NATIVE_SENS.to_bits());
static FAST_INVERT_Y: AtomicBool = AtomicBool::new(false);
static FAST_MENU_MOUSE: AtomicBool = AtomicBool::new(true);

pub(crate) fn set_capturing_rebind(capturing: bool) {
    CAPTURING_REBIND.store(capturing, Ordering::Relaxed);
    if !capturing {
        REBIND_MOUSE_VK.store(0, Ordering::Relaxed);
    }
}

pub(crate) fn capturing_rebind() -> bool {
    CAPTURING_REBIND.load(Ordering::Relaxed)
}

pub(crate) fn take_rebind_mouse_vk() -> Option<u8> {
    match REBIND_MOUSE_VK.swap(0, Ordering::Relaxed) {
        0 => None,
        vk => Some(vk),
    }
}

fn latched(vk: u8) -> bool {
    LATCHED.load(Ordering::Relaxed) & (1 << vk) != 0
}

/// Forgets buttons that are up although no message said so: let go outside the window.
pub(super) fn forget_released_buttons() {
    for vk in [1, 2, 4, 5, 6] {
        if !button_down(vk) {
            LATCHED.fetch_and(!(1 << vk), Ordering::Relaxed);
        }
    }
}

pub(crate) fn forget_buttons() {
    LATCHED.store(0, Ordering::Relaxed);
    forget_taps();
    forget_clicks();
}

/// Maximum time in microseconds to keep a tap from its first observation through delivery.
const TAP_US: u64 = 100_000;
/// Microseconds a press polls saw may be ahead of its window message.
const LATE_MESSAGE_US: u64 = 500_000;

/// Keeps short presses until the title has read them. The title reads once per input update and
/// we poll every 8 ms, so a tap can fall between two reads, or even between two polls, which
/// only its window messages show. Times are [`super::now`]'s.
struct Taps {
    taps: Vec<Tap>,
    /// Presses polls saw first: the messages of these start no second press.
    early: Vec<(u8, u64)>,
    /// What the last poll found down, one bit per key.
    down: [u64; 4],
}

struct Tap {
    vk: u8,
    pressed: u64,
    released: bool,
    /// When a poll first passed it on.
    published: Option<u64>,
}

impl Taps {
    const fn new() -> Self {
        Self {
            taps: Vec::new(),
            early: Vec::new(),
            down: [0; 4],
        }
    }

    fn push(&mut self, vk: u8, pressed: u64) {
        if self.taps.len() == 8 {
            self.taps.remove(0);
        }
        self.taps.push(Tap {
            vk,
            pressed,
            released: false,
            published: None,
        });
    }

    /// Polls saw a press of `vk`: its message is still to come.
    fn polled_first(&mut self, vk: u8, now: u64) {
        self.early.retain(|&(_, seen)| now.saturating_sub(seen) <= LATE_MESSAGE_US);
        self.early.push((vk, now));
    }

    fn event(&mut self, vk: u8, down: bool, now: u64) {
        if !down {
            if let Some(tap) = self.taps.iter_mut().rev().find(|t| t.vk == vk && !t.released) {
                tap.released = true;
            }
        } else if let Some(i) = self.early.iter().position(|&(k, _)| k == vk) {
            let (_, seen) = self.early.swap_remove(i);
            if now.saturating_sub(seen) > LATE_MESSAGE_US {
                self.push(vk, now);
            }
        } else {
            self.push(vk, now);
        }
    }

    /// Adds to `keys`, those down now, the presses the title has not read yet. `delivered` is
    /// the time of the newest reading it took.
    fn poll(&mut self, keys: &mut Vec<u8>, now: u64, delivered: u64) {
        let mut down = [0; 4];
        for &vk in keys.iter().filter(|&&vk| keeps_taps(vk)) {
            let (word, bit) = (usize::from(vk / 64), 1u64 << (vk % 64));
            down[word] |= bit;
            if self.down[word] & bit == 0 && !self.taps.iter().any(|t| t.vk == vk) {
                self.push(vk, now);
                self.polled_first(vk, now);
            }
        }
        self.down = down;
        self.taps.retain_mut(|tap| {
            // The first poll may itself be late. Publishing must not restart the timeout.
            if now.saturating_sub(tap.pressed) >= TAP_US {
                return false;
            }
            let held = keys.contains(&tap.vk);
            match tap.published {
                Some(at) if delivered >= at => return false,
                Some(_) => {}
                None if held || tap.released => tap.published = Some(now),
                // Up already, with its message in flight.
                None => return true,
            }
            if !held {
                keys.push(tap.vk);
            }
            true
        });
    }

    fn forget(&mut self) {
        *self = Self::new();
    }
}

static TAPS: Mutex<Taps> = Mutex::new(Taps::new());
/// The same for the mouse's buttons, while play has the mouse.
static CLICKS: Mutex<Taps> = Mutex::new(Taps::new());

fn lock_taps(taps: &'static Mutex<Taps>) -> std::sync::MutexGuard<'static, Taps> {
    taps.lock().unwrap_or_else(|e| e.into_inner())
}

/// Menu shortcuts, system keys and modifier pairs stay on their native path.
fn keeps_taps(vk: u8) -> bool {
    !matches!(vk, 0 | 3 | 7 | 0x10..=0x12 | 0x1b | 0x5b..=0x5d | 0x70..=0x87 | 0xa0..=0xa5)
}

/// A mouse button's window message in play. Without the mouse a click is the menu's, or only
/// takes the mouse back.
fn note_click(vk: u8, down: bool) {
    if super::native_mouse::mouse_captured()
        && !capturing_rebind()
        && !crate::settings::menu_open()
        && !jaxe_gpu::pipeline::holding_input()
    {
        lock_taps(&CLICKS).event(vk, down, super::now());
        if down && current().camera.contains(&BoundKey::plain(vk)) {
            crate::firstperson::camera_press();
        }
    }
}

/// The mouse buttons, one bit per VK, held or clicked and not read by the title yet. A button
/// in `ignored` took the mouse and does not act.
pub(super) fn take_clicks(ignored: impl Fn(u8) -> bool) -> u32 {
    let now = super::now();
    let mut clicks = lock_taps(&CLICKS);
    let mut held = Vec::new();
    for vk in [1, 2, 4, 5, 6] {
        if button_down(vk) || latched(vk) {
            if !ignored(vk) {
                held.push(vk);
            } else if !clicks.early.iter().any(|e| e.0 == vk) {
                clicks.polled_first(vk, now);
            }
        }
    }
    clicks.poll(&mut held, now, super::native_mouse::pad_delivered());
    held.into_iter().fold(0, |all, vk| all | 1 << vk)
}

pub(super) fn forget_clicks() {
    lock_taps(&CLICKS).forget();
}

pub(crate) fn note_key(vk: u8, down: bool, repeated: bool) {
    if repeated
        || !keeps_taps(vk)
        || is_mouse_button(vk)
        || capturing_rebind()
        || crate::settings::menu_open()
        || jaxe_gpu::pipeline::holding_input()
    {
        return;
    }
    lock_taps(&TAPS).event(vk, down, super::now());
}

pub(super) fn take_taps(keys: &mut Vec<u8>) {
    if capturing_rebind() || crate::settings::menu_open() || jaxe_gpu::pipeline::holding_input() {
        forget_taps();
        return;
    }
    lock_taps(&TAPS).poll(keys, super::now(), super::native_mouse::pad_delivered());
}

pub(super) fn forget_taps() {
    lock_taps(&TAPS).forget();
}

/// How many presses a title sees that reads every `frame` microseconds, and for how long, of a
/// key pressed at each `(time, length)`. Its messages come `late`, or are handled once a frame.
#[cfg(test)]
fn title_sees(key: &[(u64, u64)], frame: u64, late: u64, per_frame: bool) -> (u32, u64) {
    const POLL: u64 = 8_000;
    let mut taps = Taps::new();
    let mut reading = (0, false);
    let (mut delivered, mut was, mut presses, mut seen) = (0, false, 0, 0);
    let edges = |&(at, length)| [(at + late, true), (at + length + late, false)];
    let mut messages: Vec<_> = key.iter().flat_map(edges).collect();
    let end = messages.last().unwrap().0;
    for now in (1_000..end + 400_000).step_by(100) {
        while let Some(&(time, down)) = messages.first()
            && now >= time
            && (!per_frame || now % frame < 100)
        {
            taps.event(b'X', down, now);
            messages.remove(0);
        }
        if now % POLL == 0 {
            let mut keys = Vec::new();
            if key.iter().any(|&(at, length)| (at..at + length).contains(&now)) {
                keys.push(b'X');
            }
            taps.poll(&mut keys, now, delivered);
            // A reading is made when the state changes.
            if keys.contains(&b'X') != reading.1 {
                reading = (now, keys.contains(&b'X'));
            }
        }
        if now % frame < 100 {
            delivered = delivered.max(reading.0);
            presses += u32::from(reading.1 && !was);
            seen += u64::from(reading.1) * frame;
            was = reading.1;
        }
    }
    (presses, seen)
}

#[test]
fn a_tap_of_any_length_is_read_once_and_a_hold_is_not_repeated_or_prolonged() {
    for frame in [8_300, 16_700, 33_300, 50_000] {
        for at in (200_000..250_000).step_by(1_700) {
            for (late, per_frame) in [(0, false), (3_000, false), (0, true), (20_000, true)] {
                for length in [2_000, 5_000, 12_000, 30_000, 90_000, 300_000] {
                    let (presses, seen) = title_sees(&[(at, length)], frame, late, per_frame);
                    let case = format!("{length} us at {at}, frame {frame}, {late} {per_frame}");
                    assert_eq!(presses, 1, "{case}");
                    assert!(seen <= length + 2 * frame, "{case}: seen {seen}");
                }
                // Two quick presses are never three, and two when frames are short enough.
                let twice = [(at, 12_000), (at + 72_000, 12_000)];
                let (presses, _) = title_sees(&twice, frame, late, per_frame);
                assert!(presses <= 2, "twice at {at}, frame {frame}, {late} {per_frame}");
                if frame <= 16_700 {
                    assert_eq!(presses, 2, "twice at {at}, frame {frame}, {late} {per_frame}");
                }
            }
        }
    }
}

#[test]
fn a_delayed_first_poll_does_not_restart_the_tap_timeout() {
    let mut taps = Taps::new();
    taps.event(b'X', true, 1_000);
    taps.event(b'X', false, 2_000);
    let mut keys = Vec::new();
    taps.poll(&mut keys, 91_000, 0);
    assert_eq!(keys, b"X");
    keys.clear();
    taps.poll(&mut keys, 103_000, 0);
    assert!(keys.is_empty(), "the original tap timeout elapsed");

    // Expiring a queued tap must never release a key that is still physically held.
    keys.push(b'X');
    taps.poll(&mut keys, 110_000, 0);
    taps.poll(&mut keys, 220_000, 0);
    assert_eq!(keys, b"X");
}

#[test]
fn a_press_the_title_never_reads_expires() {
    let mut taps = Taps::new();
    let mut polled = |now, down: &[u8]| {
        let mut keys = down.to_vec();
        taps.poll(&mut keys, now, 0);
        keys
    };
    assert_eq!(polled(1_000, b"X"), *b"X");
    assert_eq!(polled(9_000, b""), *b"X");
    assert_eq!(polled(102_000, b""), *b"");
    // One no poll came for in time never starts.
    taps.event(b'B', true, 200_000);
    taps.event(b'B', false, 201_000);
    let mut keys = Vec::new();
    taps.poll(&mut keys, 302_000, 0);
    assert!(keys.is_empty());
}

pub(crate) fn note_button(message: u32, wparam: usize) -> bool {
    let (vk, held) = match message {
        wm::WM_LBUTTONDOWN => (1u8, true),
        wm::WM_LBUTTONUP => (1u8, false),
        wm::WM_RBUTTONDOWN => (2, true),
        wm::WM_RBUTTONUP => (2, false),
        wm::WM_MBUTTONDOWN => (4, true),
        wm::WM_MBUTTONUP => (4, false),
        wm::WM_XBUTTONDOWN | wm::WM_XBUTTONUP => {
            let which = ((wparam >> 16) & 0xffff) as u16;
            (
                if which == 2 { 6 } else { 5 },
                message == wm::WM_XBUTTONDOWN,
            )
        }
        _ => return false,
    };
    if held {
        super::prompts::mouse_input();
        LATCHED.fetch_or(1 << vk, Ordering::Relaxed);
        if CAPTURING_REBIND.load(Ordering::Relaxed) {
            REBIND_MOUSE_VK.store(vk, Ordering::Relaxed);
        }
    } else {
        LATCHED.fetch_and(!(1 << vk), Ordering::Relaxed);
    }
    note_click(vk, held);
    true
}

const BUTTONS: &[(&str, u32)] = &[
    ("A", A),
    ("B", B),
    ("X", X),
    ("Y", Y),
    ("LB", LEFT_SHOULDER),
    ("RB", RIGHT_SHOULDER),
    ("LS", LEFT_STICK),
    ("RS", RIGHT_STICK),
    ("Menu", MENU),
    ("View", VIEW),
    ("DpadUp", UP),
    ("DpadDown", DOWN),
    ("DpadLeft", LEFT),
    ("DpadRight", RIGHT),
];

/// Triggers, left stick, right stick (`AXES` index order).
const AXES: [&str; 10] = [
    "LT",
    "RT",
    "MoveLeft",
    "MoveRight",
    "MoveDown",
    "MoveUp",
    "LookLeft",
    "LookRight",
    "LookDown",
    "LookUp",
];

/// The partial-trigger controls ([`super::analog`]) and their default keys, in the
/// order of [`Bindings::analog`].
const ANALOG: [(&str, u8); 7] = [
    ("LightLT", b'U'),
    ("LightRT", b'O'),
    ("LTLess", b'7'),
    ("LTMore", b'8'),
    ("RTLess", b'9'),
    ("RTMore", b'0'),
    ("FullRT", b'G'),
];

/// The aircraft controls and their default keys, in the order of [`Bindings::aircraft`] and the
/// `AC_*` indices. They act only at a plane's or helicopter's controls (`native_mouse`).
pub(super) const AIRCRAFT: [(&str, &[u8]); 9] = [
    ("AircraftThrottleUp", b"W"),
    ("AircraftThrottleDown", b"S"),
    ("AircraftYawLeft", b"A"),
    ("AircraftYawRight", b"D"),
    ("AircraftPitchDown", &[0x68]), // Num8
    ("AircraftPitchUp", &[0x65]),   // Num5
    ("AircraftRollLeft", &[0x64]),  // Num4
    ("AircraftRollRight", &[0x66]), // Num6
    ("AircraftGear", b"G"),
];
pub(super) const AC_THROTTLE_UP: usize = 0;
pub(super) const AC_THROTTLE_DOWN: usize = 1;
pub(super) const AC_YAW_LEFT: usize = 2;
pub(super) const AC_YAW_RIGHT: usize = 3;
pub(super) const AC_PITCH_DOWN: usize = 4;
pub(super) const AC_PITCH_UP: usize = 5;
pub(super) const AC_ROLL_LEFT: usize = 6;
pub(super) const AC_ROLL_RIGHT: usize = 7;
pub(super) const AC_GEAR: usize = 8;

pub(crate) const WHEEL_UP: u8 = 0x0E;
pub(crate) const WHEEL_DOWN: u8 = 0x0F;
const WHEEL_DELTA: i32 = 120;
const WHEEL_PULSE_MS: u64 = 70;
const WHEEL_GAP_MS: u64 = 40;
const WHEEL_QUEUE_MAX: usize = 16;

#[derive(Default)]
pub(super) struct Wheel {
    rest: i32,
    queue: std::collections::VecDeque<u8>,
    now: Option<(u8, u64)>,
    free_at: u64,
}

impl Wheel {
    /// Queues what `delta` completes, and returns its direction when that is a notch or more.
    pub(super) fn scroll(&mut self, delta: i32) -> Option<u8> {
        if delta != 0 && self.rest != 0 && (delta < 0) != (self.rest < 0) {
            self.rest = 0;
        }
        self.rest = self.rest.saturating_add(delta);
        let key = if self.rest > 0 { WHEEL_UP } else { WHEEL_DOWN };
        let n = (self.rest / WHEEL_DELTA).unsigned_abs() as usize;
        self.rest %= WHEEL_DELTA;
        for _ in 0..n {
            if self.queue.len() < WHEEL_QUEUE_MAX {
                self.queue.push_back(key);
            }
        }
        (n > 0).then_some(key)
    }

    pub(super) fn pending(&self) -> bool {
        self.now.is_some() || !self.queue.is_empty()
    }

    pub(super) fn poll(&mut self, ms: u64) -> Option<u8> {
        if let Some((key, until)) = self.now {
            if ms < until {
                return Some(key);
            }
            self.now = None;
            // A late poll sees the release itself: the next notch waits for
            // a later poll, or it would merge into this press.
            self.free_at = (until + WHEEL_GAP_MS).max(ms + 1);
        }
        if ms >= self.free_at
            && let Some(key) = self.queue.pop_front()
        {
            self.now = Some((key, ms + WHEEL_PULSE_MS));
            return Some(key);
        }
        None
    }
}

fn wheel() -> std::sync::MutexGuard<'static, Wheel> {
    static WHEEL: OnceLock<Mutex<Wheel>> = OnceLock::new();
    WHEEL
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn wheel_scroll(hwnd: HWND, delta: i32) {
    if CAPTURING_REBIND.load(Ordering::Relaxed) && delta != 0 {
        REBIND_MOUSE_VK.store(
            if delta > 0 { WHEEL_UP } else { WHEEL_DOWN },
            Ordering::Relaxed,
        );
        return;
    }
    // SAFETY: plain foreground window query.
    if enabled() && !crate::settings::menu_open() && unsafe { wm::GetForegroundWindow() } == hwnd {
        // First-person sights consume raw deltas. Do not replay them as zoom later.
        if crate::firstperson::on() && super::native_mouse::mouse_captured()
            && !current().uses_wheel() && !crate::mousehook::is_script_camera_active()
        {
            return;
        }
        scroll_in_play(delta);
    }
}

fn scroll_in_play(delta: i32) {
    let notch = wheel().scroll(delta);
    if let Some(key) = notch
        && super::native_mouse::mouse_captured()
        && !super::native_mouse::cached_radial_wheel_active()
        && current().camera.contains(&BoundKey::plain(key))
    {
        crate::firstperson::camera_press();
    }
}

pub(super) fn poll_wheel_key() -> Option<u8> {
    static START: OnceLock<Instant> = OnceLock::new();
    let now = Instant::now();
    let ms = now.duration_since(*START.get_or_init(|| now)).as_millis() as u64;
    wheel().poll(ms)
}

#[cfg(test)]
pub(super) fn queue_wheel(delta: i32) {
    scroll_in_play(delta);
}

pub(super) fn clear_wheel() {
    *wheel() = Wheel::default();
}

/// Whether the button window messages call `vk` is down now. `GetAsyncKeyState` names the
/// physical buttons and messages the logical ones, which differ with swapped buttons.
pub(super) fn button_down(vk: u8) -> bool {
    let physical = match vk {
        1 if buttons_swapped() => 2,
        2 if buttons_swapped() => 1,
        _ => vk,
    };
    physical_button_down(physical)
}

#[cfg(not(test))]
fn buttons_swapped() -> bool {
    // SAFETY: plain system setting query.
    unsafe { wm::GetSystemMetrics(wm::SM_SWAPBUTTON) != 0 }
}

#[cfg(not(test))]
fn physical_button_down(vk: u8) -> bool {
    // SAFETY: plain virtual-key query.
    (unsafe { GetAsyncKeyState(i32::from(vk)) }) < 0
}

/// The mouse in tests: whether its buttons are swapped, and one bit per physical button down.
#[cfg(test)]
pub(super) static TEST_MOUSE: (AtomicBool, AtomicU32) =
    (AtomicBool::new(false), AtomicU32::new(0));

#[cfg(test)]
fn buttons_swapped() -> bool {
    TEST_MOUSE.0.load(Ordering::Relaxed)
}

#[cfg(test)]
fn physical_button_down(vk: u8) -> bool {
    TEST_MOUSE.1.load(Ordering::Relaxed) & (1 << vk) != 0
}

#[test]
fn one_click_is_one_button_with_swapped_and_unswapped_mouse_buttons() {
    const NAME: &str = concat!(
        "modules::gameinput::mnk::",
        "one_click_is_one_button_with_swapped_and_unswapped_mouse_buttons"
    );
    if alone(NAME, None, &[]).is_none() {
        return;
    }
    let held = || [1, 2, 4].map(|vk| mouse_or_wheel_held(vk, None, false, false, false));
    // Physical button, the message Windows sends for it, the bindings' Mouse1, Mouse2, Mouse3.
    for (swapped, physical, down, up, expected) in [
        (false, 1, wm::WM_LBUTTONDOWN, wm::WM_LBUTTONUP, [true, false, false]),
        (false, 2, wm::WM_RBUTTONDOWN, wm::WM_RBUTTONUP, [false, true, false]),
        (true, 1, wm::WM_RBUTTONDOWN, wm::WM_RBUTTONUP, [false, true, false]),
        (true, 2, wm::WM_LBUTTONDOWN, wm::WM_LBUTTONUP, [true, false, false]),
        (true, 4, wm::WM_MBUTTONDOWN, wm::WM_MBUTTONUP, [false, false, true]),
    ] {
        TEST_MOUSE.0.store(swapped, Ordering::Relaxed);
        TEST_MOUSE.1.store(1 << physical, Ordering::Relaxed);
        assert_eq!(held(), expected, "polled, {physical} swapped={swapped}");
        note_button(down, 0);
        assert_eq!(held(), expected, "and with its message, {physical} swapped={swapped}");
        TEST_MOUSE.1.store(0, Ordering::Relaxed);
        note_button(up, 0);
        assert_eq!(held(), [false; 3]);
    }
}

pub(super) fn mouse_or_wheel_held(
    vk: u8,
    wheel_key: Option<u8>,
    swallow_lmb: bool,
    swallow_rmb: bool,
    swallow_mmb: bool,
) -> bool {
    match vk {
        WHEEL_UP | WHEEL_DOWN => wheel_key == Some(vk),
        1 => !swallow_lmb && (button_down(1) || latched(1)),
        2 => !swallow_rmb && (button_down(2) || latched(2)),
        4 => !swallow_mmb && (button_down(4) || latched(4)),
        5 | 6 => button_down(vk) || latched(vk),
        _ => false,
    }
}

/// Vehicle camera auto-center behavior while driving.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AutoCenterMode {
    /// Hold camera steady for the selected delay after mouse movement, then auto-center
    /// smoothly (PC behavior).
    #[default]
    Auto,
    /// Always auto-center immediately (stock console behavior).
    On,
    /// Never auto-center (pure manual mouse camera).
    Off,
}

impl AutoCenterMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    pub(crate) fn display_label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    pub(crate) fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::On,
            2 => Self::Off,
            _ => Self::Auto,
        }
    }

    pub(crate) fn to_index(self) -> usize {
        match self {
            Self::Auto => 0,
            Self::On => 1,
            Self::Off => 2,
        }
    }

    pub(crate) fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "auto" | "delay" | "pc" => Some(Self::Auto),
            "1" | "on" | "true" | "yes" => Some(Self::On),
            "0" | "off" | "false" | "no" => Some(Self::Off),
            _ => None,
        }
    }
}

/// Which HUD/menu button icons to display (applied at startup).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PromptMode {
    /// The icons of the input device used last.
    #[default]
    Auto,
    /// Always show keyboard & mouse keycaps.
    Keyboard,
    /// Always keep the title's stock Xbox button icons.
    Xbox,
}

impl PromptMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Keyboard => "keyboard",
            Self::Xbox => "xbox",
        }
    }

    pub(crate) fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::Keyboard,
            2 => Self::Xbox,
            _ => Self::Auto,
        }
    }

    pub(crate) fn to_index(self) -> usize {
        match self {
            Self::Auto => 0,
            Self::Keyboard => 1,
            Self::Xbox => 2,
        }
    }

    fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "keyboard" | "keys" | "mnk" | "pc" => Some(Self::Keyboard),
            "xbox" | "gamepad" | "controller" | "off" => Some(Self::Xbox),
            _ => None,
        }
    }
}

pub(crate) const LIGHT_RT_STARTS: &[u8] = &[
    5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95, 100,
];

#[derive(Clone, Debug)]
pub(crate) struct Bindings {
    pub(crate) enabled: bool,
    pub(crate) mouse_sensitivity: f32,
    pub(crate) invert_y: bool,
    pub(crate) vehicle_auto_center: AutoCenterMode,
    pub(crate) light_rt_start: u8,
    pub(crate) menu_mouse: bool,
    pub(crate) prompts: PromptMode,
    pub(crate) sensitivity: f32,
    pub(crate) buttons: Vec<(BoundKey, u32)>,
    pub(crate) axes: [Vec<BoundKey>; 10],
    /// Keys bound to vehicle handbrake (sends Xbox A while in the driver seat).
    pub(crate) handbrake: Vec<BoundKey>,
    /// Keys bound to Focus / Special ability (sends Xbox LS + RS simultaneously).
    pub(crate) focus: Vec<BoundKey>,
    /// Modifier key(s) held to steer the analog Right Stick with the mouse.
    pub(crate) right_stick_mouse: Vec<BoundKey>,
    /// Temporarily use on-foot bindings in the driver seat. Unbound unless the player opts in.
    pub(crate) on_foot_hold: Vec<BoundKey>,
    /// Keys that cycle the camera distances and first person (`crate::firstperson::camera`).
    pub(crate) camera: Vec<BoundKey>,
    /// Keys of the partial-trigger controls, in [`ANALOG`]'s order.
    pub(crate) analog: [Vec<BoundKey>; 7],
    /// Keys of the aircraft controls, in [`AIRCRAFT`]'s order.
    pub(crate) aircraft: [Vec<BoundKey>; AIRCRAFT.len()],
}

impl Default for Bindings {
    fn default() -> Self {
        parse(DEFAULT_BINDINGS).expect("built-in default bindings are valid")
    }
}

impl Bindings {
    pub(crate) fn reset_action(&mut self, key: &str) {
        self.set_keys_for(key, Self::default().keys_for(key));
    }

    /// Intentional overlaps in the built-in layout and controls used in
    /// separate vehicle contexts do not need a conflict warning.
    pub(crate) fn conflicts(&self, key: &str) -> Vec<(BoundKey, usize)> {
        fn context(name: &str) -> u8 {
            if name.starts_with("Aircraft") {
                return 4;
            }
            match name {
                "Handbrake" | "LightLT" | "LTMore" | "LTLess" | "FullRT" => 2,
                "OnFootHold" | "Focus" => 1,
                "Camera" | "Menu" | "View" | "DpadUp" | "DpadDown" | "DpadLeft" | "DpadRight" => 7,
                _ => 3,
            }
        }
        let keys = self.bound_keys(key);
        static DEFAULTS: OnceLock<Bindings> = OnceLock::new();
        let defaults = DEFAULTS.get_or_init(Self::default);
        let original = defaults.keys_for(key);
        let mut found = Vec::new();
        for (i, other) in CONTROLS.iter().enumerate() {
            if key == other.key || context(key) & context(other.key) == 0 {
                continue;
            }
            for bound in self.bound_keys(other.key) {
                if keys.iter().any(|k| k.overlaps(bound))
                    && !(original.contains(&bound.vk) && defaults.keys_for(other.key).contains(&bound.vk))
                {
                    found.push((bound, i));
                }
            }
        }
        found
    }

    /// An explicit binding always takes precedence over vehicle radio scrolling.
    pub(super) fn uses_wheel(&self) -> bool {
        let wheel = |key: &BoundKey| matches!(key.vk, WHEEL_UP | WHEEL_DOWN);
        self.buttons.iter().any(|(key, _)| wheel(key))
            || self.axes.iter().chain(&self.analog).flatten().any(wheel)
            || [
                &self.handbrake,
                &self.focus,
                &self.right_stick_mouse,
                &self.on_foot_hold,
                &self.camera,
            ]
            .into_iter()
            .flatten()
            .any(wheel)
    }

    /// Plain file tokens, for defaults and migrations. Use bound_keys for matching.
    pub(crate) fn keys_for(&self, name: &str) -> Vec<u8> {
        self.bound_keys(name).into_iter().map(|key| key.vk).collect()
    }

    fn printed_keys(&self, name: &str) -> Vec<u8> {
        self.bound_keys(name).into_iter().map(printed_vk).collect()
    }

    /// Full bindings for a named control, including any exact positions.
    pub(crate) fn bound_keys(&self, name: &str) -> Vec<BoundKey> {
        if name.eq_ignore_ascii_case("Handbrake") {
            return self.handbrake.clone();
        }
        if name.eq_ignore_ascii_case("Focus") {
            return self.focus.clone();
        }
        if name.eq_ignore_ascii_case("Camera") {
            return self.camera.clone();
        }
        if name.eq_ignore_ascii_case("RightStickMouse") {
            return self.right_stick_mouse.clone();
        }
        if name.eq_ignore_ascii_case("OnFootHold") {
            return self.on_foot_hold.clone();
        }
        if let Some((_, bit)) = BUTTONS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            return self
                .buttons
                .iter()
                .filter(|&&(_, b)| b == *bit)
                .map(|&(vk, _)| vk)
                .collect();
        }
        if let Some(i) = AXES.iter().position(|n| n.eq_ignore_ascii_case(name)) {
            return self.axes[i].clone();
        }
        if let Some(i) = ANALOG.iter().position(|(n, _)| n.eq_ignore_ascii_case(name)) {
            return self.analog[i].clone();
        }
        if let Some(i) = AIRCRAFT.iter().position(|(n, _)| n.eq_ignore_ascii_case(name)) {
            return self.aircraft[i].clone();
        }
        Vec::new()
    }

    /// Replaces the keys bound to a named control.
    pub(crate) fn set_keys_for(&mut self, name: &str, keys: Vec<u8>) -> bool {
        self.set_bound_keys(name, keys.into_iter().map(BoundKey::plain).collect())
    }

    fn set_bound_keys(&mut self, name: &str, keys: Vec<BoundKey>) -> bool {
        if name.eq_ignore_ascii_case("Handbrake") {
            self.handbrake = keys;
            return true;
        }
        if name.eq_ignore_ascii_case("Focus") {
            self.focus = keys;
            return true;
        }
        if name.eq_ignore_ascii_case("Camera") {
            self.camera = keys;
            return true;
        }
        if name.eq_ignore_ascii_case("RightStickMouse") {
            self.right_stick_mouse = keys;
            return true;
        }
        if name.eq_ignore_ascii_case("OnFootHold") {
            self.on_foot_hold = keys;
            return true;
        }
        if let Some((_, bit)) = BUTTONS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            self.buttons.retain(|&(_, b)| b != *bit);
            for vk in keys {
                self.buttons.push((vk, *bit));
            }
            return true;
        }
        if let Some(i) = AXES.iter().position(|n| n.eq_ignore_ascii_case(name)) {
            self.axes[i] = keys;
            return true;
        }
        if let Some(i) = ANALOG.iter().position(|(n, _)| n.eq_ignore_ascii_case(name)) {
            self.analog[i] = keys;
            return true;
        }
        if let Some(i) = AIRCRAFT.iter().position(|(n, _)| n.eq_ignore_ascii_case(name)) {
            self.aircraft[i] = keys;
            return true;
        }
        false
    }

    /// Serializes the full `bindings.ini` text cleanly with helpful comments.
    pub(crate) fn to_ini(&self) -> String {
        let mut out = String::from(
            "# Mouse & Keyboard settings and key bindings for jaxe.\n\
             # Editable live in-game via F10 -> Controls, or by editing this file.\n\
             # Multiple keys per action are comma-separated (e.g. A = Shift, Enter).\n\
             # Plain letters use US positions. F10 adds a jaxe-scan comment for the exact key.\n\
             # Older versions ignore the comment. Remove it to use the plain key again.\n\
             # Names: A-Z, 0-9, Mouse1..Mouse5, WheelUp, WheelDown, Shift, Ctrl, Alt,\n\
             # Space, Tab, Enter, Esc, Backspace, Up, Down, Left, Right, F1..F12, Num0..Num9, or 0xXX.\n",
        );
        let on_off = |b: bool| if b { "on" } else { "off" };
        out.push_str(&format!("Enabled = {}\n", on_off(self.enabled)));
        out.push_str(&format!(
            "MouseSensitivity = {:.5}\n",
            self.mouse_sensitivity
        ));
        out.push_str(&format!("InvertY = {}\n", on_off(self.invert_y)));
        out.push_str(&format!(
            "VehicleAutoCenter = {}\n",
            self.vehicle_auto_center.as_str()
        ));
        // Keep default profiles readable by older versions that reject unknown settings.
        if self.light_rt_start != 50 {
            out.push_str(&format!("LightRTStart = {}\n", self.light_rt_start));
        }
        out.push_str(&format!("MenuMouse = {}\n", on_off(self.menu_mouse)));
        out.push_str(&format!("Prompts = {}\n", self.prompts.as_str()));
        out.push_str(&format!("Sensitivity = {:.3}\n", self.sensitivity));
        for c in CONTROLS {
            let keys = self.bound_keys(c.key);
            // Older versions reject unknown entries. Keep unmodified and cleared profiles portable.
            if c.key == "OnFootHold" && keys.is_empty() {
                continue;
            }
            if keys.is_empty() {
                out.push_str(&format!("{} = none\n", c.key));
            } else {
                out.push_str(&format!("{} = {}\n", c.key, binding_text(&keys)));
            }
        }
        out
    }
}

/// Keep the plain tokens readable by older versions. Each tag repeats its token so a
/// hand edit of the key name supersedes stale scan data.
fn binding_text(keys: &[BoundKey]) -> String {
    let names: Vec<_> = keys.iter().map(|k| vk_name(k.vk)).collect();
    let mut text = names.join(", ");
    if keys.iter().any(|k| k.scan != 0) {
        text.push_str(" # jaxe-scan");
        for (k, name) in keys.iter().zip(names) {
            if k.scan == 0 {
                text.push_str(" -");
            } else {
                text.push_str(&format!(" {name}:{:02X}", k.scan));
            }
        }
    }
    text
}

fn binding_keys<'a>(value: &'a str, comment: &'a str) -> impl Iterator<Item = Option<BoundKey>> + 'a {
    let mut tags = comment.trim().strip_prefix("jaxe-scan ").unwrap_or("").split_whitespace();
    value.split(',').map(move |name| {
        let tag = tags.next();
        let vk = key(name)?;
        let mut bound = BoundKey::plain(vk);
        if let Some((token, scan)) = tag.and_then(|t| t.split_once(':'))
            && key(token) == Some(vk)
            && let Ok(scan @ (1..=0xFE | 0xE001..=0xE0FE)) = u16::from_str_radix(scan, 16)
        {
            bound = BoundKey::with_scan(vk, scan);
        }
        Some(bound)
    })
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn key(name: &str) -> Option<u8> {
    let name = name.trim().to_ascii_uppercase();
    if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(name.as_bytes()[0]);
    }
    if let Some(hex) = name.strip_prefix("0X") {
        return u8::from_str_radix(hex, 16)
            .ok()
            .filter(|v| *v > 0 && *v < 255);
    }
    if let Some(fnum) = name.strip_prefix('F')
        && let Ok(n) = fnum.parse::<u8>()
        && (1..=12).contains(&n)
    {
        return Some(0x70 + n - 1);
    }
    Some(match name.as_str() {
        "MOUSE1" => 1,
        "MOUSE2" => 2,
        "MOUSE3" => 4,
        "MOUSE4" => 5,
        "MOUSE5" => 6,
        "NUM0" | "NUMPAD0" => 0x60,
        "NUM1" | "NUMPAD1" => 0x61,
        "NUM2" | "NUMPAD2" => 0x62,
        "NUM3" | "NUMPAD3" => 0x63,
        "NUM4" | "NUMPAD4" => 0x64,
        "NUM5" | "NUMPAD5" => 0x65,
        "NUM6" | "NUMPAD6" => 0x66,
        "NUM7" | "NUMPAD7" => 0x67,
        "NUM8" | "NUMPAD8" => 0x68,
        "NUM9" | "NUMPAD9" => 0x69,
        "WHEELUP" => WHEEL_UP,
        "WHEELDOWN" => WHEEL_DOWN,
        "BACKSPACE" => 8,
        "TAB" => 9,
        "ENTER" => 13,
        "SHIFT" => 16,
        "CTRL" => 17,
        "ALT" => 18,
        "CAPSLOCK" | "CAPS" => 20,
        "ESC" => 27,
        "SPACE" => 32,
        "PAGEUP" => 33,
        "PAGEDOWN" => 34,
        "END" => 35,
        "HOME" => 36,
        "LEFT" => 37,
        "UP" => 38,
        "RIGHT" => 39,
        "DOWN" => 40,
        "INSERT" => 45,
        "DELETE" => 46,
        _ => return None,
    })
}

pub(crate) fn parse(file: &str) -> Result<Bindings, String> {
    let mut b = Bindings {
        enabled: true,
        mouse_sensitivity: DEFAULT_NATIVE_SENS,
        invert_y: false,
        vehicle_auto_center: AutoCenterMode::Auto,
        light_rt_start: 50,
        menu_mouse: true,
        prompts: PromptMode::Auto,
        sensitivity: 0.135,
        buttons: Vec::new(),
        axes: Default::default(),
        handbrake: Vec::new(),
        focus: Vec::new(),
        right_stick_mouse: Vec::new(),
        on_foot_hold: Vec::new(),
        camera: Vec::new(),
        analog: Default::default(),
        aircraft: Default::default(),
    };
    let mut seen_analog = [false; 7];
    let mut seen_aircraft = [false; AIRCRAFT.len()];
    let mut seen_handbrake = false;
    let mut seen_focus = false;
    let mut seen_right_stick_mouse = false;
    let mut seen_camera = false;
    let mut seen_look = [false; 4]; // LookLeft, LookRight, LookDown, LookUp
    for (i, line) in file.lines().enumerate() {
        let (line, comment) = line.split_once('#').unwrap_or((line, ""));
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let err = || format!("Invalid binding on line {}: {}", i + 1, line);
        let (out, input) = line.split_once('=').ok_or_else(err)?;
        let out = out.trim();
        let val = input.trim();
        if out.eq_ignore_ascii_case("Enabled") {
            b.enabled = parse_bool(val).ok_or_else(err)?;
            continue;
        }
        if out.eq_ignore_ascii_case("MouseSensitivity") {
            b.mouse_sensitivity = val
                .parse::<f32>()
                .ok()
                .filter(|s| s.is_finite() && *s > 0.0)
                .ok_or_else(err)?
                .clamp(MIN_NATIVE_SENS, MAX_NATIVE_SENS);
            continue;
        }
        if out.eq_ignore_ascii_case("InvertY") {
            b.invert_y = parse_bool(val).ok_or_else(err)?;
            continue;
        }
        if out.eq_ignore_ascii_case("VehicleAutoCenter") {
            b.vehicle_auto_center = AutoCenterMode::parse(val).ok_or_else(err)?;
            continue;
        }
        if out.eq_ignore_ascii_case("LightRTStart") {
            let percent = val.parse::<u8>().map_err(|_| err())?;
            if !LIGHT_RT_STARTS.contains(&percent) {
                return Err(err());
            }
            b.light_rt_start = percent;
            continue;
        }
        if out.eq_ignore_ascii_case("MenuMouse") {
            b.menu_mouse = parse_bool(val).ok_or_else(err)?;
            continue;
        }
        if out.eq_ignore_ascii_case("Prompts") {
            b.prompts = PromptMode::parse(val).ok_or_else(err)?;
            continue;
        }
        if out.eq_ignore_ascii_case("Sensitivity") {
            b.sensitivity = val
                .parse::<f32>()
                .ok()
                .filter(|s| s.is_finite() && *s > 0.0)
                .ok_or_else(err)?;
            continue;
        }
        let keys = if val.is_empty() || val.eq_ignore_ascii_case("none") {
            Vec::new()
        } else {
            binding_keys(val, comment).collect::<Option<Vec<_>>>().ok_or_else(err)?
        };
        if out.eq_ignore_ascii_case("Handbrake") {
            seen_handbrake = true;
            b.handbrake.extend(keys);
            continue;
        }
        if out.eq_ignore_ascii_case("Camera") {
            seen_camera = true;
            b.camera.extend(keys);
            continue;
        }
        if out.eq_ignore_ascii_case("Focus") {
            seen_focus = true;
            b.focus.extend(keys);
            continue;
        }
        if out.eq_ignore_ascii_case("RightStickMouse") {
            seen_right_stick_mouse = true;
            b.right_stick_mouse.extend(keys);
            continue;
        }
        if out.eq_ignore_ascii_case("OnFootHold") {
            b.on_foot_hold.extend(keys);
            continue;
        }
        if let Some(i) = ANALOG.iter().position(|(n, _)| n.eq_ignore_ascii_case(out)) {
            seen_analog[i] = true;
            b.analog[i].extend(keys);
            continue;
        }
        if let Some(i) = AIRCRAFT.iter().position(|(n, _)| n.eq_ignore_ascii_case(out)) {
            seen_aircraft[i] = true;
            b.aircraft[i].extend(keys);
            continue;
        }
        // The first aircraft layout also had a fire key (Mouse1, Space). Space is the mission's drop-a-package A, so it
        // is gone; files saved meanwhile still hold the line, read and dropped so they load as before.
        if out.eq_ignore_ascii_case("AircraftFire") {
            continue;
        }
        if let Some((_, bit)) = BUTTONS
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(out))
        {
            b.buttons.extend(keys.into_iter().map(|k| (k, *bit)));
        } else {
            let index = AXES
                .iter()
                .position(|s| s.eq_ignore_ascii_case(out))
                .ok_or_else(err)?;
            if (6..=9).contains(&index) {
                seen_look[index - 6] = true;
            }
            b.axes[index].extend(keys);
        }
    }
    // Existing bindings.ini files created before Handbrake / Focus / RightStickMouse / Look*
    // get sensible defaults automatically unless explicitly set to `none`.
    if !seen_handbrake {
        b.handbrake.push(BoundKey::plain(32)); // Space
    }
    if !seen_focus {
        b.focus.push(BoundKey::plain(20)); // CapsLock
        b.focus.push(BoundKey::plain(5)); // Mouse4
    }
    // Files from before the Camera key: the controller's View on V opened the map, so V moves to the camera and the
    // map's View goes to M (where nothing else sat).
    if !seen_camera {
        b.camera.push(BoundKey::plain(b'V'));
        let view_bit = BUTTONS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("View"))
            .map(|(_, bit)| *bit);
        if let Some(bit) = view_bit {
            for (bound, bt) in b.buttons.iter_mut() {
                if *bt == bit && bound.vk == b'V' {
                    *bound = BoundKey::plain(b'M');
                }
            }
        }
        // The old defaults' Ctrl on the left stick click (crouch only in the Classic layout) and R on B: Ctrl crouches
        // on B and R reloads on X in the title's default layout.
        let bit_of = |name: &str| {
            BUTTONS
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, bit)| *bit)
        };
        if let (Some(ls), Some(bb), Some(xb)) = (bit_of("LS"), bit_of("B"), bit_of("X")) {
            for (bound, bt) in b.buttons.iter_mut() {
                if *bt == ls && bound.vk == 0x11 {
                    *bt = bb;
                } else if *bt == bb && bound.vk == b'R' {
                    *bt = xb;
                }
            }
        }
    }
    if !seen_right_stick_mouse {
        b.right_stick_mouse.push(BoundKey::plain(18)); // Alt
    }
    const DEFAULT_LOOK: [u8; 4] = [b'J', b'L', b'K', b'I'];
    for (i, &default_vk) in DEFAULT_LOOK.iter().enumerate() {
        if !seen_look[i] {
            b.axes[6 + i].push(BoundKey::plain(default_vk));
        }
    }
    // Files from before the partial-trigger controls get their keys, except one the
    // player already uses for something else.
    for (i, &(_, default_vk)) in ANALOG.iter().enumerate() {
        let taken = b.buttons.iter().any(|&(bound, _)| bound.vk == default_vk)
            || b.axes
                .iter()
                .chain(&b.analog)
                .flatten()
                .any(|bound| bound.vk == default_vk)
            || [
                &b.handbrake,
                &b.focus,
                &b.right_stick_mouse,
                &b.camera,
                &b.on_foot_hold,
            ]
            .into_iter()
            .flatten()
            .any(|bound| bound.vk == default_vk);
        if !seen_analog[i] && !taken {
            b.analog[i].push(BoundKey::plain(default_vk));
        }
    }
    // Files from before the aircraft controls get the defaults: they act only in a pilot's seat.
    for (i, &(_, defaults)) in AIRCRAFT.iter().enumerate() {
        if !seen_aircraft[i] {
            b.aircraft[i].extend(defaults.iter().copied().map(BoundKey::plain));
        }
    }
    Ok(b)
}

/// Reads the player's own file: a line [`parse`] refuses costs only itself. Its control keeps the
/// keys that can be read, else its default. Returns the numbers of those lines too. A profile
/// import stays strict ([`portable_profile`]).
fn parse_player(file: &str) -> (Bindings, Vec<usize>) {
    let entry = |line: &str| {
        let (name, value) = line.split('#').next()?.split_once('=')?;
        let control = CONTROLS.iter().find(|c| c.key.eq_ignore_ascii_case(name.trim()))?;
        Some((control.key, value.to_owned()))
    };
    let mut refused = Vec::new();
    let mut unnamed = false;
    let mut good = String::new();
    for (i, line) in file.trim_start_matches('\u{feff}').lines().enumerate() {
        if parse(line).is_ok() {
            good.push_str(line);
        } else {
            refused.push(i + 1);
            if let Some((name, value)) = entry(line) {
                let comment = line.split_once('#').map_or("", |(_, comment)| comment);
                let mut keys: Vec<_> = binding_keys(&value, comment).flatten().collect();
                let named = file.lines().filter_map(entry).filter(|e| e.0 == name).count();
                if keys.is_empty() && named == 1 {
                    keys = Bindings::default().bound_keys(name);
                }
                // The name alone keeps the defaults for old files (a missing `Camera`) out.
                good.push_str(&format!("{name} = {}", binding_text(&keys)));
            } else {
                unnamed = true;
            }
        }
        good.push('\n');
    }
    // Such a line may have been for any control without one. `parse` leaves these unbound.
    if unnamed {
        let named: Vec<_> = good.lines().filter_map(entry).map(|e| e.0).collect();
        let names = BUTTONS.iter().map(|b| b.0).chain(AXES[..6].iter().copied());
        for name in names.filter(|name| !named.contains(name)) {
            let keys = Bindings::default().keys_for(name).into_iter().map(vk_name);
            good.push_str(&format!("{name} = {}\n", keys.collect::<Vec<_>>().join(", ")));
        }
    }
    let bindings = parse(&good).expect("every line was read or replaced");
    (bindings, refused)
}

/// Resolves the `bindings.ini` file path for reading and writing:
/// `JAXE_MNK_BINDINGS` > `<exe_dir>\bindings.ini` (if present) > `%LOCALAPPDATA%\jaxe\bindings.ini`.
pub(crate) fn bindings_path() -> PathBuf {
    if let Some(p) = std::env::var_os("JAXE_MNK_BINDINGS").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join("bindings.ini");
        if beside.is_file() {
            return beside;
        }
    }
    if let Some(dir) = data_dir() {
        return dir.join("jaxe").join("bindings.ini");
    }
    PathBuf::from("bindings.ini")
}

#[cfg(not(test))]
fn data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Loading writes a missing file: unit tests must not create one in the player's folder.
#[cfg(test)]
fn data_dir() -> Option<PathBuf> {
    Some(std::env::temp_dir().join(format!("jaxe-test-data-{}", std::process::id())))
}

#[test]
fn unit_tests_keep_out_of_the_players_data_folder() {
    let player = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    assert!(data_dir().is_some());
    assert_ne!(data_dir(), player);
}

/// Read a complete portable profile through the game's binding parser.
fn portable_profile(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let text = text.trim_start_matches('\u{feff}');
    let parsed = parse(text)?;
    let mut names = std::collections::HashSet::new();
    for line in text.lines() {
        if let Some((name, _)) = line.split('#').next().unwrap_or("").split_once('=')
            && !names.insert(name.trim().to_ascii_lowercase())
        {
            return Err(format!("Duplicate binding {}", name.trim()));
        }
    }
    if CONTROLS
        .iter()
        .any(|c| c.key != "OnFootHold" && !names.contains(&c.key.to_ascii_lowercase()))
    {
        return Err("Incomplete profile. Export a full bindings file first.".into());
    }
    Ok(parsed.to_ini())
}

/// Copies `active` to a new file beside it, never over an earlier copy.
fn keep_copy(active: &Path, what: &str) -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let copy = active.with_extension(format!("{what}-{stamp}.ini"));
    let mut source = std::fs::File::open(active).map_err(|e| e.to_string())?;
    let mut out = std::fs::File::create_new(&copy).map_err(|e| e.to_string())?;
    std::io::copy(&mut source, &mut out)
        .and_then(|_| out.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(copy)
}

fn transfer(active: &Path, file: &Path, import: bool) -> Result<Option<PathBuf>, String> {
    if file
        .extension()
        .is_none_or(|e| !e.eq_ignore_ascii_case("ini"))
    {
        return Err("Choose an .ini file".into());
    }
    if !import {
        let text = if active.try_exists().map_err(|e| e.to_string())? {
            let source = std::fs::read_to_string(active).map_err(|e| e.to_string())?;
            parse(source.trim_start_matches('\u{feff}'))?.to_ini()
        } else {
            Bindings::default().to_ini()
        };
        use std::io::Write;
        std::fs::File::create_new(file)
            .and_then(|mut out| out.write_all(text.as_bytes()))
            .map_err(|e| e.to_string())?;
        return Ok(None);
    }
    let text = portable_profile(file)?;
    let backup = if active.try_exists().map_err(|e| e.to_string())? {
        Some(keep_copy(active, "backup")?)
    } else {
        None
    };
    save_file(active, &text).map_err(|e| e.to_string())?;
    Ok(backup)
}

pub fn transfer_profile(file: &Path, import: bool) -> Result<Option<PathBuf>, String> {
    transfer(&bindings_path(), file, import)
}

/// Runs the calling test alone in a child process, with `file` as its `bindings.ini` and no other
/// `JAXE_*` variable than `env`: the live bindings and the input state are process-wide. Returns
/// the file's path in the child, `None` in the parent once the child passed.
#[cfg(test)]
pub(crate) fn alone(name: &str, file: Option<&[u8]>, env: &[(&str, &str)]) -> Option<PathBuf> {
    const CHILD: &str = "JAXE_TEST_BINDINGS_CHILD";
    if std::env::var_os(CHILD).is_some() {
        return Some(bindings_path());
    }
    static RUN: AtomicU32 = AtomicU32::new(0);
    let run = RUN.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("jaxe-alone-{}-{run}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("bindings.ini");
    if let Some(file) = file {
        std::fs::write(&path, file).unwrap();
    }
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("JAXE_") {
            child.env_remove(key);
        }
    }
    let out = child
        .args(["--exact", name])
        .env(CHILD, "1")
        .env("JAXE_MNK_BINDINGS", &path)
        .envs(env.iter().copied())
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    None
}

#[test]
fn a_file_with_bad_lines_keeps_the_good_ones_and_a_copy_before_the_first_save() {
    const FILE: &[u8] = b"\xef\xbb\xbf# mine \xe4\nEnabled = on\nMouseSensitivity = fast\n\
        MoveUp = P\nY = Entr\nLB = Z, Tabb\nCamera = Vv\nView = V\nFromTheFuture = K\n";
    let Some(path) = alone(
        "modules::gameinput::mnk::a_file_with_bad_lines_keeps_the_good_ones_and_a_copy_before_the_first_save",
        Some(FILE),
        &[],
    ) else {
        return;
    };
    jaxe_core::i18n::set_language(Some("en"));
    let b = current();
    assert_eq!(b.keys_for("MoveUp"), [b'P'], "a good line counts");
    assert_eq!(b.keys_for("LB"), [b'Z'], "the readable key of a bad line counts");
    assert_eq!(b.keys_for("Y"), [b'F'], "no readable key: the default");
    // A bad `Camera` line is not a file from before the camera key, whose View moves to M.
    assert_eq!(b.keys_for("MoveDown"), [b'S'], "a control without a line, after a wrong name");
    assert_eq!((b.keys_for("Camera"), b.keys_for("View")), (vec![b'V'], vec![b'V']));
    assert!(file_notice().unwrap().contains("3, 5, 6, 7, ..."));
    assert_eq!(std::fs::read(&path).unwrap(), FILE, "loading writes nothing");

    let copies = || {
        std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|p| p.to_string_lossy().contains("refused"))
            .collect::<Vec<_>>()
    };
    update(|b| b.invert_y = true).unwrap();
    assert_eq!(copies().len(), 1);
    assert_eq!(std::fs::read(&copies()[0]).unwrap(), FILE);
    let name = copies()[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(file_notice().unwrap().contains(&name));
    let saved = parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!((saved.keys_for("MoveUp"), saved.invert_y), (vec![b'P'], true));
    update(|b| b.invert_y = false).unwrap();
    assert_eq!(copies().len(), 1, "one copy of the player's file, not one a save");
}

#[test]
fn a_bad_line_that_names_no_control_leaves_no_control_without_a_line_unbound() {
    for bad in ["MoveUp W", "junk", "MovUp = W"] {
        let file = format!("Camera = V\n{bad}\nA = Space\nMoveDown = none\n");
        let (b, refused) = parse_player(&file);
        assert_eq!(refused, [2], "{bad}");
        assert_eq!(b.keys_for("A"), [32], "{bad}: a good line counts");
        assert!(b.keys_for("MoveDown").is_empty(), "{bad}: unbound by the player");
        let defaults = Bindings::default();
        for control in CONTROLS.iter().filter(|c| !matches!(c.key, "A" | "MoveDown")) {
            let keys = b.keys_for(control.key);
            assert_eq!(keys, defaults.keys_for(control.key), "{bad}: {}", control.key);
        }
    }
    // A valid file says all there is to say.
    let (b, refused) = parse_player("Camera = V\nA = Space\n");
    assert!(refused.is_empty());
    assert!(b.keys_for("MoveUp").is_empty() && b.keys_for("Y").is_empty());
}

#[test]
fn a_valid_or_missing_file_is_loaded_without_a_notice_or_a_copy() {
    const NAME: &str =
        "modules::gameinput::mnk::a_valid_or_missing_file_is_loaded_without_a_notice_or_a_copy";
    for file in [Some(&b"\xef\xbb\xbfMoveUp = P\n"[..]), None] {
        let Some(path) = alone(NAME, file, &[]) else {
            continue;
        };
        let had_file = path.exists();
        let up = if had_file { b'P' } else { b'W' };
        assert_eq!(current().keys_for("MoveUp"), [up]);
        assert!(path.exists(), "a missing file is created");
        assert!(file_notice().is_none());
        update(|b| b.invert_y = true).unwrap();
        assert!(file_notice().is_none());
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        return;
    }
}

#[test]
fn environment_overrides_stay_out_of_the_file_until_the_player_changes_that_setting() {
    const FILE: &[u8] = b"Enabled = on\nMouseSensitivity = 0.003\nInvertY = off\n\
        VehicleAutoCenter = auto\nMenuMouse = on\nPrompts = auto\nMoveUp = P\n";
    let Some(path) = alone(
        "modules::gameinput::mnk::environment_overrides_stay_out_of_the_file_until_the_player_changes_that_setting",
        Some(FILE),
        &[
            ("JAXE_MNK", "0"),
            ("JAXE_MOUSE_SENS", "0.006"),
            ("JAXE_MOUSE_INVERT_Y", "1"),
            ("JAXE_VEHICLE_AUTO_CENTER", "off"),
            ("JAXE_MENU_MOUSE", "0"),
            ("JAXE_PROMPTS", "keys"),
        ],
    ) else {
        return;
    };
    let file = || parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let settings = |b: &Bindings| {
        let sens = (b.mouse_sensitivity * 1000.0).round();
        (b.enabled, sens, b.invert_y, b.vehicle_auto_center, b.menu_mouse, b.prompts)
    };
    use AutoCenterMode::{Auto, Off};
    let live = (false, 6.0, true, Off, false, PromptMode::Keyboard);
    assert_eq!(settings(&current()), live);

    rebind_control("Y", BoundKey::plain(b'E')).unwrap();
    assert_eq!(file().keys_for("Y"), [b'E']);
    assert_eq!(settings(&file()), (true, 3.0, false, Auto, true, PromptMode::Auto));
    assert_eq!(settings(&current()), live, "the overrides still act");

    // The very setting, changed: saved, here and in later saves. The others stay the file's.
    update(|b| b.menu_mouse = true).unwrap();
    update(|b| b.enabled = false).unwrap();
    rebind_control("Y", BoundKey::plain(b'F')).unwrap();
    assert_eq!(settings(&file()), (false, 3.0, false, Auto, true, PromptMode::Auto));

    reset_defaults().unwrap();
    assert_eq!(settings(&file()), settings(&Bindings::default()));
    assert_eq!(file().keys_for("MoveUp"), [b'W']);
}

#[test]
fn turning_the_keyboard_off_without_an_override_is_saved() {
    let Some(path) = alone(
        "modules::gameinput::mnk::turning_the_keyboard_off_without_an_override_is_saved",
        Some(b"Enabled = on\n"),
        &[],
    ) else {
        return;
    };
    update(|b| b.enabled = false).unwrap();
    rebind_control("Y", BoundKey::plain(b'E')).unwrap();
    let file = parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(!file.enabled && !enabled());
}

#[test]
fn a_rebound_letter_keeps_its_position_in_profiles_and_on_partial_lines() {
    let Some(path) = alone(
        "modules::gameinput::mnk::a_rebound_letter_keeps_its_position_in_profiles_and_on_partial_lines",
        None,
        &[],
    ) else {
        return;
    };
    let m = super::message_key(b'M', 0x27 << 16);
    let comma = super::message_key(0xBC, 0x32 << 16);
    crate::settings::listen_for_rebind("MoveUp");
    super::menu_input([None; super::PADS], vec![m]);
    super::menu_input([None; super::PADS], Vec::new());
    let export = path.with_file_name("profile.ini");
    transfer(&path, &export, false).unwrap();
    reset_defaults().unwrap();
    transfer(&path, &export, true).unwrap();
    let file = std::fs::read_to_string(path).unwrap();
    let line = file.lines().find(|line| line.starts_with("MoveUp = ")).unwrap();
    assert_eq!(line.split('#').next().unwrap().trim(), "MoveUp = M");
    for (text, bad) in [
        (file.clone(), false),
        (file.replace("MoveUp = M", "MoveUp = M, Typo"), true),
    ] {
        let (b, refused) = parse_player(&text);
        assert_eq!(!refused.is_empty(), bad);
        assert!(super::native_mouse::presses(&b, "MoveUp", m));
        assert!(!super::native_mouse::presses(&b, "MoveUp", comma));
    }
    // A hand edit of the key name supersedes the earlier capture.
    let edited = parse(&line.replace("= M", "= F")).unwrap();
    assert!(super::native_mouse::presses(&edited, "MoveUp", super::message_key(b'F', 0x21 << 16)));
    assert!(!super::native_mouse::presses(&edited, "MoveUp", m));
}

#[test]
fn portable_bindings_restore_multiple_and_unbound_keys_and_reject_bad_imports() {
    let dir = std::env::temp_dir().join(format!("jaxe-bindings-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let active = dir.join("bindings.ini");
    let file = dir.join("pilot.ini");
    let mut b = Bindings::default();
    b.set_keys_for("AircraftGear", vec![b'F', b'H']);
    b.set_keys_for("MoveUp", Vec::new());
    std::fs::write(&active, b.to_ini()).unwrap();
    transfer(&active, &file, false).unwrap();
    std::fs::write(&active, DEFAULT_BINDINGS).unwrap();
    let backup = transfer(&active, &file, true).unwrap().unwrap();
    assert_eq!(std::fs::read_to_string(backup).unwrap(), DEFAULT_BINDINGS);
    let before = std::fs::read_to_string(&active).unwrap();
    let loaded = parse(&before).unwrap();
    assert_eq!(loaded.keys_for("AircraftGear"), [b'F', b'H']);
    assert!(loaded.keys_for("MoveUp").is_empty());
    for invalid in ["MoveLeft = D", "A = unknown-key"] {
        std::fs::write(&file, invalid).unwrap();
        assert!(transfer(&active, &file, true).is_err());
        assert_eq!(std::fs::read_to_string(&active).unwrap(), before);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reset_one_action_preserves_neighbor_and_ignores_aircraft_overlaps() {
    let mut b = Bindings::default();
    b.set_keys_for("MoveLeft", vec![b'P']);
    b.set_keys_for("AircraftGear", vec![b'P']);
    assert!(b.conflicts("MoveLeft").is_empty());
    b.set_keys_for("MoveRight", vec![b'P']);
    let found = b.conflicts("MoveLeft");
    assert_eq!(CONTROLS[found[0].1].key, "MoveRight");
    b.reset_action("MoveLeft");
    assert_eq!(
        b.keys_for("MoveLeft"),
        Bindings::default().keys_for("MoveLeft")
    );
    assert_eq!(b.keys_for("MoveRight"), [b'P']);
}

struct LiveStore {
    path: PathBuf,
    /// What acts: the file with this start's environment variables over it.
    bindings: Arc<Bindings>,
    /// What the file says.
    saved: Bindings,
    refused: Option<Refused>,
}

/// What of the player's file did not count, for the F10 menu.
#[derive(Clone, Debug)]
enum Refused {
    /// These lines were skipped. The file is still as the player left it.
    Lines(Vec<usize>),
    /// The file could not be read at all.
    File,
    /// Saved since. The player's version is in this copy.
    Kept(PathBuf),
}

/// What to tell the player about a `bindings.ini` that did not count in full.
pub(crate) fn file_notice() -> Option<String> {
    use jaxe_core::i18n;
    let refused = store().lock().unwrap_or_else(|e| e.into_inner()).refused.clone()?;
    Some(match refused {
        Refused::Lines(lines) => {
            let mut text: Vec<_> = lines.iter().take(4).map(usize::to_string).collect();
            if lines.len() > text.len() {
                text.push("...".to_owned());
            }
            i18n::format("menu.binding.file.skipped", &[&text.join(", ")])
        }
        Refused::File => i18n::text("menu.binding.file.unreadable").to_owned(),
        Refused::Kept(copy) => i18n::format(
            "menu.binding.file.kept",
            &[&copy.file_name().unwrap_or_default().to_string_lossy()],
        ),
    })
}

fn sync_fast_cache(b: &Bindings) {
    FAST_ENABLED.store(b.enabled, Ordering::Relaxed);
    FAST_SENS_BITS.store(b.mouse_sensitivity.to_bits(), Ordering::Relaxed);
    FAST_INVERT_Y.store(b.invert_y, Ordering::Relaxed);
    FAST_MENU_MOUSE.store(b.menu_mouse, Ordering::Relaxed);
    FAST_INIT.store(true, Ordering::Release);
}

#[inline]
fn ensure_fast_init() {
    if !FAST_INIT.load(Ordering::Acquire) {
        let _ = store();
    }
}

fn store() -> &'static Mutex<LiveStore> {
    static STORE: OnceLock<Mutex<LiveStore>> = OnceLock::new();
    STORE.get_or_init(|| {
        let path = bindings_path();
        let mut refused = None;
        let mut bindings = match std::fs::read(&path) {
            Ok(bytes) => {
                println!("mnk            bindings loaded from {}", path.display());
                let (b, lines) = parse_player(&String::from_utf8_lossy(&bytes));
                if !lines.is_empty() {
                    eprintln!(
                        "mnk            {}: skipped lines {lines:?}, the rest counts",
                        path.display()
                    );
                    refused = Some(Refused::Lines(lines));
                }
                b
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let b = Bindings::default();
                if save_file(&path, &b.to_ini()).is_ok() {
                    println!(
                        "mnk            wrote default bindings to {} (customize live via F10 -> Controls)",
                        path.display()
                    );
                }
                b
            }
            Err(e) => {
                eprintln!(
                    "mnk            failed to read {}: {e}; using built-in defaults",
                    path.display()
                );
                refused = Some(Refused::File);
                Bindings::default()
            }
        };
        let saved = bindings.clone();
        // Explicit environment variables override the file for this start only.
        if let Some(v) = std::env::var_os("JAXE_MNK") {
            if v == "0" {
                bindings.enabled = false;
            } else if v == "1" {
                bindings.enabled = true;
            }
        }
        if let Ok(v) = std::env::var("JAXE_MOUSE_SENS")
            && let Ok(s) = v.trim().parse::<f32>()
            && s.is_finite()
            && s > 0.0
        {
            bindings.mouse_sensitivity = s.clamp(MIN_NATIVE_SENS, MAX_NATIVE_SENS);
        }
        if let Some(v) = std::env::var_os("JAXE_MOUSE_INVERT_Y") {
            bindings.invert_y = v == "1";
        }
        if let Ok(v) = std::env::var("JAXE_VEHICLE_AUTO_CENTER")
            && let Some(mode) = AutoCenterMode::parse(&v)
        {
            bindings.vehicle_auto_center = mode;
        }
        if let Some(v) = std::env::var_os("JAXE_MENU_MOUSE") {
            bindings.menu_mouse = v != "0";
        }
        if let Ok(v) = std::env::var("JAXE_PROMPTS")
            && let Some(mode) = PromptMode::parse(&v)
        {
            bindings.prompts = mode;
        }
        sync_fast_cache(&bindings);
        Mutex::new(LiveStore {
            path,
            bindings: Arc::new(bindings),
            saved,
            refused,
        })
    })
}

fn save_file(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("ini.new");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// Returns a cheap snapshot of the active bindings & MnK settings.
pub(crate) fn current() -> Arc<Bindings> {
    store()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .bindings
        .clone()
}

/// Mutates the live bindings in place, persists to `bindings.ini`, and returns
/// the file path saved to (or an error message if disk write failed; live
/// changes still take effect).
///
/// `f` runs on the live set and on what the file says, which differ where an environment
/// variable covers the file for this start (`JAXE_MNK=0` is not `Enabled = off`). So `f` sets
/// values and does not derive them from the set it is given.
pub(crate) fn update(f: impl Fn(&mut Bindings)) -> Result<PathBuf, String> {
    let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
    let mut next = (*guard.bindings).clone();
    f(&mut next);
    sync_fast_cache(&next);
    guard.bindings = Arc::new(next);
    f(&mut guard.saved);
    let text = guard.saved.to_ini();
    let path = guard.path.clone();
    // The save drops what was skipped, so the player's version is copied first, or stays.
    if matches!(guard.refused, Some(Refused::Lines(_) | Refused::File)) {
        guard.refused = if path.try_exists().map_err(|e| e.to_string())? {
            Some(Refused::Kept(keep_copy(&path, "refused")?))
        } else {
            None
        };
    }
    drop(guard);
    save_file(&path, &text)
        .map(|()| path)
        .map_err(|e| format!("{e}"))
}

/// Whether a wheel notch can work `control`. A notch is a short press, so it means nothing to
/// one that is held: the sticks, the stick modifier and the partial triggers.
pub(crate) fn wheel_works(control: &str) -> bool {
    control != "RightStickMouse"
        && !AXES[2..].contains(&control)
        && !ANALOG.iter().any(|a| a.0 == control)
}

/// Rebinds a single control to `key` (replacing its binding), saves immediately,
/// and returns the formatted key name.
pub(crate) fn rebind_control(control_key: &str, key: BoundKey) -> Result<(String, PathBuf), String> {
    let name = key_text(&[key]);
    let path = update(|b| {
        b.set_bound_keys(control_key, vec![key]);
    })?;
    Ok((name, path))
}

/// Resets every MnK setting and keybind back to the built-in PC defaults
/// (for the title's default `Standard` controller layout).
pub(crate) fn reset_defaults() -> Result<PathBuf, String> {
    update(|b| *b = Bindings::default())
}

/// Resets to the PC layout tuned for the title's `Standard FPS` controller
/// preset (where `LS` sprints and `A` crouches: `LS = Shift`, `A = Ctrl, Enter`).
pub(crate) fn reset_standard_fps() -> Result<PathBuf, String> {
    update(|b| *b = standard_fps())
}

pub(super) fn standard_fps() -> Bindings {
    let mut next = Bindings::default();
    next.set_keys_for("LS", vec![16]); // Shift
    next.set_keys_for("A", vec![17, 13]); // Ctrl, Enter
    // Ctrl now presses A. Keeping the Standard binding also sent B (Back).
    next.set_keys_for("B", vec![8]); // Backspace
    next
}

/// Formats the current binding for `control_key` for display in `F10 -> Controls`.
pub(crate) fn format_binding(control_key: &str) -> String {
    let b = current();
    let keys = b.bound_keys(control_key);
    if keys.is_empty() {
        "(unbound)".to_owned()
    } else {
        key_text(&keys)
    }
}

/// Whether Mouse & Keyboard mode is currently enabled (lock-free hot read).
#[inline]
pub(crate) fn enabled() -> bool {
    ensure_fast_init();
    FAST_ENABLED.load(Ordering::Relaxed)
}

#[inline]
pub(crate) fn mouse_sensitivity_fast() -> f32 {
    ensure_fast_init();
    f32::from_bits(FAST_SENS_BITS.load(Ordering::Relaxed))
}

#[inline]
pub(crate) fn invert_y_fast() -> bool {
    ensure_fast_init();
    FAST_INVERT_Y.load(Ordering::Relaxed)
}

#[inline]
pub(crate) fn menu_mouse_fast() -> bool {
    ensure_fast_init();
    FAST_MENU_MOUSE.load(Ordering::Relaxed)
}

/// Whether Mouse & Keyboard hooks should be installed at boot (cached once;
/// true unless explicitly disabled with `JAXE_MNK=0` or `JAXE_NATIVE_MOUSE=0`).
#[inline]
pub(crate) fn hooks_wanted() -> bool {
    static WANTED: OnceLock<bool> = OnceLock::new();
    *WANTED.get_or_init(|| {
        std::env::var_os("JAXE_MNK").is_none_or(|v| v != "0")
            && std::env::var_os("JAXE_NATIVE_MOUSE").is_none_or(|v| v != "0")
    })
}

/// What the title's button icons become at this start, `None` for its own Xbox ones:
/// `JAXE_PROMPTS` (the launcher's choice), else `Prompts` in `bindings.ini` (F10 > Controls).
pub fn prompt_style() -> Option<jaxe_game::prompts::Style> {
    // The live value has the variable's names that `PromptMode` knows over the file's already.
    prompt_style_for(std::env::var("JAXE_PROMPTS").ok().as_deref(), current().prompts)
}

fn prompt_style_for(env: Option<&str>, chosen: PromptMode) -> Option<jaxe_game::prompts::Style> {
    use jaxe_game::prompts::Style;
    match env.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("playstation" | "ps" | "dualsense") => Some(Style::PlayStation),
        Some("keycaps" | "kb") => Some(Style::KeyCaps),
        _ => match chosen {
            PromptMode::Auto => Some(Style::Auto),
            PromptMode::Keyboard => Some(Style::KeyCaps),
            PromptMode::Xbox => None,
        },
    }
}

#[test]
fn the_saved_button_icons_count_unless_the_launcher_chose_some() {
    use jaxe_game::prompts::Style::{Auto, KeyCaps, PlayStation};
    const NAME: &str =
        "modules::gameinput::mnk::the_saved_button_icons_count_unless_the_launcher_chose_some";
    for (file, env, style) in [
        ("xbox", None, None),
        ("keyboard", None, Some(KeyCaps)),
        ("auto", None, Some(Auto)),
        ("xbox", Some("keys"), Some(KeyCaps)),
        ("xbox", Some("KB"), Some(KeyCaps)),
        ("xbox", Some("playstation"), Some(PlayStation)),
        ("keyboard", Some("xbox"), None),
        ("keyboard", Some("auto"), Some(Auto)),
        ("xbox", Some("nonsense"), None),
    ] {
        let wanted = format!("{style:?}");
        let mut vars = vec![("TEST_WANTED_STYLE", wanted.as_str())];
        vars.extend(env.map(|v| ("JAXE_PROMPTS", v)));
        if alone(NAME, Some(format!("Prompts = {file}").as_bytes()), &vars).is_some() {
            let wanted = std::env::var("TEST_WANTED_STYLE").unwrap();
            assert_eq!(format!("{:?}", prompt_style()), wanted);
            return;
        }
    }
}

/// The manual mouse override works even when the camera is still polling.
pub fn right_stick_mouse_keys() -> Vec<u8> {
    if super::native_mouse_enabled() {
        current().printed_keys("RightStickMouse")
    } else {
        Vec::new()
    }
}

/// Maps the active `bindings.ini` keys onto `jaxe_game::prompts::PadControl`
/// so redrawn HUD/menu keycaps show the player's actual bindings.
pub fn prompt_keys() -> Vec<(jaxe_game::prompts::PadControl, Vec<u8>)> {
    prompt_keys_for(&current())
}

pub(super) fn prompt_keys_for(b: &Bindings) -> Vec<(jaxe_game::prompts::PadControl, Vec<u8>)> {
    use jaxe_game::prompts::PadControl as C;
    let pairs: [(&str, C); 24] = [
        ("Menu", C::Menu),
        ("View", C::View),
        ("A", C::A),
        ("B", C::B),
        ("X", C::X),
        ("Y", C::Y),
        ("DpadUp", C::Up),
        ("DpadDown", C::Down),
        ("DpadLeft", C::Left),
        ("DpadRight", C::Right),
        ("LB", C::LeftShoulder),
        ("RB", C::RightShoulder),
        ("LS", C::LeftStick),
        ("RS", C::RightStick),
        ("LT", C::LeftTrigger),
        ("RT", C::RightTrigger),
        ("MoveUp", C::LeftStickUp),
        ("MoveDown", C::LeftStickDown),
        ("MoveLeft", C::LeftStickLeft),
        ("MoveRight", C::LeftStickRight),
        ("LookUp", C::RightStickUp),
        ("LookDown", C::RightStickDown),
        ("LookLeft", C::RightStickLeft),
        ("LookRight", C::RightStickRight),
    ];
    pairs
        .into_iter()
        .map(|(name, ctrl)| {
            let mut keys = b.printed_keys(name);
            // A button's key cap names a key of the keyboard first: the mouse's buttons act otherwise on the map and
            // in menus (the middle button is X there, not the right stick's click). The triggers keep the mouse.
            if !matches!(ctrl, C::LeftTrigger | C::RightTrigger) {
                keys.sort_by_key(|&vk| is_mouse_button(vk));
            }
            // B (back, phone down, hold for auto drive in the cinematic camera) names a key that is not Ctrl: in a
            // vehicle Ctrl is the stick's lean and presses no B, so its prompt read "Ctrl" where only Backspace worked.
            if ctrl == C::B
                && keys
                    .iter()
                    .any(|vk| !matches!(*vk, 0x10 | 0x11 | 0xA0..=0xA3))
            {
                keys.sort_by_key(|&vk| matches!(vk, 0x10 | 0x11 | 0xA0..=0xA3));
            }
            (ctrl, keys)
        })
        .collect()
}

/// Whether Shift or Ctrl on `button` is the sprint or crouch of on foot, which means something else in a vehicle:
/// the stick's click (LS), and B or A (crouch, A in the Standard FPS preset). Any other button is the player's own
/// choice and works in every seat.
pub(super) fn on_foot_modifier(vk: u8, button: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0xA0..=0xA3) && matches!(button, LEFT_STICK | A | B)
}

/// [`prompt_keys`] as they act in a land or water vehicle's driver seat (`fallback_with_bindings` and
/// `overlay_mouse_mapping` with `VehicleSeat::Driver`, not in cinematic mode): Shift and Ctrl press no LS, A or B
/// ([`on_foot_modifier`]) and are the left stick's up and down; the handbrake keys are A (not X); the move up and down keys are the
/// triggers; the mouse's trigger buttons are the bumpers. Aircraft pilots keep W A S D as the stick, with Shift as the
/// throttle and Ctrl as the brake (`native_mouse::fallback_with_bindings`).
pub fn prompt_keys_driving() -> Vec<(jaxe_game::prompts::PadControl, Vec<u8>)> {
    prompt_keys_driving_for(&current())
}

pub(super) fn prompt_keys_driving_for(
    b: &Bindings,
) -> Vec<(jaxe_game::prompts::PadControl, Vec<u8>)> {
    use jaxe_game::prompts::PadControl as C;
    let modifier = |vk: &u8| on_foot_modifier(*vk, A);
    let keyboard = |vk: &u8| !is_mouse_button(*vk);
    let without = |keys: Vec<u8>, drop: &dyn Fn(&u8) -> bool| {
        keys.into_iter().filter(|vk| !drop(vk)).collect::<Vec<u8>>()
    };
    let handbrake = b.printed_keys("Handbrake");
    let mut a = handbrake.clone();
    a.extend(without(b.printed_keys("A"), &modifier));
    let x = without(b.printed_keys("X"), &|vk| handbrake.contains(vk));
    let mut lt = without(b.printed_keys("LT"), &|vk| !keyboard(vk));
    lt.splice(0..0, b.printed_keys("MoveDown"));
    let mut rt = without(b.printed_keys("RT"), &|vk| !keyboard(vk));
    rt.splice(0..0, b.printed_keys("MoveUp"));
    let mut lb = b.printed_keys("LB");
    lb.extend(b.printed_keys("LT").into_iter().filter(|vk| !keyboard(vk)));
    let mut rb = b.printed_keys("RB");
    rb.extend(b.printed_keys("RT").into_iter().filter(|vk| !keyboard(vk)));
    prompt_keys_for(b)
        .into_iter()
        .map(|(control, keys)| {
            let keys = match control {
                C::A => a.clone(),
                C::X => x.clone(),
                C::LeftTrigger => lt.clone(),
                C::RightTrigger => rt.clone(),
                C::LeftShoulder => lb.clone(),
                C::RightShoulder => rb.clone(),
                C::LeftStickUp => vec![0x10],
                C::LeftStickDown => vec![0x11],
                C::LeftStick | C::B => without(keys, &modifier),
                _ => keys,
            };
            (control, keys)
        })
        .collect()
}

/// The letter the player's keyboard layout prints at each US A..Z position
/// (so AZERTY prompts show ZQSD instead of WASD).
pub fn printed_letters() -> [u8; 26] {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, MAPVK_VSC_TO_VK, MapVirtualKeyExW,
    };
    // SAFETY: plain query of the calling thread's keyboard layout.
    let layout = unsafe { GetKeyboardLayout(0) };
    std::array::from_fn(|i| {
        letter_in_layout(b'A' + i as u8, |scan| unsafe {
            MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK, layout)
        })
    })
}

#[derive(Default)]
struct Mouse {
    window: usize,
    velocity: [f32; 2],
    stick: [f32; 2],
    last: Option<Instant>,
    last_motion: Option<Instant>,
    centered: bool,
}

fn mouse() -> std::sync::MutexGuard<'static, Mouse> {
    static STATE: OnceLock<Mutex<Mouse>> = OnceLock::new();
    STATE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn recenter(hwnd: HWND, centered: bool) -> Option<[i32; 2]> {
    if crate::modules::lifecycle::mouse_dragging() {
        return None;
    }
    let mut rect = RECT::default();
    let mut cursor = POINT::default();
    // SAFETY: plain Win32 window and cursor queries on the foreground window.
    unsafe {
        if wm::GetClientRect(hwnd, &mut rect) == 0 || rect.right <= 0 || rect.bottom <= 0 {
            return None;
        }
        let mut top_left = POINT { x: 0, y: 0 };
        let mut bottom_right = POINT {
            x: rect.right,
            y: rect.bottom,
        };
        if windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut top_left) == 0
            || windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut bottom_right) == 0
            || wm::GetCursorPos(&mut cursor) == 0
            || wm::GetForegroundWindow() != hwnd
        {
            return None;
        }
        if !centered
            && (cursor.x < top_left.x
                || cursor.x >= bottom_right.x
                || cursor.y < top_left.y
                || cursor.y >= bottom_right.y)
        {
            return None;
        }
        let center = POINT {
            x: top_left.x + (bottom_right.x - top_left.x) / 2,
            y: top_left.y + (bottom_right.y - top_left.y) / 2,
        };
        let delta = [cursor.x - center.x, cursor.y - center.y];
        if delta != [0, 0] && wm::SetCursorPos(center.x, center.y) == 0 {
            return None;
        }
        Some(delta)
    }
}

impl Mouse {
    fn update_look(&mut self, delta: [i32; 2], now: Instant, elapsed: Duration, sensitivity: f32) {
        if delta != [0, 0] {
            self.last_motion = Some(now);
        }
        if self
            .last_motion
            .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(40))
        {
            self.velocity = [0.0; 2];
            self.stick = [0.0; 2];
            return;
        }
        let seconds = elapsed.as_secs_f32();
        let weight = 1.0 - (-seconds / 0.020).exp();
        for (v, d) in self
            .velocity
            .iter_mut()
            .zip([delta[0] as f32, -(delta[1] as f32)])
        {
            let target = d * sensitivity * 0.008 / seconds;
            *v += weight * (target - *v);
        }
        let length = self.velocity[0].hypot(self.velocity[1]);
        if length <= 0.001 {
            self.stick = [0.0; 2];
        } else {
            let gain = (0.24 + 0.76 * length.min(1.0)) / length;
            self.stick = self.velocity.map(|v| v * gain);
        }
    }
}

/// Legacy right-stick mouse sampler used only when `JAXE_NATIVE_MOUSE=0`.
pub(super) fn sample(keys: &[super::KeyState]) -> Option<PadState> {
    let b = current();
    if !b.enabled {
        return None;
    }
    let mut m = mouse();
    if crate::settings::menu_open() || crate::modules::lifecycle::mouse_dragging() {
        *m = Mouse::default();
        *wheel() = Wheel::default();
        return Some(PadState::default());
    }
    // SAFETY: plain foreground window queries.
    let hwnd = unsafe { wm::GetForegroundWindow() };
    let mut pid = 0;
    // SAFETY: valid pid out pointer.
    unsafe { wm::GetWindowThreadProcessId(hwnd, &mut pid) };
    if hwnd.is_null() || pid != std::process::id() {
        *m = Mouse::default();
        *wheel() = Wheel::default();
        return Some(PadState::default());
    }
    if m.window != hwnd as usize {
        *m = Mouse {
            window: hwnd as usize,
            ..Default::default()
        };
    }
    let now = Instant::now();
    let elapsed = m
        .last
        .map_or(Duration::from_millis(8), |last| now.duration_since(last));
    if elapsed >= Duration::from_millis(8) {
        let displacement = recenter(hwnd, m.centered);
        let delta = if m.centered {
            displacement.unwrap_or_default()
        } else {
            [0, 0]
        };
        m.centered = displacement.is_some();
        m.update_look(delta, now, elapsed, b.sensitivity);
        m.last = Some(now);
    }
    let wheel_key = poll_wheel_key();
    let layout = {
        // SAFETY: plain queries on the foreground window thread.
        let thread = unsafe { wm::GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) };
        unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout(thread) }
    };
    let held = |bound: BoundKey| match bound.vk {
        WHEEL_UP | WHEEL_DOWN => wheel_key == Some(bound.vk),
        _ if bound.scan != 0 => keys.iter().any(|key| key.scan_code == u32::from(bound.scan)),
        _ => {
            let vk = letter_in_layout(bound.vk, |scan| unsafe {
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
                    MAPVK_VSC_TO_VK, MapVirtualKeyExW,
                };
                MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK, layout)
            });
            if is_mouse_button(vk) {
                button_down(vk) || latched(vk)
            } else {
                // SAFETY: plain virtual-key query.
                let down = (unsafe { GetAsyncKeyState(i32::from(vk)) }) < 0;
                down || keys.iter().any(|key| key.virtual_key == vk)
            }
        }
    };
    let axes = b
        .axes
        .each_ref()
        .map(|keys| u8::from(keys.iter().copied().any(held)) as f32);
    let mut buttons = b
        .buttons
        .iter()
        .filter(|(vk, _)| held(*vk))
        .fold(0, |v, (_, bit)| v | bit);
    if b.focus.iter().copied().any(held) {
        buttons |= LEFT_STICK | RIGHT_STICK;
    }
    Some(PadState {
        buttons,
        left_trigger: axes[0],
        right_trigger: axes[1],
        left_x: axes[3] - axes[2],
        left_y: axes[5] - axes[4],
        right_x: look(axes[7] - axes[6], m.stick[0]),
        right_y: look(axes[9] - axes[8], m.stick[1]),
    })
}

fn look(keys: f32, mouse: f32) -> f32 {
    if keys != 0.0 { keys } else { mouse }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_saved_with_the_old_aircraft_fire_key_still_loads_and_drops_it() {
        let old = parse("MoveUp = W\nAircraftGear = P\nAircraftFire = Mouse1, Space\n").unwrap();
        assert_eq!(old.keys_for("AircraftGear"), [b'P']);
        assert!(old.keys_for("AircraftFire").is_empty());
        assert!(!old.to_ini().contains("AircraftFire"));
        assert!(!DEFAULT_BINDINGS.contains("AircraftFire"));
        assert!(CONTROLS.iter().all(|c| c.key != "AircraftFire"));
    }

    #[test]
    fn numpad_keys_round_trip_and_aircraft_defaults_fill_old_files() {
        for n in 0..=9u8 {
            let vk = key(&format!("Num{n}")).unwrap();
            assert_eq!(vk, 0x60 + n);
            assert_eq!(key(&format!("numpad{n}")), Some(vk));
            assert_eq!(vk_name(vk), format!("Num{n}"));
        }
        // A file from before the aircraft controls gets the defaults.
        let old = parse("MoveUp = W\n").unwrap();
        let keys = |name| old.keys_for(name);
        assert_eq!(keys("AircraftThrottleUp"), [b'W']);
        assert_eq!(keys("AircraftYawRight"), [b'D']);
        assert_eq!(keys("AircraftPitchDown"), [0x68]);
        assert_eq!(keys("AircraftRollRight"), [0x66]);
        assert_eq!(keys("AircraftGear"), [b'G']);
        // An explicit entry replaces them, `none` clears, and the file reads back the same.
        let mut b = parse("AircraftGear = P\nAircraftRollLeft = none\nAircraftPitchUp = Num2\n").unwrap();
        assert_eq!(b.keys_for("AircraftGear"), [b'P']);
        assert!(b.keys_for("AircraftRollLeft").is_empty());
        assert_eq!(b.keys_for("AircraftPitchUp"), [0x62]);
        assert!(b.set_keys_for("AircraftYawLeft", vec![b'Q', 0x67]));
        let again = parse(&b.to_ini()).unwrap();
        for (name, _) in AIRCRAFT {
            assert_eq!(again.keys_for(name), b.keys_for(name), "{name}");
        }
        // The built-in defaults list every aircraft control once.
        let defaults = Bindings::default();
        for (name, keys) in AIRCRAFT {
            assert_eq!(defaults.keys_for(name), keys, "{name}");
            assert!(CONTROLS.iter().any(|c| c.key == name), "{name} has no F10 row");
        }
    }

    #[test]
    fn an_old_file_gets_the_partial_trigger_keys() {
        let b = parse("A = Space").unwrap();
        for (i, (_, vk)) in ANALOG.iter().enumerate() {
            assert_eq!(b.analog[i], [BoundKey::plain(*vk)]);
        }
    }

    #[test]
    fn a_partial_trigger_default_already_in_use_stays_unbound() {
        let b = parse("RB = O\nLTLess = none").unwrap();
        assert!(b.keys_for("LightRT").is_empty());
        assert!(b.keys_for("LTLess").is_empty());
        assert_eq!(b.keys_for("LightLT"), [b'U']);
        assert_eq!(b.keys_for("RB"), [b'O']);
    }

    #[test]
    fn shared_driver_keys_warn_about_overlapping_throttle_bindings() {
        let mut b = Bindings::default();
        assert!(b.set_keys_for("OnFootHold", vec![b'O']));
        let conflicts = b.conflicts("LightRT");
        assert!(
            conflicts
                .iter()
                .any(|&(_, i)| CONTROLS[i].key == "OnFootHold")
        );
    }

    #[test]
    fn partial_trigger_keys_survive_saving() {
        let mut b = Bindings::default();
        assert!(b.set_keys_for("LightRT", vec![b'P']));
        assert!(b.set_keys_for("RTMore", Vec::new()));
        let back = parse(&b.to_ini()).unwrap();
        assert_eq!(back.analog, b.analog);
    }

    #[test]
    fn on_foot_hold_is_opt_in_and_clearing_it_restores_the_old_file_format() {
        let mut b = Bindings::default();
        let old = b.to_ini();
        assert!(!old.contains("OnFootHold"));
        assert!(parse(&old).unwrap().on_foot_hold.is_empty());
        assert!(standard_fps().on_foot_hold.is_empty());
        assert!(b.set_keys_for("OnFootHold", vec![b'P', 6]));
        let mut loaded = parse(&b.to_ini()).unwrap();
        assert_eq!(loaded.keys_for("OnFootHold"), [b'P', 6]);
        assert!(loaded.set_keys_for("OnFootHold", vec![]));
        assert_eq!(loaded.to_ini(), old);
        let upgraded = parse("OnFootHold = U").unwrap();
        assert!(upgraded.keys_for("LightLT").is_empty());
    }

    #[test]
    fn explicit_scroll_bindings_reserve_the_wheel() {
        assert!(!Bindings::default().uses_wheel());
        for key in [
            "DpadUp",
            "RT",
            "Camera",
            "Handbrake",
            "Focus",
            "RightStickMouse",
            "OnFootHold",
        ] {
            for direction in [WHEEL_UP, WHEEL_DOWN] {
                let mut bindings = Bindings::default();
                assert!(bindings.set_keys_for(key, vec![direction]));
                assert!(bindings.uses_wheel(), "{key}");
            }
        }
    }

    #[test]
    fn default_profile_round_trips_cleanly() {
        let b = parse(DEFAULT_BINDINGS).unwrap();
        assert!(b.enabled);
        assert_eq!(b.axes[1], [BoundKey::plain(1)]);
        assert_eq!(b.axes[0], [BoundKey::plain(2)]);
        assert!(b.buttons.contains(&(BoundKey::plain(b'F'), Y)));
        let serialized = b.to_ini();
        let b2 = parse(&serialized).unwrap();
        assert_eq!(b2.keys_for("Y"), vec![b'F']);
        assert_eq!(b2.keys_for("RT"), vec![1]);
        assert_eq!(b2.keys_for("A"), vec![32, 13]);
        assert_eq!(b2.keys_for("LS"), vec![16, b'H']);
        assert_eq!(b2.keys_for("B"), vec![17, 8]);
        assert_eq!(b2.keys_for("DpadLeft"), vec![b'Z', 37, b'3']);
        assert_eq!(b2.keys_for("X"), vec![b'R', b'X']);
        assert_eq!(b2.keys_for("RS"), vec![4, b'C']);
        assert_eq!(b2.keys_for("Focus"), vec![20, 5]);
        assert_eq!(b2.keys_for("DpadRight"), vec![b'E', 39, b'4']);
        assert_eq!(b2.keys_for("Handbrake"), vec![32]);
        assert_eq!(b2.keys_for("RightStickMouse"), vec![18]);
        assert_eq!(b2.keys_for("LookUp"), vec![b'I']);
        assert_eq!(b2.keys_for("LookDown"), vec![b'K']);
        assert_eq!(b2.keys_for("LookLeft"), vec![b'J']);
        assert_eq!(b2.keys_for("LookRight"), vec![b'L']);
        assert!((b2.mouse_sensitivity - DEFAULT_NATIVE_SENS).abs() < 1e-6);
        assert!(parse("RT=NotAKey").is_err());

        // Legacy bindings.ini without the new keys gets defaults automatically,
        // while explicit `= none` stays unbound.
        let legacy = parse("MoveUp = W\nA = Shift\n").unwrap();
        assert_eq!(legacy.keys_for("Handbrake"), vec![32]);
        assert_eq!(legacy.keys_for("Focus"), vec![20, 5]);
        assert_eq!(legacy.keys_for("RightStickMouse"), vec![18]);
        assert_eq!(legacy.keys_for("LookUp"), vec![b'I']);
        let cleared =
            parse("Handbrake = none\nFocus = none\nRightStickMouse = none\nLookUp = none\n")
                .unwrap();
        assert!(cleared.keys_for("Handbrake").is_empty());
        assert!(cleared.keys_for("Focus").is_empty());
        assert!(cleared.keys_for("RightStickMouse").is_empty());
        assert!(cleared.keys_for("LookUp").is_empty());
        assert_eq!(cleared.keys_for("LookDown"), vec![b'K']);
    }

    #[test]
    fn rebind_and_vk_name_round_trip() {
        let mut b = Bindings::default();
        assert!(b.set_keys_for("Y", vec![b'E']));
        assert!(b.set_keys_for("RT", vec![5])); // Mouse4
        assert!(b.set_keys_for("DpadUp", vec![WHEEL_UP]));
        let b2 = parse(&b.to_ini()).unwrap();
        assert_eq!(b2.keys_for("Y"), vec![b'E']);
        assert_eq!(b2.keys_for("RT"), vec![5]);
        assert_eq!(b2.keys_for("DpadUp"), vec![WHEEL_UP]);
        assert_eq!(vk_name(normalize_rebind_vk(0xA0)), "Shift");
        assert_eq!(vk_name(normalize_rebind_vk(0xA2)), "Ctrl");
    }

    #[test]
    fn continuous_motion_and_release() {
        let mut m = Mouse::default();
        let start = Instant::now();
        let dt = Duration::from_millis(8);
        m.update_look([1, 0], start, dt, 0.135);
        assert!(m.stick[0] > 0.24);
        for i in 1..12 {
            m.update_look([20, -20], start + dt * i, dt, 0.135);
        }
        assert!((m.stick[0] - m.stick[1]).abs() < 0.001);
        assert!((m.stick[0].hypot(m.stick[1]) - 1.0).abs() < 0.001);
        m.update_look([0, 0], start + dt * 12, dt, 0.135);
        assert!(m.stick[0] > 0.0);
        m.update_look([0, 0], start + dt * 17, dt, 0.135);
        assert_eq!(m.stick, [0.0; 2]);
    }

    #[test]
    fn a_late_poll_keeps_two_wheel_notches_apart() {
        let mut w = Wheel::default();
        w.scroll(2 * WHEEL_DELTA);
        assert_eq!(w.poll(0), Some(WHEEL_UP));
        // The poll thread stalls past both the press and its gap.
        let late = WHEEL_PULSE_MS + WHEEL_GAP_MS;
        assert_eq!(w.poll(late), None);
        assert_eq!(w.poll(late), None);
        assert_eq!(w.poll(late + 1), Some(WHEEL_UP));
        assert_eq!(w.poll(late + 1 + WHEEL_PULSE_MS), None);
        assert!(!w.pending());
    }

    #[test]
    fn wheel_notch_is_one_pulse_then_gap() {
        let mut w = Wheel::default();
        w.scroll(120);
        assert_eq!(w.poll(1000), Some(WHEEL_UP));
        assert_eq!(w.poll(1069), Some(WHEEL_UP));
        assert_eq!(w.poll(1070), None);
        w.scroll(-240);
        assert_eq!(w.poll(1080), None);
        assert_eq!(w.poll(1110), Some(WHEEL_DOWN));
        assert_eq!(w.poll(1179), Some(WHEEL_DOWN));
        assert_eq!(w.poll(1180), None);
        assert_eq!(w.poll(1219), None);
        assert_eq!(w.poll(1220), Some(WHEEL_DOWN));
        assert_eq!(w.poll(1290), None);
        assert_eq!(w.poll(2000), None);
    }
}
