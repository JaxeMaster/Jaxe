//! Clean-room XInput implementation (`xinput1_4.dll`, `xinput9_1_0.dll`,
//! `xinput1_3.dll`, `xinputuap.dll`) backed by per-slot controller snapshots
//! published from Jaxe's GameInput host layer.
#![allow(non_snake_case)]

use jaxe_probe::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
pub use crate::winerror::{
    ERROR_BAD_ARGUMENTS, ERROR_DEVICE_NOT_CONNECTED, ERROR_EMPTY, ERROR_SUCCESS,
};


pub const XUSER_MAX_COUNT: usize = 4;
pub const XUSER_INDEX_ANY: u32 = 0x0000_00FF;

pub const XINPUT_GAMEPAD_DPAD_UP: u16 = 0x0001;
pub const XINPUT_GAMEPAD_DPAD_DOWN: u16 = 0x0002;
pub const XINPUT_GAMEPAD_DPAD_LEFT: u16 = 0x0004;
pub const XINPUT_GAMEPAD_DPAD_RIGHT: u16 = 0x0008;
pub const XINPUT_GAMEPAD_START: u16 = 0x0010;
pub const XINPUT_GAMEPAD_BACK: u16 = 0x0020;
pub const XINPUT_GAMEPAD_LEFT_THUMB: u16 = 0x0040;
pub const XINPUT_GAMEPAD_RIGHT_THUMB: u16 = 0x0080;
pub const XINPUT_GAMEPAD_LEFT_SHOULDER: u16 = 0x0100;
pub const XINPUT_GAMEPAD_RIGHT_SHOULDER: u16 = 0x0200;
pub const XINPUT_GAMEPAD_A: u16 = 0x1000;
pub const XINPUT_GAMEPAD_B: u16 = 0x2000;
pub const XINPUT_GAMEPAD_X: u16 = 0x4000;
pub const XINPUT_GAMEPAD_Y: u16 = 0x8000;

const ALL_GAMEPAD_BUTTONS: u16 = XINPUT_GAMEPAD_DPAD_UP
    | XINPUT_GAMEPAD_DPAD_DOWN
    | XINPUT_GAMEPAD_DPAD_LEFT
    | XINPUT_GAMEPAD_DPAD_RIGHT
    | XINPUT_GAMEPAD_START
    | XINPUT_GAMEPAD_BACK
    | XINPUT_GAMEPAD_LEFT_THUMB
    | XINPUT_GAMEPAD_RIGHT_THUMB
    | XINPUT_GAMEPAD_LEFT_SHOULDER
    | XINPUT_GAMEPAD_RIGHT_SHOULDER
    | XINPUT_GAMEPAD_A
    | XINPUT_GAMEPAD_B
    | XINPUT_GAMEPAD_X
    | XINPUT_GAMEPAD_Y;

pub const XINPUT_DEVTYPE_GAMEPAD: u8 = 0x01;
pub const XINPUT_DEVSUBTYPE_GAMEPAD: u8 = 0x01;
pub const XINPUT_FLAG_GAMEPAD: u32 = 0x0000_0001;

pub const BATTERY_DEVTYPE_GAMEPAD: u8 = 0x00;
pub const BATTERY_DEVTYPE_HEADSET: u8 = 0x01;
pub const BATTERY_TYPE_DISCONNECTED: u8 = 0x00;
pub const BATTERY_TYPE_WIRED: u8 = 0x01;
pub const BATTERY_LEVEL_EMPTY: u8 = 0x00;
pub const BATTERY_LEVEL_FULL: u8 = 0x03;

// Standard GameInputGamepadButtons bit positions used by Jaxe's gameinput module.
const GAMEINPUT_MENU: u32 = 0x0001;
const GAMEINPUT_VIEW: u32 = 0x0002;
const GAMEINPUT_A: u32 = 0x0004;
const GAMEINPUT_B: u32 = 0x0008;
const GAMEINPUT_X: u32 = 0x0010;
const GAMEINPUT_Y: u32 = 0x0020;
const GAMEINPUT_DPAD_UP: u32 = 0x0040;
const GAMEINPUT_DPAD_DOWN: u32 = 0x0080;
const GAMEINPUT_DPAD_LEFT: u32 = 0x0100;
const GAMEINPUT_DPAD_RIGHT: u32 = 0x0200;
const GAMEINPUT_LEFT_SHOULDER: u32 = 0x0400;
const GAMEINPUT_RIGHT_SHOULDER: u32 = 0x0800;
const GAMEINPUT_LEFT_THUMBSTICK: u32 = 0x1000;
const GAMEINPUT_RIGHT_THUMBSTICK: u32 = 0x2000;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XINPUT_GAMEPAD {
    pub wButtons: u16,
    pub bLeftTrigger: u8,
    pub bRightTrigger: u8,
    pub sThumbLX: i16,
    pub sThumbLY: i16,
    pub sThumbRX: i16,
    pub sThumbRY: i16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XINPUT_STATE {
    pub dwPacketNumber: u32,
    pub Gamepad: XINPUT_GAMEPAD,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XINPUT_VIBRATION {
    pub wLeftMotorSpeed: u16,
    pub wRightMotorSpeed: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XINPUT_CAPABILITIES {
    pub Type: u8,
    pub SubType: u8,
    pub Flags: u16,
    pub Gamepad: XINPUT_GAMEPAD,
    pub Vibration: XINPUT_VIBRATION,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XINPUT_BATTERY_INFORMATION {
    pub BatteryType: u8,
    pub BatteryLevel: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XINPUT_KEYSTROKE {
    pub VirtualKey: u16,
    pub Unicode: u16,
    pub Flags: u16,
    pub UserIndex: u8,
    pub HidCode: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadSnapshot {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

impl PadSnapshot {
    fn to_gamepad(self) -> XINPUT_GAMEPAD {
        XINPUT_GAMEPAD {
            wButtons: self.buttons,
            bLeftTrigger: self.left_trigger,
            bRightTrigger: self.right_trigger,
            sThumbLX: self.thumb_lx,
            sThumbLY: self.thumb_ly,
            sThumbRX: self.thumb_rx,
            sThumbRY: self.thumb_ry,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Slot {
    connected: bool,
    packet_number: u32,
    state: PadSnapshot,
}

static SLOTS: Mutex<[Slot; XUSER_MAX_COUNT]> = Mutex::new(
    [Slot {
        connected: false,
        packet_number: 0,
        state: PadSnapshot {
            buttons: 0,
            left_trigger: 0,
            right_trigger: 0,
            thumb_lx: 0,
            thumb_ly: 0,
            thumb_rx: 0,
            thumb_ry: 0,
        },
    }; XUSER_MAX_COUNT],
);

static ENABLED: AtomicBool = AtomicBool::new(true);

/// Converts normalized GameInput button bits and analog axes into an XInput snapshot.
pub fn from_gameinput(
    buttons: u32,
    lt: f32,
    rt: f32,
    lx: f32,
    ly: f32,
    rx: f32,
    ry: f32,
) -> PadSnapshot {
    const MAP: [(u32, u16); 14] = [
        (GAMEINPUT_MENU, XINPUT_GAMEPAD_START),
        (GAMEINPUT_VIEW, XINPUT_GAMEPAD_BACK),
        (GAMEINPUT_A, XINPUT_GAMEPAD_A),
        (GAMEINPUT_B, XINPUT_GAMEPAD_B),
        (GAMEINPUT_X, XINPUT_GAMEPAD_X),
        (GAMEINPUT_Y, XINPUT_GAMEPAD_Y),
        (GAMEINPUT_DPAD_UP, XINPUT_GAMEPAD_DPAD_UP),
        (GAMEINPUT_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_DOWN),
        (GAMEINPUT_DPAD_LEFT, XINPUT_GAMEPAD_DPAD_LEFT),
        (GAMEINPUT_DPAD_RIGHT, XINPUT_GAMEPAD_DPAD_RIGHT),
        (GAMEINPUT_LEFT_SHOULDER, XINPUT_GAMEPAD_LEFT_SHOULDER),
        (GAMEINPUT_RIGHT_SHOULDER, XINPUT_GAMEPAD_RIGHT_SHOULDER),
        (GAMEINPUT_LEFT_THUMBSTICK, XINPUT_GAMEPAD_LEFT_THUMB),
        (GAMEINPUT_RIGHT_THUMBSTICK, XINPUT_GAMEPAD_RIGHT_THUMB),
    ];

    let mut xbuttons = 0u16;
    for (gi_bit, xi_bit) in MAP {
        if buttons & gi_bit != 0 {
            xbuttons |= xi_bit;
        }
    }

    PadSnapshot {
        buttons: xbuttons,
        left_trigger: trigger_u8(lt),
        right_trigger: trigger_u8(rt),
        thumb_lx: thumb_i16(lx),
        thumb_ly: thumb_i16(ly),
        thumb_rx: thumb_i16(rx),
        thumb_ry: thumb_i16(ry),
    }
}

fn trigger_u8(value: f32) -> u8 {
    if !value.is_finite() {
        return 0;
    }
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn thumb_i16(value: f32) -> i16 {
    if !value.is_finite() {
        return 0;
    }
    let clamped = value.clamp(-1.0, 1.0);
    if clamped >= 0.0 {
        (clamped * 32767.0).round() as i16
    } else {
        (clamped * 32768.0).round() as i16
    }
}

/// Updates slot `user_index` (`0..4`). Increments `dwPacketNumber` whenever the
/// connected status or snapshot values change. `None` marks the slot disconnected.
pub fn set_pad_state(user_index: usize, state: Option<PadSnapshot>) {
    if user_index >= XUSER_MAX_COUNT {
        return;
    }
    let mut slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    let slot = &mut slots[user_index];
    match state {
        Some(snapshot) => {
            if !slot.connected || slot.state != snapshot {
                slot.connected = true;
                slot.state = snapshot;
                slot.packet_number = slot.packet_number.wrapping_add(1);
            }
        }
        None => {
            if slot.connected {
                slot.connected = false;
                slot.state = PadSnapshot::default();
                slot.packet_number = slot.packet_number.wrapping_add(1);
            }
        }
    }
}

/// # Safety
/// `pState` is null or a writable [`XINPUT_STATE`].
pub unsafe extern "win64" fn XInputGetState(
    dwUserIndex: u32,
    pState: *mut XINPUT_STATE,
) -> u32 {
    if pState.is_null() {
        return ERROR_BAD_ARGUMENTS;
    }
    if dwUserIndex as usize >= XUSER_MAX_COUNT {
        return ERROR_DEVICE_NOT_CONNECTED;
    }
    let slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    let slot = slots[dwUserIndex as usize];
    drop(slots);
    if !slot.connected {
        return ERROR_DEVICE_NOT_CONNECTED;
    }
    let enabled = ENABLED.load(Ordering::Acquire);
    let gamepad = if enabled {
        slot.state.to_gamepad()
    } else {
        XINPUT_GAMEPAD::default()
    };
    // SAFETY: checked non-null; the caller guarantees writable XINPUT_STATE.
    unsafe {
        pState.write_unaligned(XINPUT_STATE {
            dwPacketNumber: slot.packet_number,
            Gamepad: gamepad,
        });
    }
    ERROR_SUCCESS
}

/// Ordinal 100 (`XInputGetStateEx`): identical binary layout and contract to [`XInputGetState`].
///
/// # Safety
/// `pState` is null or a writable [`XINPUT_STATE`].
pub unsafe extern "win64" fn XInputGetStateEx(
    dwUserIndex: u32,
    pState: *mut XINPUT_STATE,
) -> u32 {
    // SAFETY: forwarded with identical contract.
    unsafe { XInputGetState(dwUserIndex, pState) }
}

/// # Safety
/// `pVibration` is null or a readable [`XINPUT_VIBRATION`].
pub unsafe extern "win64" fn XInputSetState(
    dwUserIndex: u32,
    pVibration: *const XINPUT_VIBRATION,
) -> u32 {
    if pVibration.is_null() {
        return ERROR_BAD_ARGUMENTS;
    }
    if dwUserIndex as usize >= XUSER_MAX_COUNT {
        return ERROR_DEVICE_NOT_CONNECTED;
    }
    let connected = SLOTS.lock().unwrap_or_else(|e| e.into_inner())[dwUserIndex as usize].connected;
    if !connected {
        return ERROR_DEVICE_NOT_CONNECTED;
    }
    ERROR_SUCCESS
}

/// # Safety
/// `pCapabilities` is null or a writable [`XINPUT_CAPABILITIES`].
pub unsafe extern "win64" fn XInputGetCapabilities(
    dwUserIndex: u32,
    dwFlags: u32,
    pCapabilities: *mut XINPUT_CAPABILITIES,
) -> u32 {
    if pCapabilities.is_null() || (dwFlags & !XINPUT_FLAG_GAMEPAD) != 0 {
        return ERROR_BAD_ARGUMENTS;
    }
    if dwUserIndex as usize >= XUSER_MAX_COUNT {
        return ERROR_DEVICE_NOT_CONNECTED;
    }
    let connected = SLOTS.lock().unwrap_or_else(|e| e.into_inner())[dwUserIndex as usize].connected;
    if !connected {
        return ERROR_DEVICE_NOT_CONNECTED;
    }
    // SAFETY: checked non-null; the caller guarantees writable XINPUT_CAPABILITIES.
    unsafe {
        pCapabilities.write_unaligned(XINPUT_CAPABILITIES {
            Type: XINPUT_DEVTYPE_GAMEPAD,
            SubType: XINPUT_DEVSUBTYPE_GAMEPAD,
            Flags: 0,
            Gamepad: XINPUT_GAMEPAD {
                wButtons: ALL_GAMEPAD_BUTTONS,
                bLeftTrigger: u8::MAX,
                bRightTrigger: u8::MAX,
                sThumbLX: 0xFFC0u16 as i16,
                sThumbLY: 0xFFC0u16 as i16,
                sThumbRX: 0xFFC0u16 as i16,
                sThumbRY: 0xFFC0u16 as i16,
            },
            Vibration: XINPUT_VIBRATION {
                wLeftMotorSpeed: 0xFF00,
                wRightMotorSpeed: 0xFF00,
            },
        });
    }
    ERROR_SUCCESS
}

pub extern "win64" fn XInputEnable(enable: i32) {
    ENABLED.store(enable != 0, Ordering::Release);
}

/// # Safety
/// `pBattery` is null or a writable [`XINPUT_BATTERY_INFORMATION`].
pub unsafe extern "win64" fn XInputGetBatteryInformation(
    dwUserIndex: u32,
    devType: u8,
    pBattery: *mut XINPUT_BATTERY_INFORMATION,
) -> u32 {
    if pBattery.is_null() {
        return ERROR_BAD_ARGUMENTS;
    }
    if dwUserIndex as usize >= XUSER_MAX_COUNT {
        return ERROR_DEVICE_NOT_CONNECTED;
    }
    let connected = SLOTS.lock().unwrap_or_else(|e| e.into_inner())[dwUserIndex as usize].connected;
    if !connected {
        return ERROR_DEVICE_NOT_CONNECTED;
    }
    let info = match devType {
        BATTERY_DEVTYPE_GAMEPAD => XINPUT_BATTERY_INFORMATION {
            BatteryType: BATTERY_TYPE_WIRED,
            BatteryLevel: BATTERY_LEVEL_FULL,
        },
        BATTERY_DEVTYPE_HEADSET => XINPUT_BATTERY_INFORMATION {
            BatteryType: BATTERY_TYPE_DISCONNECTED,
            BatteryLevel: BATTERY_LEVEL_EMPTY,
        },
        _ => return ERROR_BAD_ARGUMENTS,
    };
    // SAFETY: checked non-null; the caller guarantees writable XINPUT_BATTERY_INFORMATION.
    unsafe {
        pBattery.write_unaligned(info);
    }
    ERROR_SUCCESS
}

/// # Safety
/// `pKeystroke` is null or a writable [`XINPUT_KEYSTROKE`].
pub unsafe extern "win64" fn XInputGetKeystroke(
    dwUserIndex: u32,
    dwReserved: u32,
    pKeystroke: *mut XINPUT_KEYSTROKE,
) -> u32 {
    if pKeystroke.is_null() || dwReserved != 0 {
        return ERROR_BAD_ARGUMENTS;
    }
    let slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    let connected = if dwUserIndex == XUSER_INDEX_ANY {
        slots.iter().any(|slot| slot.connected)
    } else if (dwUserIndex as usize) < XUSER_MAX_COUNT {
        slots[dwUserIndex as usize].connected
    } else {
        false
    };
    if connected {
        ERROR_EMPTY
    } else {
        ERROR_DEVICE_NOT_CONNECTED
    }
}

fn is_xinput_dll(dll: &str) -> bool {
    dll.eq_ignore_ascii_case("xinput1_4.dll")
        || dll.eq_ignore_ascii_case("xinput9_1_0.dll")
        || dll.eq_ignore_ascii_case("xinput1_3.dll")
        || dll.eq_ignore_ascii_case("xinputuap.dll")
}

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Returns true once a guest module has resolved an XInput export.
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub fn resolve(dll: &str, name: &str) -> Option<usize> {
    if !is_xinput_dll(dll) {
        return None;
    }
    let addr = match name {
        "XInputGetState" => XInputGetState as *const () as usize,
        "XInputGetStateEx" | "#100" => XInputGetStateEx as *const () as usize,
        "XInputSetState" => XInputSetState as *const () as usize,
        "XInputGetCapabilities" => XInputGetCapabilities as *const () as usize,
        "XInputEnable" => XInputEnable as *const () as usize,
        "XInputGetBatteryInformation" => XInputGetBatteryInformation as *const () as usize,
        "XInputGetKeystroke" => XInputGetKeystroke as *const () as usize,
        _ => return None,
    };
    ACTIVE.store(true, Ordering::Release);
    Some(addr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};


    #[test]
    fn win64_abi_sizes_and_field_offsets_match_xinput_spec() {
        assert_eq!(size_of::<XINPUT_GAMEPAD>(), 12);
        assert_eq!(offset_of!(XINPUT_GAMEPAD, wButtons), 0);
        assert_eq!(offset_of!(XINPUT_GAMEPAD, bLeftTrigger), 2);
        assert_eq!(offset_of!(XINPUT_GAMEPAD, bRightTrigger), 3);
        assert_eq!(offset_of!(XINPUT_GAMEPAD, sThumbLX), 4);
        assert_eq!(offset_of!(XINPUT_GAMEPAD, sThumbLY), 6);
        assert_eq!(offset_of!(XINPUT_GAMEPAD, sThumbRX), 8);
        assert_eq!(offset_of!(XINPUT_GAMEPAD, sThumbRY), 10);

        assert_eq!(size_of::<XINPUT_STATE>(), 16);
        assert_eq!(offset_of!(XINPUT_STATE, dwPacketNumber), 0);
        assert_eq!(offset_of!(XINPUT_STATE, Gamepad), 4);

        assert_eq!(size_of::<XINPUT_VIBRATION>(), 4);
        assert_eq!(offset_of!(XINPUT_VIBRATION, wLeftMotorSpeed), 0);
        assert_eq!(offset_of!(XINPUT_VIBRATION, wRightMotorSpeed), 2);

        assert_eq!(size_of::<XINPUT_CAPABILITIES>(), 20);
        assert_eq!(offset_of!(XINPUT_CAPABILITIES, Type), 0);
        assert_eq!(offset_of!(XINPUT_CAPABILITIES, SubType), 1);
        assert_eq!(offset_of!(XINPUT_CAPABILITIES, Flags), 2);
        assert_eq!(offset_of!(XINPUT_CAPABILITIES, Gamepad), 4);
        assert_eq!(offset_of!(XINPUT_CAPABILITIES, Vibration), 16);

        assert_eq!(size_of::<XINPUT_BATTERY_INFORMATION>(), 2);
        assert_eq!(offset_of!(XINPUT_BATTERY_INFORMATION, BatteryType), 0);
        assert_eq!(offset_of!(XINPUT_BATTERY_INFORMATION, BatteryLevel), 1);

        assert_eq!(size_of::<XINPUT_KEYSTROKE>(), 8);
        assert_eq!(offset_of!(XINPUT_KEYSTROKE, VirtualKey), 0);
        assert_eq!(offset_of!(XINPUT_KEYSTROKE, Unicode), 2);
        assert_eq!(offset_of!(XINPUT_KEYSTROKE, Flags), 4);
        assert_eq!(offset_of!(XINPUT_KEYSTROKE, UserIndex), 6);
        assert_eq!(offset_of!(XINPUT_KEYSTROKE, HidCode), 7);
    }

    #[test]
    fn from_gameinput_maps_all_buttons_and_clamps_analog_axes() {
        let button_cases: [(&str, u32, u16); 14] = [
            ("menu->start", 0x0001, 0x0010),
            ("view->back", 0x0002, 0x0020),
            ("a", 0x0004, 0x1000),
            ("b", 0x0008, 0x2000),
            ("x", 0x0010, 0x4000),
            ("y", 0x0020, 0x8000),
            ("dpad_up", 0x0040, 0x0001),
            ("dpad_down", 0x0080, 0x0002),
            ("dpad_left", 0x0100, 0x0004),
            ("dpad_right", 0x0200, 0x0008),
            ("lb", 0x0400, 0x0100),
            ("rb", 0x0800, 0x0200),
            ("ls", 0x1000, 0x0040),
            ("rs", 0x2000, 0x0080),
        ];
        for (name, gi_bit, want_xi) in button_cases {
            let snap = from_gameinput(gi_bit, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
            assert_eq!(snap.buttons, want_xi, "button case {name}");
        }

        let clamped_high = from_gameinput(0, 1.5, 1.0, 1.5, 1.0, 0.5, 0.0);
        assert_eq!(clamped_high.left_trigger, 255);
        assert_eq!(clamped_high.right_trigger, 255);
        assert_eq!(clamped_high.thumb_lx, 32767);
        assert_eq!(clamped_high.thumb_ly, 32767);
        assert_eq!(clamped_high.thumb_rx, 16384);
        assert_eq!(clamped_high.thumb_ry, 0);

        let clamped_low = from_gameinput(0, -0.5, f32::NAN, -1.5, -1.0, f32::INFINITY, -0.5);
        assert_eq!(clamped_low.left_trigger, 0);
        assert_eq!(clamped_low.right_trigger, 0);
        assert_eq!(clamped_low.thumb_lx, -32768);
        assert_eq!(clamped_low.thumb_ly, -32768);
        assert_eq!(clamped_low.thumb_rx, 0);
        assert_eq!(clamped_low.thumb_ry, -16384);
    }

    #[test]
    fn xinput_state_packet_numbers_enable_vibration_and_capabilities() {
        for slot in 0..XUSER_MAX_COUNT {
            set_pad_state(slot, None);
        }
        XInputEnable(1);

        let mut state = XINPUT_STATE::default();
        assert_eq!(
            unsafe { XInputGetState(0, &mut state) },
            ERROR_DEVICE_NOT_CONNECTED
        );
        assert_eq!(
            unsafe { XInputGetState(4, &mut state) },
            ERROR_DEVICE_NOT_CONNECTED
        );
        assert_eq!(
            unsafe { XInputGetState(0, std::ptr::null_mut()) },
            ERROR_BAD_ARGUMENTS
        );

        let snap1 = PadSnapshot {
            buttons: XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_START,
            left_trigger: 128,
            right_trigger: 255,
            thumb_lx: 12000,
            thumb_ly: -12000,
            thumb_rx: 32767,
            thumb_ry: -32768,
        };
        set_pad_state(0, Some(snap1));

        assert_eq!(unsafe { XInputGetState(0, &mut state) }, ERROR_SUCCESS);
        let pkt1 = state.dwPacketNumber;
        assert_ne!(pkt1, 0);
        assert_eq!(state.Gamepad.wButtons, snap1.buttons);
        assert_eq!(state.Gamepad.bLeftTrigger, 128);
        assert_eq!(state.Gamepad.bRightTrigger, 255);
        assert_eq!(state.Gamepad.sThumbLX, 12000);
        assert_eq!(state.Gamepad.sThumbRY, -32768);

        // Identical snapshot does not bump dwPacketNumber.
        set_pad_state(0, Some(snap1));
        assert_eq!(unsafe { XInputGetState(0, &mut state) }, ERROR_SUCCESS);
        assert_eq!(state.dwPacketNumber, pkt1);

        // Changed snapshot bumps dwPacketNumber.
        let snap2 = PadSnapshot {
            buttons: XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_B,
            ..snap1
        };
        set_pad_state(0, Some(snap2));
        assert_eq!(unsafe { XInputGetStateEx(0, &mut state) }, ERROR_SUCCESS);
        assert_eq!(state.dwPacketNumber, pkt1.wrapping_add(1));
        assert_eq!(state.Gamepad.wButtons, XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_B);

        let vib = XINPUT_VIBRATION {
            wLeftMotorSpeed: 0x4000,
            wRightMotorSpeed: 0x8000,
        };
        assert_eq!(unsafe { XInputSetState(0, &vib) }, ERROR_SUCCESS);
        assert_eq!(
            unsafe { XInputSetState(1, &vib) },
            ERROR_DEVICE_NOT_CONNECTED
        );

        // XInputEnable(FALSE) keeps slot connected while zeroing buttons and axes.
        XInputEnable(0);
        assert_eq!(unsafe { XInputGetState(0, &mut state) }, ERROR_SUCCESS);
        assert_eq!(state.Gamepad, XINPUT_GAMEPAD::default());
        XInputEnable(1);
        assert_eq!(unsafe { XInputGetState(0, &mut state) }, ERROR_SUCCESS);
        assert_eq!(state.Gamepad.wButtons, XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_B);

        // Capabilities, battery info, and keystroke on connected vs disconnected slots.
        let mut caps = XINPUT_CAPABILITIES::default();
        assert_eq!(
            unsafe { XInputGetCapabilities(0, XINPUT_FLAG_GAMEPAD, &mut caps) },
            ERROR_SUCCESS
        );
        assert_eq!(caps.Type, XINPUT_DEVTYPE_GAMEPAD);
        assert_eq!(caps.SubType, XINPUT_DEVSUBTYPE_GAMEPAD);
        assert_eq!(caps.Gamepad.wButtons, 0xF3FF);
        assert_eq!(
            unsafe { XInputGetCapabilities(1, 0, &mut caps) },
            ERROR_DEVICE_NOT_CONNECTED
        );

        let mut battery = XINPUT_BATTERY_INFORMATION::default();
        assert_eq!(
            unsafe { XInputGetBatteryInformation(0, BATTERY_DEVTYPE_GAMEPAD, &mut battery) },
            ERROR_SUCCESS
        );
        assert_eq!(battery.BatteryType, BATTERY_TYPE_WIRED);
        assert_eq!(battery.BatteryLevel, BATTERY_LEVEL_FULL);

        let mut keystroke = XINPUT_KEYSTROKE::default();
        assert_eq!(
            unsafe { XInputGetKeystroke(0, 0, &mut keystroke) },
            ERROR_EMPTY
        );
        assert_eq!(
            unsafe { XInputGetKeystroke(1, 0, &mut keystroke) },
            ERROR_DEVICE_NOT_CONNECTED
        );
        assert_eq!(
            unsafe { XInputGetKeystroke(XUSER_INDEX_ANY, 0, &mut keystroke) },
            ERROR_EMPTY
        );

        // Disconnecting slot returns ERROR_DEVICE_NOT_CONNECTED again.
        set_pad_state(0, None);
        assert_eq!(
            unsafe { XInputGetState(0, &mut state) },
            ERROR_DEVICE_NOT_CONNECTED
        );
        assert_eq!(
            unsafe { XInputGetKeystroke(XUSER_INDEX_ANY, 0, &mut keystroke) },
            ERROR_DEVICE_NOT_CONNECTED
        );

        for slot in 0..XUSER_MAX_COUNT {
            set_pad_state(slot, None);
        }
        XInputEnable(1);
    }

    #[test]
    fn resolve_matches_supported_xinput_dlls_and_ordinal_100() {
        for dll in [
            "xinput1_4.dll",
            "XINPUT1_4.DLL",
            "xinput9_1_0.dll",
            "xinput1_3.dll",
            "xinputuap.dll",
        ] {
            assert_eq!(
                resolve(dll, "XInputGetState"),
                Some(XInputGetState as *const () as usize),
                "dll {dll}"
            );
            assert_eq!(resolve(dll, "UnknownExport"), None, "dll {dll}");
        }
        assert_eq!(
            resolve("xinput1_3.dll", "#100"),
            Some(XInputGetStateEx as *const () as usize)
        );
        assert_eq!(resolve("user32.dll", "XInputGetState"), None);
    }
}
