//! Native 1:1 raw mouse aiming, radial wheel, pause/shop menu cursor, and
//! interactive map drag/zoom state machine.
//!
//! Ported from another GPL-3.0 project (//! GPL-3.0-or-later) and adapted for `jaxe`.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use crate::mousehook::VehicleSeat;

use super::mnk::BoundKey;
use super::{analog, mnk};
use super::{
    A, B, DOWN, KeyState, LEFT_SHOULDER, LEFT_STICK, PADS, PadState, RIGHT_SHOULDER, RIGHT_STICK,
    UP, X, lock, now,
};

const DEFAULT_WHEEL_SENS: f32 = 0.008;
const MIN_WHEEL_SENS: f32 = 0.0005;
const MAX_WHEEL_SENS: f32 = 0.1;
/// If `look_pull` has not fired for this long during captured gameplay, the
/// camera is locked (e.g., carjacking / fishing / lockpicking minigame) and
/// mouse deltas automatically feed the virtual Right Stick. Longer than a slow
/// frame: its camera asks late, and the movement made meanwhile is its turn.
const AUTO_RIGHT_STICK_IDLE_US: u64 = 250_000;
const DEFAULT_MAP_DRAG_SENS: f32 = 2.5;
const MIN_MAP_DRAG_SENS: f32 = 0.05;
const MAX_MAP_DRAG_SENS: f32 = 50.0;
const MAP_DRAG_THRESHOLD_SQ: i32 = 16; // 4 px drag deadzone
const WHEEL_DEADZONE: f32 = 0.28;
const WHEEL_MIN_DEFLECTION: f32 = 0.90;
const WHEEL_MIN_PHASE_US: u64 = 45_000;
const WHEEL_STALL_CAP_US: u64 = 500_000;
const UI_PHASE_MIN_US: u64 = 12_000;
const UI_PHASE_FALLBACK_US: u64 = 80_000;
const HALF_F32_BITS: u32 = 0x3f00_0000;

static WHEEL_SCROLL_INVERT: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("JAXE_WHEEL_SCROLL_INVERT").is_some_and(|v| v == "1"));
static MAP_DRAG_INVERT: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("JAXE_MAP_DRAG_INVERT").is_some_and(|v| v == "1"));
static WHEEL_HOLD_ON: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("JAXE_WHEEL_HOLD").is_some_and(|v| v == "1"));
static KEY_STICK_MENU: LazyLock<f32> = LazyLock::new(|| {
    std::env::var("JAXE_KEY_STICK_MENU")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.5)
        .clamp(0.1, 1.0)
});
static WHEEL_SENS_BITS: LazyLock<AtomicU32> = LazyLock::new(|| {
    let sens = std::env::var("JAXE_WHEEL_SENS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(DEFAULT_WHEEL_SENS)
        .clamp(MIN_WHEEL_SENS, MAX_WHEEL_SENS);
    AtomicU32::new(sens.to_bits())
});
static MAP_DRAG_SENS_BITS: LazyLock<AtomicU32> = LazyLock::new(|| {
    let sens = std::env::var("JAXE_MAP_DRAG_SENS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(DEFAULT_MAP_DRAG_SENS)
        .clamp(MIN_MAP_DRAG_SENS, MAX_MAP_DRAG_SENS);
    AtomicU32::new(sens.to_bits())
});

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct PadOverlay {
    pub(super) pad: PadState,
    pub(super) lt_override: Option<f32>,
    pub(super) rt_override: Option<f32>,
    pub(super) seat: VehicleSeat,
    pub(super) cinematic: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum WheelPhase {
    #[default]
    Idle,
    PreRelease {
        rt: bool,
        start_us: u64,
        start_engine_ms: Option<u32>,
    },
    Pulse {
        rt: bool,
        start_us: u64,
        start_engine_ms: Option<u32>,
    },
    Gap {
        rt: bool,
        start_us: u64,
        start_engine_ms: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, Default)]
struct WheelState {
    active: bool,
    cursor_initialized: bool,
    cx: f32,
    cy: f32,
    wheel_rem: i32,
    scroll_steps: i32,
    phase: WheelPhase,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct RadialWheelOut {
    right_x: f32,
    right_y: f32,
    lt_override: Option<f32>,
    rt_override: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default)]
struct WheelStepCtx {
    now_us: u64,
    engine_time_ms: Option<u32>,
    pad_delivered_ts: u64,
    base_lt: f32,
    base_rt: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct RightStickMouseState {
    active: bool,
    automatic: bool,
    cx: f32,
    cy: f32,
    motion_until_us: u64,
}

static RIGHT_STICK_STATE: Mutex<RightStickMouseState> = Mutex::new(RightStickMouseState {
    active: false,
    automatic: false,
    cx: 0.0,
    cy: 0.0,
    motion_until_us: 0,
});
/// The mouse's left stick while the door snap gun's step runs ([`crate::snapgun`]).
static SNAP_GUN_STICK: Mutex<RightStickMouseState> = Mutex::new(RightStickMouseState {
    active: false,
    automatic: false,
    cx: 0.0,
    cy: 0.0,
    motion_until_us: 0,
});
static LAST_LOOK_PULL_US: AtomicU64 = AtomicU64::new(0);
static RIGHT_STICK_MOUSE_HELD: AtomicBool = AtomicBool::new(false);
static CACHED_RADIAL_WHEEL_ACTIVE: AtomicBool = AtomicBool::new(false);

static WHEEL_STATE: Mutex<WheelState> = Mutex::new(WheelState {
    active: false,
    cursor_initialized: false,
    cx: 0.0,
    cy: 0.0,
    wheel_rem: 0,
    scroll_steps: 0,
    phase: WheelPhase::Idle,
});

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MapDragStep {
    pub prev_norm: [f32; 2],
    pub cur_norm: [f32; 2],
    pub dx_px: i32,
    pub dy_px: i32,
}

static PAD_DELIVERED_TS: AtomicU64 = AtomicU64::new(0);
static WAS_MENU_OPEN: AtomicBool = AtomicBool::new(false);
static USER_WANT_CAPTURE: AtomicBool = AtomicBool::new(true);
static CAPTURED: AtomicBool = AtomicBool::new(false);
static SWALLOW_LMB: AtomicBool = AtomicBool::new(false);
static SWALLOW_RMB: AtomicBool = AtomicBool::new(false);
static SWALLOW_MMB: AtomicBool = AtomicBool::new(false);
static WHEEL_HOLD_LATCH: AtomicBool = AtomicBool::new(false);
static ON_FOOT_HELD: AtomicBool = AtomicBool::new(false);
static GAME_HWND: AtomicUsize = AtomicUsize::new(0);
static RAW_DX: AtomicI32 = AtomicI32::new(0);
static RAW_DY: AtomicI32 = AtomicI32::new(0);
static MAP_DRAG_DX: AtomicI32 = AtomicI32::new(0);
static MAP_DRAG_DY: AtomicI32 = AtomicI32::new(0);
static MAP_DRAG_STEP: Mutex<Option<MapDragStep>> = Mutex::new(None);
static MAP_ZOOM_WHEEL_DELTA: AtomicI32 = AtomicI32::new(0);
static MAP_MOUSE_CURSOR_ACTIVE: AtomicBool = AtomicBool::new(false);
static MAP_RETICLE_ACTIVE: AtomicBool = AtomicBool::new(false);
static UI_CURSOR_NX_BITS: AtomicU32 = AtomicU32::new(HALF_F32_BITS);
static UI_CURSOR_NY_BITS: AtomicU32 = AtomicU32::new(HALF_F32_BITS);
static LAST_CLIENT_XY: Mutex<Option<(i32, i32)>> = Mutex::new(None);
static MENU_HOVER_SEQ: AtomicU64 = AtomicU64::new(0);
static MENU_HOVER_CONSUMED_SEQ: AtomicU64 = AtomicU64::new(0);
static MAP_CURSOR_SEQ: AtomicU64 = AtomicU64::new(0);
static MAP_CURSOR_CONSUMED_SEQ: AtomicU64 = AtomicU64::new(0);
// Filter before counts enter either the viewport prediction or the look
// block. Once a gesture starts, pass even one-count corrections unchanged.
static LOOK_THRESHOLD: AtomicU32 = AtomicU32::new(0);
static DRIVING_LOOK: Mutex<DrivingLook> = Mutex::new(DrivingLook::idle());

#[derive(Clone, Copy)]
struct DrivingLook {
    pending: (i32, i32),
    since: u64,
    active: bool,
}

impl DrivingLook {
    const fn idle() -> Self {
        Self { pending: (0, 0), since: 0, active: false }
    }

    fn motion(&mut self, dx: i32, dy: i32, us: u64, threshold: u32) -> (i32, i32) {
        // Use a bounded window, so sparse sensor noise cannot accumulate
        // forever. Opposite counts cancel. Deliver the entire first gesture.
        if us.saturating_sub(self.since) > 100_000 {
            *self = Self::idle();
        }
        if self.active {
            // Tiny corrections pass during a gesture but background noise
            // alone must not extend this grace period indefinitely.
            if dx.unsigned_abs().max(dy.unsigned_abs()) >= threshold {
                self.since = us;
            }
            return (dx, dy);
        }
        if self.pending == (0, 0) {
            self.since = us;
        }
        let x = self.pending.0.saturating_add(dx);
        let y = self.pending.1.saturating_add(dy);
        if x.unsigned_abs().max(y.unsigned_abs()) < threshold {
            self.pending = (x, y);
            return (0, 0);
        }
        self.active = true;
        self.since = us;
        (x, y)
    }
}

fn look_threshold(driving: bool, pad: bool) -> u32 {
    match (driving, pad) {
        (false, _) => 0,
        (true, false) => 2,
        (true, true) => 4,
    }
}

fn set_look_threshold(threshold: u32) {
    let previous = LOOK_THRESHOLD.load(Ordering::Relaxed);
    if previous != threshold {
        // Do not lose a slow gesture as throttle pressure changes.
        if threshold == 0 || previous == 0 {
            *lock(&DRIVING_LOOK) = DrivingLook::idle();
        }
        LOOK_THRESHOLD.store(threshold, Ordering::Relaxed);
    }
}

fn queue_motion(dx: i32, dy: i32, relative: bool) {
    if (dx, dy) == (0, 0) {
        return;
    }
    let threshold = LOOK_THRESHOLD.load(Ordering::Relaxed);
    let (dx, dy) = if threshold != 0 && !right_stick_mouse_active() && !cached_radial_wheel_active() {
        lock(&DRIVING_LOOK).motion(dx, dy, now(), threshold)
    } else {
        (dx, dy)
    };
    if (dx, dy) == (0, 0) {
        return;
    }
    if relative {
        super::prompts::motion(dx, dy);
    }
    RAW_DX.fetch_add(dx, Ordering::Relaxed);
    RAW_DY.fetch_add(dy, Ordering::Relaxed);
}

static BLEND_LATCH: Mutex<(usize, u64, i32, i32)> = Mutex::new((0, 0, 0, 0));

pub(super) fn note_pad_delivered(ts: u64) {
    PAD_DELIVERED_TS.fetch_max(ts, Ordering::Relaxed);
}

/// The time of the newest pad reading the title took.
pub(super) fn pad_delivered() -> u64 {
    PAD_DELIVERED_TS.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum UiMode {
    #[default]
    None,
    Menu,
    Map,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InputMode {
    SettingsMenu,
    Map,
    Menu,
    RadialWheel,
    Gameplay,
    Idle,
}

fn resolve_input_mode(
    menu_open: bool,
    map_active: bool,
    menu_or_paused: bool,
    radial_wheel_active: bool,
    captured: bool,
) -> InputMode {
    if menu_open {
        InputMode::SettingsMenu
    } else if map_active {
        InputMode::Map
    } else if menu_or_paused {
        InputMode::Menu
    } else if radial_wheel_active && captured {
        InputMode::RadialWheel
    } else if captured {
        InputMode::Gameplay
    } else {
        InputMode::Idle
    }
}

fn resolve_ui_mode(
    menu_open: bool,
    menu_mouse: bool,
    map_active: bool,
    menu_or_paused: bool,
) -> UiMode {
    if menu_open || !menu_mouse {
        UiMode::None
    } else if map_active {
        UiMode::Map
    } else if menu_or_paused {
        UiMode::Menu
    } else {
        UiMode::None
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum UiWheelPhase {
    #[default]
    Idle,
    Pulse {
        positive: bool,
        start_us: u64,
        start_engine_ms: Option<u32>,
    },
    Gap {
        positive: bool,
        start_us: u64,
        start_engine_ms: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct BtnPulse {
    button: u32,
    start_us: u64,
    start_engine_ms: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default)]
struct PhysMouseButtons {
    lmb: bool,
    rmb: bool,
    mmb: bool,
    xb1: bool,
    xb2: bool,
}

#[derive(Clone, Debug, Default)]
struct UiState {
    mode: UiMode,
    swallow_entry_lmb: bool,
    swallow_entry_rmb: bool,
    swallow_entry_mmb: bool,
    lmb_down: bool,
    lmb_origin: (i32, i32),
    lmb_last: (i32, i32),
    lmb_origin_norm: [f32; 2],
    lmb_last_norm: [f32; 2],
    lmb_dragged: bool,
    mmb_down: bool,
    mmb_origin: (i32, i32),
    mmb_last: (i32, i32),
    mmb_origin_norm: [f32; 2],
    mmb_last_norm: [f32; 2],
    mmb_dragged: bool,
    rmb_down: bool,
    xb1_down: bool,
    xb2_down: bool,
    pulses: Vec<BtnPulse>,
    wheel_rem: i32,
    wheel_steps: i32,
    wheel_phase: UiWheelPhase,
}

impl UiState {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn is_map_dragging(&self) -> bool {
        self.mode == UiMode::Map && (self.lmb_dragged || self.mmb_dragged)
    }

    fn is_map_button_held(&self) -> bool {
        self.mode == UiMode::Map && (self.lmb_down || self.mmb_down)
    }

    fn sync_mode(
        &mut self,
        next: UiMode,
        physical_lmb: bool,
        physical_rmb: bool,
        physical_mmb: bool,
    ) -> bool {
        if self.mode == next {
            return false;
        }
        let was_dragging = self.is_map_dragging();
        self.reset();
        self.mode = next;
        if next != UiMode::None {
            self.swallow_entry_lmb = physical_lmb;
            self.swallow_entry_rmb = physical_rmb;
            self.swallow_entry_mmb = physical_mmb;
        }
        was_dragging
    }

    fn push_pulse(&mut self, button: u32, ctx: WheelStepCtx) {
        self.pulses.retain(|p| p.button != button);
        self.pulses.push(BtnPulse {
            button,
            start_us: ctx.now_us,
            start_engine_ms: ctx.engine_time_ms,
        });
    }

    fn on_lmb_down_norm(
        &mut self,
        mode: UiMode,
        x: i32,
        y: i32,
        norm: [f32; 2],
        ctx: WheelStepCtx,
    ) {
        if mode == UiMode::None {
            self.reset();
            return;
        }
        self.mode = mode;
        if self.swallow_entry_lmb {
            return;
        }
        self.lmb_down = true;
        self.lmb_origin = (x, y);
        self.lmb_last = (x, y);
        self.lmb_origin_norm = norm;
        self.lmb_last_norm = norm;
        self.lmb_dragged = false;
        if mode == UiMode::Menu {
            self.push_pulse(A, ctx);
        }
    }

    fn on_mouse_move_with_norm(
        &mut self,
        mode: UiMode,
        x: i32,
        y: i32,
        cur_norm: [f32; 2],
    ) -> (i32, i32, bool, [f32; 2]) {
        if mode != UiMode::Map {
            return (0, 0, false, cur_norm);
        }
        self.mode = mode;
        let was_dragging = self.lmb_dragged || self.mmb_dragged;
        let mut dx = 0;
        let mut dy = 0;
        let mut moved_from_lmb = false;
        let mut step_prev_norm = cur_norm;

        if self.lmb_down {
            if !self.lmb_dragged {
                let ddx = x - self.lmb_origin.0;
                let ddy = y - self.lmb_origin.1;
                if ddx * ddx + ddy * ddy >= MAP_DRAG_THRESHOLD_SQ {
                    self.lmb_dragged = true;
                    self.lmb_last = (x, y);
                    dx += ddx;
                    dy += ddy;
                    moved_from_lmb = true;
                    step_prev_norm = self.lmb_origin_norm;
                    self.lmb_last_norm = cur_norm;
                }
            } else {
                dx += x - self.lmb_last.0;
                dy += y - self.lmb_last.1;
                self.lmb_last = (x, y);
                moved_from_lmb = true;
                step_prev_norm = self.lmb_last_norm;
                self.lmb_last_norm = cur_norm;
            }
        }

        if self.mmb_down {
            if !self.mmb_dragged {
                let ddx = x - self.mmb_origin.0;
                let ddy = y - self.mmb_origin.1;
                if ddx * ddx + ddy * ddy >= MAP_DRAG_THRESHOLD_SQ {
                    self.mmb_dragged = true;
                    self.mmb_last = (x, y);
                    if !moved_from_lmb {
                        dx += ddx;
                        dy += ddy;
                        step_prev_norm = self.mmb_origin_norm;
                    }
                    self.mmb_last_norm = cur_norm;
                }
            } else {
                if !moved_from_lmb {
                    dx += x - self.mmb_last.0;
                    dy += y - self.mmb_last.1;
                    step_prev_norm = self.mmb_last_norm;
                }
                self.mmb_last = (x, y);
                self.mmb_last_norm = cur_norm;
            }
        }

        let now_dragging = self.lmb_dragged || self.mmb_dragged;
        (dx, dy, !was_dragging && now_dragging, step_prev_norm)
    }

    fn on_lmb_up(&mut self, mode: UiMode, ctx: WheelStepCtx) -> bool {
        self.swallow_entry_lmb = false;
        let was_down = std::mem::replace(&mut self.lmb_down, false);
        let was_dragged = std::mem::replace(&mut self.lmb_dragged, false);
        if mode == UiMode::Map && was_down && !was_dragged {
            self.push_pulse(A, ctx);
        }
        was_dragged && !self.mmb_dragged
    }

    fn on_mmb_down_norm(&mut self, mode: UiMode, x: i32, y: i32, norm: [f32; 2]) {
        if mode != UiMode::Map {
            return;
        }
        self.mode = mode;
        if self.swallow_entry_mmb {
            return;
        }
        self.mmb_down = true;
        self.mmb_origin = (x, y);
        self.mmb_last = (x, y);
        self.mmb_origin_norm = norm;
        self.mmb_last_norm = norm;
        self.mmb_dragged = false;
    }

    fn on_mmb_up(&mut self, mode: UiMode, ctx: WheelStepCtx) -> bool {
        self.swallow_entry_mmb = false;
        let was_down = std::mem::replace(&mut self.mmb_down, false);
        let was_dragged = std::mem::replace(&mut self.mmb_dragged, false);
        if mode == UiMode::Map && was_down && !was_dragged {
            self.push_pulse(X, ctx);
        }
        was_dragged && !self.lmb_dragged
    }

    fn on_rmb_down(&mut self, mode: UiMode, ctx: WheelStepCtx) {
        if mode == UiMode::None {
            return;
        }
        self.mode = mode;
        if self.swallow_entry_rmb {
            return;
        }
        self.rmb_down = true;
        self.push_pulse(B, ctx);
    }

    fn on_rmb_up(&mut self) {
        self.swallow_entry_rmb = false;
        self.rmb_down = false;
    }

    fn on_xbutton_down(&mut self, mode: UiMode, button: u16, ctx: WheelStepCtx) {
        if mode == UiMode::None {
            return;
        }
        self.mode = mode;
        match button {
            1 => {
                self.xb1_down = true;
                self.push_pulse(LEFT_SHOULDER, ctx);
            }
            2 => {
                self.xb2_down = true;
                self.push_pulse(RIGHT_SHOULDER, ctx);
            }
            _ => {}
        }
    }

    fn on_xbutton_up(&mut self, button: u16) {
        match button {
            1 => self.xb1_down = false,
            2 => self.xb2_down = false,
            _ => {}
        }
    }

    fn queue_wheel(&mut self, mode: UiMode, delta: i16, invert: bool) {
        if mode == UiMode::None || delta == 0 {
            return;
        }
        self.mode = mode;
        let signed = if invert {
            -i32::from(delta)
        } else {
            i32::from(delta)
        };
        self.wheel_rem += signed;
        let notches = self.wheel_rem / 120;
        if notches != 0 {
            self.wheel_rem %= 120;
            self.wheel_steps = (self.wheel_steps + notches).clamp(-16, 16);
        }
    }

    fn step(
        &mut self,
        mode: UiMode,
        ctx: WheelStepCtx,
        phys: PhysMouseButtons,
    ) -> (PadState, bool) {
        if mode == UiMode::None {
            let was_dragging = self.is_map_dragging();
            self.reset();
            return (PadState::default(), was_dragging);
        }
        let prev_dragging = self.is_map_dragging();
        if !phys.lmb {
            // Async polling can see release before WM_LBUTTONUP. Whichever
            // arrives first consumes the press and resolves click vs drag.
            self.on_lmb_up(mode, ctx);
        }
        if !phys.rmb {
            self.swallow_entry_rmb = false;
            self.rmb_down = false;
        }
        if !phys.mmb {
            self.on_mmb_up(mode, ctx);
        }
        if !phys.xb1 {
            self.xb1_down = false;
        }
        if !phys.xb2 {
            self.xb2_down = false;
        }

        self.pulses.retain(|p| !ui_phase_ready(p.start_us, ctx));

        let mut buttons = self.pulses.iter().fold(0u32, |acc, p| acc | p.button);
        if mode == UiMode::Menu && self.lmb_down {
            buttons |= A;
        }
        if self.rmb_down {
            buttons |= B;
        }
        if self.xb1_down {
            buttons |= LEFT_SHOULDER;
        }
        if self.xb2_down {
            buttons |= RIGHT_SHOULDER;
        }

        let wheel_dir = match self.wheel_phase {
            UiWheelPhase::Idle => {
                if self.wheel_steps != 0 {
                    let positive = self.wheel_steps > 0;
                    self.wheel_steps += if positive { -1 } else { 1 };
                    self.wheel_phase = UiWheelPhase::Pulse {
                        positive,
                        start_us: ctx.now_us,
                        start_engine_ms: ctx.engine_time_ms,
                    };
                    Some(positive)
                } else {
                    None
                }
            }
            UiWheelPhase::Pulse {
                positive, start_us, ..
            } => {
                if ui_phase_ready(start_us, ctx) {
                    self.wheel_phase = UiWheelPhase::Gap {
                        positive,
                        start_us: ctx.now_us,
                        start_engine_ms: ctx.engine_time_ms,
                    };
                    None
                } else {
                    Some(positive)
                }
            }
            UiWheelPhase::Gap { start_us, .. } => {
                if ui_phase_ready(start_us, ctx) {
                    if self.wheel_steps != 0 {
                        let positive = self.wheel_steps > 0;
                        self.wheel_steps += if positive { -1 } else { 1 };
                        self.wheel_phase = UiWheelPhase::Pulse {
                            positive,
                            start_us: ctx.now_us,
                            start_engine_ms: ctx.engine_time_ms,
                        };
                        Some(positive)
                    } else {
                        self.wheel_phase = UiWheelPhase::Idle;
                        None
                    }
                } else {
                    None
                }
            }
        };

        let (mut left_trigger, mut right_trigger) = (0.0, 0.0);
        if let Some(positive) = wheel_dir {
            match mode {
                UiMode::Menu => {
                    buttons |= if positive { UP } else { DOWN };
                }
                UiMode::Map => {
                    if positive {
                        right_trigger = 1.0;
                    } else {
                        left_trigger = 1.0;
                    }
                }
                UiMode::None => {}
            }
        }

        let drag_ended = prev_dragging && !self.is_map_dragging();
        (
            PadState {
                buttons,
                left_trigger,
                right_trigger,
                ..Default::default()
            },
            drag_ended,
        )
    }
}

static UI_STATE: Mutex<UiState> = Mutex::new(UiState {
    mode: UiMode::None,
    swallow_entry_lmb: false,
    swallow_entry_rmb: false,
    swallow_entry_mmb: false,
    lmb_down: false,
    lmb_origin: (0, 0),
    lmb_last: (0, 0),
    lmb_origin_norm: [0.5, 0.5],
    lmb_last_norm: [0.5, 0.5],
    lmb_dragged: false,
    mmb_down: false,
    mmb_origin: (0, 0),
    mmb_last: (0, 0),
    mmb_origin_norm: [0.5, 0.5],
    mmb_last_norm: [0.5, 0.5],
    mmb_dragged: false,
    rmb_down: false,
    xb1_down: false,
    xb2_down: false,
    pulses: Vec::new(),
    wheel_rem: 0,
    wheel_steps: 0,
    wheel_phase: UiWheelPhase::Idle,
});

fn should_capture_mouse(enabled: bool, user_wants: bool, focused: bool, in_menu: bool) -> bool {
    enabled && user_wants && focused && !in_menu
}

fn swallow_on_capture(
    swallow_lmb_arg: bool,
    lmb_down: bool,
    rmb_down: bool,
    mmb_down: bool,
) -> (bool, bool, bool) {
    (swallow_lmb_arg || lmb_down, rmb_down, mmb_down)
}

fn map_drag_stick_fallback(dx: i32, dy: i32, sens: f32, invert: bool) -> (f32, f32) {
    if dx == 0 && dy == 0 {
        return (0.0, 0.0);
    }
    let sign = if invert { -1.0 } else { 1.0 };
    let scale = (sens * 0.025).clamp(0.01, 0.25);
    (
        (-(dx as f32) * sign * scale).clamp(-1.0, 1.0),
        ((dy as f32) * sign * scale).clamp(-1.0, 1.0),
    )
}

fn wheel_hold_step(latch: &mut bool, rmb: bool, wheel_active: bool) -> bool {
    if !rmb {
        *latch = false;
    } else if wheel_active {
        *latch = true;
    }
    *latch
}

#[inline]
pub fn native_mouse_hooks_wanted() -> bool {
    mnk::hooks_wanted()
}

#[inline]
pub fn native_mouse_enabled() -> bool {
    mnk::hooks_wanted() && mnk::enabled()
}

#[inline]
pub fn menu_mouse_enabled() -> bool {
    native_mouse_enabled() && mnk::menu_mouse_fast()
}

#[inline]
pub fn mouse_captured() -> bool {
    CAPTURED.load(Ordering::Relaxed)
}

#[inline]
pub fn mouse_sensitivity() -> f32 {
    mnk::mouse_sensitivity_fast()
}

#[inline]
pub fn wheel_sensitivity() -> f32 {
    f32::from_bits(WHEEL_SENS_BITS.load(Ordering::Relaxed))
}

#[inline]
pub fn map_drag_sensitivity() -> f32 {
    f32::from_bits(MAP_DRAG_SENS_BITS.load(Ordering::Relaxed))
}

#[inline]
pub fn mouse_invert_y() -> bool {
    mnk::invert_y_fast()
}

/// Lock-free check for whether a Pause/Shop menu hover cursor move is pending
/// consumption by `mousehook::ui_screens_before`.
#[inline]
pub fn has_pending_menu_hover() -> bool {
    MENU_HOVER_SEQ.load(Ordering::Relaxed) != MENU_HOVER_CONSUMED_SEQ.load(Ordering::Relaxed)
}

/// Lock-free cached radial-wheel visibility updated by the 8 ms poll thread,
/// avoiding redundant QPC + HUD binary searches on the game's camera thread.
#[inline]
pub fn cached_radial_wheel_active() -> bool {
    CACHED_RADIAL_WHEEL_ACTIVE.load(Ordering::Relaxed)
}

pub fn wheel_scroll_invert() -> bool {
    *WHEEL_SCROLL_INVERT
}

pub fn map_drag_invert() -> bool {
    *MAP_DRAG_INVERT
}

pub fn is_map_dragging() -> bool {
    lock(&UI_STATE).is_map_dragging()
}

pub fn is_ui_map_button_held() -> bool {
    lock(&UI_STATE).is_map_button_held()
}

pub fn ui_cursor_norm() -> [f32; 2] {
    [
        f32::from_bits(UI_CURSOR_NX_BITS.load(Ordering::Relaxed)),
        f32::from_bits(UI_CURSOR_NY_BITS.load(Ordering::Relaxed)),
    ]
}

pub fn map_mouse_cursor_active() -> bool {
    MAP_MOUSE_CURSOR_ACTIVE.load(Ordering::Relaxed)
}

pub fn set_map_mouse_cursor_active(active: bool) {
    MAP_MOUSE_CURSOR_ACTIVE.store(active, Ordering::Relaxed);
    if !active {
        set_map_reticle_active(false);
    }
}

pub(crate) fn map_reticle_active() -> bool {
    MAP_RETICLE_ACTIVE.load(Ordering::Relaxed)
}

pub(crate) fn set_map_reticle_active(active: bool) {
    // The map can take over or close without another mouse move. Ask the window
    // thread to choose the cursor again only when that ownership changes.
    if map_reticle_active() != active
        && MAP_RETICLE_ACTIVE.swap(active, Ordering::Relaxed) != active
    {
        notify_window_cursor(GAME_HWND.load(Ordering::Relaxed) as _);
    }
}

fn raw_ui_norm(x: i32, y: i32, client_size: Option<(i32, i32)>) -> [f32; 2] {
    if let Some((w, h)) = client_size
        && w > 0
        && h > 0
    {
        [x as f32 / w as f32, y as f32 / h as f32]
    } else {
        ui_cursor_norm()
    }
}

fn update_ui_cursor(x: i32, y: i32, client_size: Option<(i32, i32)>, mark_moved: bool) -> [f32; 2] {
    let cur = if let Some((w, h)) = client_size
        && w > 0
        && h > 0
    {
        let nx = (x as f32 / w as f32).clamp(0.0, 1.0);
        let ny = (y as f32 / h as f32).clamp(0.0, 1.0);
        UI_CURSOR_NX_BITS.store(nx.to_bits(), Ordering::Relaxed);
        UI_CURSOR_NY_BITS.store(ny.to_bits(), Ordering::Relaxed);
        [nx, ny]
    } else {
        ui_cursor_norm()
    };
    if mark_moved {
        let mut last = lock(&LAST_CLIENT_XY);
        if *last != Some((x, y)) {
            *last = Some((x, y));
            MENU_HOVER_SEQ.fetch_add(1, Ordering::Release);
            MAP_CURSOR_SEQ.fetch_add(1, Ordering::Release);
        }
    }
    cur
}

pub fn refresh_ui_cursor(x: i32, y: i32, client_size: Option<(i32, i32)>) {
    let _ = update_ui_cursor(x, y, client_size, true);
}

pub fn take_menu_hover_cursor_if_moved() -> Option<[f32; 2]> {
    if !menu_mouse_enabled() {
        return None;
    }
    let seq = MENU_HOVER_SEQ.load(Ordering::Acquire);
    let consumed = MENU_HOVER_CONSUMED_SEQ.load(Ordering::Relaxed);
    if seq == consumed {
        return None;
    }
    MENU_HOVER_CONSUMED_SEQ.store(seq, Ordering::Release);
    Some(ui_cursor_norm())
}

pub fn take_map_cursor_if_moved() -> Option<[f32; 2]> {
    if !menu_mouse_enabled() {
        return None;
    }
    let seq = MAP_CURSOR_SEQ.load(Ordering::Acquire);
    let consumed = MAP_CURSOR_CONSUMED_SEQ.load(Ordering::Relaxed);
    if seq == consumed {
        return None;
    }
    MAP_CURSOR_CONSUMED_SEQ.store(seq, Ordering::Release);
    Some(ui_cursor_norm())
}

pub fn take_map_zoom_wheel_delta() -> i32 {
    MAP_ZOOM_WHEEL_DELTA.swap(0, Ordering::AcqRel)
}

pub fn take_map_drag_step() -> Option<MapDragStep> {
    MAP_DRAG_DX.store(0, Ordering::Relaxed);
    MAP_DRAG_DY.store(0, Ordering::Relaxed);
    lock(&MAP_DRAG_STEP).take()
}

pub fn take_map_drag_delta() -> (i32, i32) {
    *lock(&MAP_DRAG_STEP) = None;
    (
        MAP_DRAG_DX.swap(0, Ordering::AcqRel),
        MAP_DRAG_DY.swap(0, Ordering::AcqRel),
    )
}

fn clear_map_inputs() {
    MAP_DRAG_DX.store(0, Ordering::Relaxed);
    MAP_DRAG_DY.store(0, Ordering::Relaxed);
    MAP_ZOOM_WHEEL_DELTA.store(0, Ordering::Relaxed);
    *lock(&MAP_DRAG_STEP) = None;
}

pub fn adjust_mouse_sensitivity(factor: f32) -> f32 {
    let current = mouse_sensitivity();
    let next = (current * factor).clamp(mnk::MIN_NATIVE_SENS, mnk::MAX_NATIVE_SENS);
    let _ = mnk::update(|b| b.mouse_sensitivity = next);
    tracing::info!(
        sensitivity = format_args!("{next:.5}"),
        "native mouse sensitivity updated"
    );
    next
}

/// Fixed keyboard icons are selected outside the input poll. The actual seat
/// still belongs to the camera and other game systems.
pub(crate) fn on_foot_held() -> bool {
    ON_FOOT_HELD.load(Ordering::Relaxed)
}

/// The seat whose keys act now: a driver has the on-foot ones while the on-foot key is held or a
/// step needs both sticks (`two_sticks`, [`crate::snapgun::two_sticks_active`]).
fn control_seat(
    seat: VehicleSeat,
    mode: InputMode,
    two_sticks: bool,
    bindings: &mnk::Bindings,
    keys: &[KeyState],
    mouse_held: impl Fn(u8) -> bool,
) -> VehicleSeat {
    if seat == VehicleSeat::Driver
        && matches!(mode, InputMode::Gameplay | InputMode::RadialWheel)
        && (two_sticks || bindings.on_foot_hold.iter().any(|&bound| {
            if mnk::is_mouse_button(bound.vk) || matches!(bound.vk, mnk::WHEEL_UP | mnk::WHEEL_DOWN) {
                mouse_held(bound.vk)
            } else {
                keys.iter().any(|key| binding_held(bound, key))
            }
        }))
    {
        VehicleSeat::None
    } else {
        seat
    }
}

/// Evaluates all bound mouse buttons (`Mouse1`..`Mouse5`) and scroll wheel
/// (`WheelUp`/`WheelDown`) from `bindings.ini` during live gameplay capture,
/// honoring click-to-capture swallow and driver-seat aiming/firing rules.
fn overlay_mouse_mapping(
    b: &mnk::Bindings,
    seat: VehicleSeat,
    cinematic: bool,
    wheel_active: bool,
    stick_camera: bool,
    wheel_key: Option<u8>,
    held: impl Fn(u8) -> bool + Copy,
) -> (u32, f32, f32, bool) {
    let held = |key: BoundKey| held(key.vk);
    let handbrake_active = seat == VehicleSeat::Driver && !cinematic;
    // At a pilot's controls a button bound to an aircraft key is that key only: neither its button nor its trigger.
    let taken = |key: BoundKey| seat == VehicleSeat::AircraftPilot && is_aircraft_key(b, key);
    let mut buttons = b
        .buttons
        .iter()
        .filter(|&&(vk, bit)| !(handbrake_active && bit == X && b.handbrake.contains(&vk)))
        .filter(|&&(vk, _)| !taken(vk))
        .filter(|&&(vk, _)| held(vk))
        .fold(0u32, |acc, &(_, bit)| acc | bit);

    if handbrake_active && b.handbrake.iter().copied().any(held) {
        buttons |= A;
    }
    if b.focus.iter().copied().any(held) {
        buttons |= LEFT_STICK | RIGHT_STICK;
    }

    let trigger = |i: usize| b.axes[i].iter().any(|&vk| !taken(vk) && held(vk));
    let lt_mouse = trigger(0);
    let rt_mouse = trigger(1);

    // On-foot optics use D-pad zoom, including stick-controlled telescope views.
    let scoped = !wheel_active && !stick_camera && !b.uses_wheel()
        && crate::mousehook::is_first_person_aim_camera_active();
    let first_person = crate::firstperson::on() && seat == VehicleSeat::None
        && !cinematic && !wheel_active && !stick_camera && !b.uses_wheel();
    let mut scroll = lock(&SCOPE_SCROLL);
    if first_person && scroll.sight_click(lt_mouse, now() / 1000) {
        buttons |= RIGHT_STICK;
    }
    let lt_mouse = lt_mouse || (first_person && scroll.aim);
    let zoom_key = if first_person {
        scroll.key = None;
        None
    } else if scoped {
        scroll.aim = false;
        scroll.sight_click(false, 0);
        scroll.direction(now() / 1000)
    } else {
        *scroll = ScopeScroll::default();
        wheel_key.filter(|_| (lt_mouse || stick_camera) && seat == VehicleSeat::None
            && !cinematic && !b.uses_wheel())
    };
    drop(scroll);
    if let Some(key) = zoom_key {
        buttons |= match key {
            mnk::WHEEL_UP => super::UP,
            mnk::WHEEL_DOWN => super::DOWN,
            _ => 0,
        };
    }

    if seat == VehicleSeat::Driver {
        if wheel_active {
            // The shoulder that opened the wheel stays held with its mouse button: dropping it closed the wheel,
            // which sent it again, and the wheel popped in and out until the button was let go.
            if lt_mouse {
                buttons |= LEFT_SHOULDER;
            }
            if rt_mouse {
                buttons |= RIGHT_SHOULDER;
            }
            (buttons, 0.0, 0.0, lt_mouse)
        } else {
            if lt_mouse {
                buttons |= LEFT_SHOULDER;
            }
            if rt_mouse {
                buttons |= RIGHT_SHOULDER;
            }
            (buttons, 0.0, 0.0, lt_mouse)
        }
    } else {
        (
            buttons,
            if lt_mouse { 1.0 } else { 0.0 },
            if rt_mouse { 1.0 } else { 0.0 },
            lt_mouse,
        )
    }
}

/// The mouse buttons bound to `Move*` and `Look*`, as [`fallback_with_bindings`] maps their keys.
fn mouse_sticks(b: &mnk::Bindings, seat: VehicleSeat, held: impl Fn(u8) -> bool) -> PadState {
    let on = |i: usize| {
        let down = b.axes[i].iter().any(|k| mnk::is_mouse_button(k.vk) && held(k.vk));
        f32::from(u8::from(down))
    };
    let mut pad = PadState {
        right_x: on(7) - on(6),
        right_y: on(9) - on(8),
        ..Default::default()
    };
    match seat {
        // The aircraft keys are the stick here.
        VehicleSeat::AircraftPilot => {}
        VehicleSeat::Driver => {
            pad.left_x = on(3) - on(2);
            pad.left_trigger = on(4);
            pad.right_trigger = on(5);
        }
        _ => {
            pad.left_x = on(3) - on(2);
            pad.left_y = on(5) - on(4);
        }
    }
    pad
}

fn ui_phase_ready(start_us: u64, ctx: WheelStepCtx) -> bool {
    let elapsed_us = ctx.now_us.saturating_sub(start_us);
    if elapsed_us >= UI_PHASE_FALLBACK_US {
        return true;
    }
    elapsed_us >= UI_PHASE_MIN_US && ctx.pad_delivered_ts >= start_us
}

fn phase_ready(
    start_us: u64,
    start_engine_ms: Option<u32>,
    ctx: WheelStepCtx,
    min_with_engine_us: u64,
    fallback_us: u64,
) -> bool {
    let elapsed_us = ctx.now_us.saturating_sub(start_us);
    if elapsed_us >= WHEEL_STALL_CAP_US {
        return true;
    }
    match (start_engine_ms, ctx.engine_time_ms) {
        (Some(start_ms), Some(cur_ms)) => {
            elapsed_us >= min_with_engine_us
                && cur_ms != start_ms
                && ctx.pad_delivered_ts >= start_us
        }
        _ => elapsed_us >= fallback_us,
    }
}

fn trigger_override(rt: bool, value: f32) -> (Option<f32>, Option<f32>) {
    if rt {
        (None, Some(value))
    } else {
        (Some(value), None)
    }
}

fn step_radial_wheel(
    ws: &mut WheelState,
    wheel_active: bool,
    dx: i32,
    dy: i32,
    sens: f32,
    ctx: WheelStepCtx,
) -> RadialWheelOut {
    if !wheel_active {
        *ws = WheelState::default();
        return RadialWheelOut::default();
    }
    let (rx, ry) = if !ws.cursor_initialized {
        ws.active = true;
        ws.cursor_initialized = true;
        ws.cx = 0.0;
        ws.cy = 0.0;
        (0.0, 0.0)
    } else {
        ws.cx += (dx as f32) * sens;
        ws.cy += -(dy as f32) * sens;
        let r = ws.cx.hypot(ws.cy);
        if r > 1.0 {
            ws.cx /= r;
            ws.cy /= r;
        }
        let r = ws.cx.hypot(ws.cy);
        if r < WHEEL_DEADZONE {
            (0.0, 0.0)
        } else {
            let out = r.clamp(WHEEL_MIN_DEFLECTION, 1.0);
            (ws.cx / r * out, ws.cy / r * out)
        }
    };

    let begin_notch = |rt: bool, already_zero: bool| -> (WheelPhase, (Option<f32>, Option<f32>)) {
        let trigger_down = if already_zero {
            false
        } else if rt {
            ctx.base_rt >= 0.5
        } else {
            ctx.base_lt >= 0.5
        };
        if trigger_down {
            (
                WheelPhase::PreRelease {
                    rt,
                    start_us: ctx.now_us,
                    start_engine_ms: ctx.engine_time_ms,
                },
                trigger_override(rt, 0.0),
            )
        } else {
            (
                WheelPhase::Pulse {
                    rt,
                    start_us: ctx.now_us,
                    start_engine_ms: ctx.engine_time_ms,
                },
                trigger_override(rt, 1.0),
            )
        }
    };

    let (lt_override, rt_override) = match ws.phase {
        WheelPhase::Idle => {
            if ws.scroll_steps != 0 {
                let rt = ws.scroll_steps < 0;
                if rt {
                    ws.scroll_steps += 1;
                } else {
                    ws.scroll_steps -= 1;
                }
                let (next_phase, ov) = begin_notch(rt, false);
                ws.phase = next_phase;
                ov
            } else {
                (None, None)
            }
        }
        WheelPhase::PreRelease {
            rt,
            start_us,
            start_engine_ms,
        } => {
            if phase_ready(start_us, start_engine_ms, ctx, 0, WHEEL_MIN_PHASE_US) {
                ws.phase = WheelPhase::Pulse {
                    rt,
                    start_us: ctx.now_us,
                    start_engine_ms: ctx.engine_time_ms,
                };
                trigger_override(rt, 1.0)
            } else {
                trigger_override(rt, 0.0)
            }
        }
        WheelPhase::Pulse {
            rt,
            start_us,
            start_engine_ms,
        } => {
            if phase_ready(
                start_us,
                start_engine_ms,
                ctx,
                WHEEL_MIN_PHASE_US,
                WHEEL_MIN_PHASE_US,
            ) {
                ws.phase = WheelPhase::Gap {
                    rt,
                    start_us: ctx.now_us,
                    start_engine_ms: ctx.engine_time_ms,
                };
                trigger_override(rt, 0.0)
            } else {
                trigger_override(rt, 1.0)
            }
        }
        WheelPhase::Gap {
            rt,
            start_us,
            start_engine_ms,
        } => {
            if phase_ready(
                start_us,
                start_engine_ms,
                ctx,
                WHEEL_MIN_PHASE_US,
                WHEEL_MIN_PHASE_US,
            ) {
                if ws.scroll_steps != 0 {
                    let next_rt = ws.scroll_steps < 0;
                    if next_rt {
                        ws.scroll_steps += 1;
                    } else {
                        ws.scroll_steps -= 1;
                    }
                    let (next_phase, ov) = begin_notch(next_rt, next_rt == rt);
                    ws.phase = next_phase;
                    ov
                } else {
                    ws.phase = WheelPhase::Idle;
                    (None, None)
                }
            } else {
                trigger_override(rt, 0.0)
            }
        }
    };

    RadialWheelOut {
        right_x: rx,
        right_y: ry,
        lt_override,
        rt_override,
    }
}

fn queue_wheel_scroll(ws: &mut WheelState, delta: i16, invert: bool) {
    if !ws.active || delta == 0 {
        return;
    }
    let signed = if invert {
        -i32::from(delta)
    } else {
        i32::from(delta)
    };
    ws.wheel_rem += signed;
    let notches = ws.wheel_rem / 120;
    if notches != 0 {
        ws.wheel_rem %= 120;
        ws.scroll_steps = (ws.scroll_steps + notches).clamp(-6, 6);
    }
}

// On by default for keyboard and mouse (JAXE_RADIO_SCROLL=0 turns it off). Never attach to a manually opened radial.
static RADIO_SCROLL: LazyLock<bool> = LazyLock::new(|| {
    !std::env::var("JAXE_RADIO_SCROLL").is_ok_and(|v| matches!(v.trim(), "0" | "off"))
});
static RADIO: Mutex<Option<RadioScroll>> = Mutex::new(None);
#[derive(Default)]
struct ScopeScroll {
    aim: bool,
    aiming_since: Option<u64>,
    clicked: bool,
    click_until: u64,
    key: Option<u8>,
    until_ms: u64,
}

impl ScopeScroll {
    // Store the requested trigger state, never a count of wheel notches.
    fn sights(&mut self, delta: i16) {
        if delta != 0 {
            self.aim = delta > 0;
        }
    }

    // The title reads RS as look-behind until LT has engaged.
    fn sight_click(&mut self, manual_aim: bool, ms: u64) -> bool {
        if !self.aim && !manual_aim {
            self.aiming_since = None;
            self.clicked = false;
            self.click_until = 0;
            return false;
        }
        let start = *self.aiming_since.get_or_insert(ms);
        if self.clicked != self.aim && ms >= start + 180 && ms >= self.click_until + 40 {
            self.clicked = self.aim;
            self.click_until = ms + 70;
        }
        ms < self.click_until
    }

    fn scroll(&mut self, delta: i16, ms: u64) {
        if delta != 0 {
            self.key = Some(if delta > 0 { mnk::WHEEL_UP } else { mnk::WHEEL_DOWN });
            // Zoom reads a held direction. Renew it on motion and reverse on
            // the next poll, even if the previous direction was still held.
            self.until_ms = ms + 100;
        }
    }

    fn direction(&self, ms: u64) -> Option<u8> {
        self.key.filter(|_| ms < self.until_ms)
    }
}

static SCOPE_SCROLL: LazyLock<Mutex<ScopeScroll>> = LazyLock::new(Default::default);

const RADIO_SETTLE_MS: u64 = 100;
const RADIO_HOLD_MS: u64 = 1000;

#[derive(Default)]
struct RadioScroll {
    wheel: mnk::Wheel,
    opening: Option<u64>,
    visible_since: Option<u64>,
    release_at: u64,
}

fn radio_buttons(state: &mut Option<RadioScroll>, mode: InputMode, driving: bool, ms: u64) -> u32 {
    if !driving || !matches!(mode, InputMode::Gameplay | InputMode::RadialWheel) {
        *state = None;
        return 0;
    }
    let radio = state.get_or_insert_with(RadioScroll::default);
    if (radio.visible_since.is_some() && mode == InputMode::Gameplay)
        || (radio.visible_since.is_none()
            && radio
                .opening
                .is_some_and(|start| ms.saturating_sub(start) >= 750))
    {
        *state = None;
        return 0;
    }
    if mode == InputMode::Gameplay {
        if radio.wheel.pending() {
            radio.opening.get_or_insert(ms);
            return super::LEFT;
        }
        return 0;
    }
    // Only send shoulder pulses after the HUD responds to D-pad Left.
    if radio.opening.is_none() {
        *state = None;
        return 0;
    }
    // Give the selector time to accept input before consuming the first detent.
    let visible = *radio.visible_since.get_or_insert(ms);
    if ms.saturating_sub(visible) < RADIO_SETTLE_MS {
        return super::LEFT;
    }
    let pulse = radio.wheel.poll(ms);
    if pulse.is_some() {
        radio.release_at = ms + RADIO_HOLD_MS;
    }
    match pulse {
        Some(mnk::WHEEL_UP) => super::LEFT | RIGHT_SHOULDER,
        Some(mnk::WHEEL_DOWN) => super::LEFT | LEFT_SHOULDER,
        _ if radio.wheel.pending() || ms < radio.release_at => super::LEFT,
        _ => {
            *state = None;
            0
        }
    }
}

pub fn on_mouse_wheel(delta: i16) {
    super::prompts::mouse_input();
    let radial = crate::mousehook::is_radial_wheel_active();
    if *RADIO_SCROLL
        && mouse_captured()
        && !mnk::current().uses_wheel()
        && let Some(radio) = lock(&RADIO).as_mut()
        && (!radial || radio.opening.is_some())
    {
        let delta = i32::from(delta);
        radio
            .wheel
            .scroll(if wheel_scroll_invert() { -delta } else { delta });
        return;
    }
    if !mouse_captured() || !radial {
        return;
    }
    let mut ws = lock(&WHEEL_STATE);
    if !ws.active {
        ws.active = true;
    }
    queue_wheel_scroll(&mut ws, delta, wheel_scroll_invert());
}

/// Returns `true` while the mouse steers a stick instead of the camera: the player is holding the
/// `RightStickMouse` modifier (default `Alt`) to steer the analog Right Stick, or the door snap gun's
/// step runs and the mouse is its Left Stick ([`crate::snapgun`]). The camera takes no mouse movement.
pub fn right_stick_mouse_active() -> bool {
    RIGHT_STICK_MOUSE_HELD.load(Ordering::Relaxed) || crate::snapgun::active()
}

fn step_right_stick_mouse(
    rs: &mut RightStickMouseState,
    active: bool,
    manual: bool,
    dx: i32,
    dy: i32,
    sens: f32,
    invert_y: bool,
) -> (f32, f32) {
    if !active {
        *rs = RightStickMouseState::default();
        return (0.0, 0.0);
    }
    if !rs.active {
        rs.active = true;
        rs.cx = 0.0;
        rs.cy = 0.0;
        if manual {
            // Start dead-center on the frame the modifier is pressed.
            return (0.0, 0.0);
        }
    }
    rs.cx += (dx as f32) * sens;
    rs.cy += if invert_y { dy as f32 } else { -(dy as f32) } * sens;
    let r = rs.cx.hypot(rs.cy);
    if r > 1.0 {
        rs.cx /= r;
        rs.cy /= r;
    }
    (rs.cx, rs.cy)
}

/// The left stick for the snap gun step: the mouse moves the stick and it stays where it was moved,
/// until the mouse moves it back (no key held, and no centring while the mouse rests). It starts
/// centred on the frame the step starts.
fn snap_gun_stick(
    rs: &mut RightStickMouseState,
    dx: i32,
    dy: i32,
    sens: f32,
    invert_y: bool,
) -> (f32, f32) {
    step_right_stick_mouse(rs, true, true, dx, dy, sens, invert_y)
}

/// Drains `(dx, dy)` mouse counts once per frame tick while still sharing the
/// exact same frame delta if a second blending camera reads a different
/// `LookInputBlock` within 1.5 ms.
/// The mouse movement the title's look code has not taken yet (frame warp), (0, 0) whenever
/// [`take_mouse_delta_for_block`] would give the camera nothing (no capture, radial wheel, stick mode).
pub fn pending_mouse_delta() -> (i32, i32) {
    if !mouse_captured() || cached_radial_wheel_active() || right_stick_mouse_active() {
        return (0, 0);
    }
    (RAW_DX.load(Ordering::Relaxed), RAW_DY.load(Ordering::Relaxed))
}

/// The right stick as frame warp turns the picture by it: at rest while a menu, the map or the weapon wheel has
/// the stick, as [`pending_mouse_delta`] is then. The camera stands still there, and so must the picture.
/// (vodka's frame warp locks its turn in menus too: a1070b55, skuza-oss, GPL-3.0-or-later.)
pub(super) fn warp_stick(pad: Option<PadState>) -> Option<(f32, f32)> {
    pad.map(|p| {
        if crate::mousehook::is_menu_or_paused() || crate::mousehook::is_radial_wheel_active() {
            (0.0, 0.0)
        } else {
            (p.right_x, p.right_y)
        }
    })
}

pub fn take_mouse_delta_for_block(block_addr: usize) -> (i32, i32) {
    take_mouse_delta_at(block_addr, now())
}

fn take_mouse_delta_at(block_addr: usize, now_us: u64) -> (i32, i32) {
    if !mouse_captured() {
        RAW_DX.store(0, Ordering::Relaxed);
        RAW_DY.store(0, Ordering::Relaxed);
        return (0, 0);
    }
    if cached_radial_wheel_active() || right_stick_mouse_active() {
        return (0, 0);
    }
    {
        let mut ws = lock(&WHEEL_STATE);
        if ws.active {
            LAST_LOOK_PULL_US.store(now_us, Ordering::Relaxed);
            *ws = WheelState::default();
            RAW_DX.store(0, Ordering::Relaxed);
            RAW_DY.store(0, Ordering::Relaxed);
            *lock(&BLEND_LATCH) = (0, 0, 0, 0);
            return (0, 0);
        }
    }
    // The polling thread decides whether to take the counts under the same lock.
    let mut rs = lock(&RIGHT_STICK_STATE);
    if right_stick_mouse_active() || !mouse_captured() || cached_radial_wheel_active() {
        return (0, 0);
    }
    LAST_LOOK_PULL_US.store(now_us, Ordering::Relaxed);
    if rs.active {
        let automatic = rs.automatic;
        *rs = RightStickMouseState::default();
        *lock(&BLEND_LATCH) = (0, 0, 0, 0);
        // An automatic poll already took its counts. Motion since that poll
        // belongs to the returning camera. Explicit stick modes still reset.
        if !automatic {
            RAW_DX.store(0, Ordering::Relaxed);
            RAW_DY.store(0, Ordering::Relaxed);
            return (0, 0);
        }
    }
    let mut latch = lock(&BLEND_LATCH);
    let (last_block, last_us, last_dx, last_dy) = *latch;
    if block_addr != 0
        && last_block != 0
        && block_addr != last_block
        && now_us.saturating_sub(last_us) < 1_500
    {
        return (last_dx, last_dy);
    }
    let dx = RAW_DX.swap(0, Ordering::AcqRel);
    let dy = RAW_DY.swap(0, Ordering::AcqRel);
    *latch = (block_addr, now_us, dx, dy);
    (dx, dy)
}

pub fn register_raw_mouse(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RegisterRawInputDevices};
    if !native_mouse_hooks_wanted() || hwnd.is_null() {
        return;
    }
    GAME_HWND.store(hwnd as usize, Ordering::Relaxed);
    let rid = RAWINPUTDEVICE {
        usUsagePage: 0x01,
        usUsage: 0x02,
        dwFlags: 0,
        hwndTarget: hwnd,
    };
    // SAFETY: valid single RAWINPUTDEVICE entry pointing to `hwnd`.
    let ok = unsafe { RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32) };
    if ok == 0 {
        tracing::warn!(
            error = %std::io::Error::last_os_error(),
            "RegisterRawInputDevices(mouse) failed"
        );
    } else {
        tracing::info!("registered raw mouse input on title window");
    }
}

fn notify_window_cursor(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HTCLIENT, PostMessageW, WM_MOUSEMOVE, WM_SETCURSOR,
    };
    if hwnd.is_null() {
        return;
    }
    // SAFETY: triggers the title window thread to re-run `WM_SETCURSOR` immediately.
    unsafe {
        let _ = PostMessageW(
            hwnd,
            WM_SETCURSOR,
            hwnd as usize,
            (HTCLIENT as isize) | ((WM_MOUSEMOVE as isize) << 16),
        );
    }
}

pub fn refresh_cursor_clip(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, GetClientRect};
    if !mouse_captured() || hwnd.is_null() {
        return;
    }
    let mut rect = RECT::default();
    // SAFETY: `hwnd` is a live title window handle.
    if unsafe { GetClientRect(hwnd, &mut rect) } == 0 {
        return;
    }
    let mut tl = POINT {
        x: rect.left,
        y: rect.top,
    };
    let mut br = POINT {
        x: rect.right,
        y: rect.bottom,
    };
    // SAFETY: valid window and POINT outputs.
    unsafe {
        if ClientToScreen(hwnd, &mut tl) == 0 || ClientToScreen(hwnd, &mut br) == 0 {
            return;
        }
    }
    if br.x - tl.x > 4 && br.y - tl.y > 4 {
        tl.x += 1;
        tl.y += 1;
        br.x -= 1;
        br.y -= 1;
    }
    let clip = RECT {
        left: tl.x,
        top: tl.y,
        right: br.x,
        bottom: br.y,
    };
    // SAFETY: valid screen rectangle.
    unsafe { ClipCursor(&clip) };
}

fn current_ui_mode() -> UiMode {
    let menu_open = crate::settings::menu_open();
    resolve_ui_mode(
        menu_open,
        menu_mouse_enabled(),
        crate::mousehook::is_map_active(),
        crate::mousehook::is_menu_or_paused(),
    )
}

fn ui_step_ctx() -> WheelStepCtx {
    WheelStepCtx {
        now_us: now(),
        engine_time_ms: crate::mousehook::engine_time_ms(),
        pad_delivered_ts: PAD_DELIVERED_TS.load(Ordering::Relaxed),
        base_lt: 0.0,
        base_rt: 0.0,
    }
}

pub fn on_ui_mouse_wheel(delta: i16) {
    let mode = current_ui_mode();
    if mode == UiMode::None || delta == 0 {
        return;
    }
    if mode == UiMode::Map && crate::mousehook::map_zoom_hook_active() {
        MAP_MOUSE_CURSOR_ACTIVE.store(true, Ordering::Relaxed);
        let signed = if wheel_scroll_invert() {
            -i32::from(delta)
        } else {
            i32::from(delta)
        };
        MAP_ZOOM_WHEEL_DELTA.fetch_add(signed, Ordering::Relaxed);
        return;
    }
    lock(&UI_STATE).queue_wheel(mode, delta, wheel_scroll_invert());
}

pub fn on_ui_mouse_move(
    hwnd: windows_sys::Win32::Foundation::HWND,
    x: i32,
    y: i32,
    client_size: Option<(i32, i32)>,
) {
    if mouse_captured() {
        return;
    }
    let mode = current_ui_mode();
    if mode == UiMode::None {
        return;
    }
    super::prompts::cursor(x, y);
    let raw_norm = raw_ui_norm(x, y, client_size);
    let _ = update_ui_cursor(x, y, client_size, true);
    if mode != UiMode::Map {
        return;
    }
    MAP_MOUSE_CURSOR_ACTIVE.store(true, Ordering::Relaxed);
    let (dx, dy, drag_started, step_prev_norm) =
        lock(&UI_STATE).on_mouse_move_with_norm(mode, x, y, raw_norm);
    if dx != 0 {
        MAP_DRAG_DX.fetch_add(dx, Ordering::Relaxed);
    }
    if dy != 0 {
        MAP_DRAG_DY.fetch_add(dy, Ordering::Relaxed);
    }
    if dx != 0 || dy != 0 {
        let mut step = lock(&MAP_DRAG_STEP);
        match *step {
            Some(ref mut s) => {
                s.cur_norm = raw_norm;
                s.dx_px = s.dx_px.saturating_add(dx);
                s.dy_px = s.dy_px.saturating_add(dy);
            }
            None => {
                *step = Some(MapDragStep {
                    prev_norm: step_prev_norm,
                    cur_norm: raw_norm,
                    dx_px: dx,
                    dy_px: dy,
                });
            }
        }
    }
    if drag_started {
        notify_window_cursor(hwnd);
    }
}

pub fn on_ui_rbutton_down(
    _hwnd: windows_sys::Win32::Foundation::HWND,
    x: i32,
    y: i32,
    client_size: Option<(i32, i32)>,
) {
    let mode = current_ui_mode();
    if mode == UiMode::None {
        return;
    }
    if mode == UiMode::Map {
        MAP_MOUSE_CURSOR_ACTIVE.store(true, Ordering::Relaxed);
    }
    let _ = update_ui_cursor(x, y, client_size, true);
    let ctx = ui_step_ctx();
    lock(&UI_STATE).on_rmb_down(mode, ctx);
}

pub fn on_ui_mbutton_down(
    _hwnd: windows_sys::Win32::Foundation::HWND,
    x: i32,
    y: i32,
    client_size: Option<(i32, i32)>,
) {
    let mode = current_ui_mode();
    if mode != UiMode::Map {
        return;
    }
    MAP_MOUSE_CURSOR_ACTIVE.store(true, Ordering::Relaxed);
    let raw_norm = raw_ui_norm(x, y, client_size);
    let _ = update_ui_cursor(x, y, client_size, true);
    lock(&UI_STATE).on_mmb_down_norm(mode, x, y, raw_norm);
}

pub fn on_ui_xbutton_down(button: u16) {
    let mode = current_ui_mode();
    if mode == UiMode::None {
        return;
    }
    let ctx = ui_step_ctx();
    lock(&UI_STATE).on_xbutton_down(mode, button, ctx);
}

pub fn on_ui_xbutton_up(button: u16) {
    lock(&UI_STATE).on_xbutton_up(button);
}

pub fn apply_effective_capture(
    hwnd: windows_sys::Win32::Foundation::HWND,
    capture: bool,
    swallow_lmb: bool,
) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
    use windows_sys::Win32::UI::WindowsAndMessaging::ClipCursor;
    let capture = capture && native_mouse_enabled();
    let prev = CAPTURED.swap(capture, Ordering::SeqCst);
    if prev == capture {
        return;
    }
    set_look_threshold(0);
    crate::mousehook::clear_vehicle_look();
    *lock(&BLEND_LATCH) = (0, 0, 0, 0);
    *lock(&SCOPE_SCROLL) = ScopeScroll::default();
    RAW_DX.store(0, Ordering::Relaxed);
    RAW_DY.store(0, Ordering::Relaxed);
    clear_map_inputs();
    let target_hwnd = if !hwnd.is_null() {
        GAME_HWND.store(hwnd as usize, Ordering::Relaxed);
        hwnd
    } else {
        GAME_HWND.load(Ordering::Relaxed) as windows_sys::Win32::Foundation::HWND
    };
    if capture {
        LAST_LOOK_PULL_US.store(now().max(1), Ordering::Relaxed);
        mnk::forget_released_buttons();
        mnk::forget_clicks();
        // So that clicking in cannot misfire.
        let [lmb_down, rmb_down, mmb_down] =
            [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].map(|vk| mnk::button_down(vk as u8));
        let (sw_lmb, sw_rmb, sw_mmb) =
            swallow_on_capture(swallow_lmb, lmb_down, rmb_down, mmb_down);
        SWALLOW_LMB.store(sw_lmb, Ordering::Relaxed);
        SWALLOW_RMB.store(sw_rmb, Ordering::Relaxed);
        SWALLOW_MMB.store(sw_mmb, Ordering::Relaxed);
        lock(&UI_STATE).reset();
        // A message-only test window must never confine the desktop pointer.
        if !cfg!(test) {
            refresh_cursor_clip(target_hwnd);
        }
        tracing::info!("native mouse capture ACTIVE");
    } else {
        SWALLOW_LMB.store(false, Ordering::Relaxed);
        SWALLOW_RMB.store(false, Ordering::Relaxed);
        SWALLOW_MMB.store(false, Ordering::Relaxed);
        *lock(&WHEEL_STATE) = WheelState::default();
        lock(&UI_STATE).reset();
        if !cfg!(test) {
            // SAFETY: releases desktop cursor clip immediately.
            unsafe { ClipCursor(std::ptr::null()) };
        }
        tracing::info!("native mouse capture RELEASED");
    }
    // Clicks and F11 can capture on the window thread while polling releases on another.
    // ShowCursor counts are per input queue. Let WM_SETCURSOR set the shape on the
    // window thread even when the pointer hasn't moved.
    notify_window_cursor(target_hwnd);
}

pub fn on_client_lbutton_down(
    hwnd: windows_sys::Win32::Foundation::HWND,
    x: i32,
    y: i32,
    client_size: Option<(i32, i32)>,
) -> bool {
    if !native_mouse_enabled() {
        return false;
    }
    if !hwnd.is_null() {
        GAME_HWND.store(hwnd as usize, Ordering::Relaxed);
    }
    USER_WANT_CAPTURE.store(true, Ordering::SeqCst);
    if crate::mousehook::is_menu_or_paused() {
        apply_effective_capture(hwnd, false, false);
        let raw_norm = raw_ui_norm(x, y, client_size);
        let _ = update_ui_cursor(x, y, client_size, true);
        let mode = current_ui_mode();
        if mode == UiMode::Map {
            MAP_MOUSE_CURSOR_ACTIVE.store(true, Ordering::Relaxed);
        }
        if mode != UiMode::None {
            let ctx = ui_step_ctx();
            lock(&UI_STATE).on_lmb_down_norm(mode, x, y, raw_norm, ctx);
        }
        return false;
    }
    if !mouse_captured() {
        apply_effective_capture(hwnd, true, true);
        return true;
    }
    false
}

pub fn toggle_user_mouse_capture(hwnd: windows_sys::Win32::Foundation::HWND) {
    if !native_mouse_enabled() {
        return;
    }
    let next = !USER_WANT_CAPTURE.load(Ordering::SeqCst);
    USER_WANT_CAPTURE.store(next, Ordering::SeqCst);
    let in_menu = crate::mousehook::is_menu_or_paused();
    apply_effective_capture(hwnd, should_capture_mouse(true, next, true, in_menu), false);
    tracing::info!(user_enabled = next, in_menu, "native mouse F11 toggle");
}

#[cfg(test)]
pub(crate) fn user_wants_capture_for_tests() -> bool {
    USER_WANT_CAPTURE.load(Ordering::Relaxed)
}

pub fn on_window_unfocused(destroyed_hwnd: windows_sys::Win32::Foundation::HWND) {
    ON_FOOT_HELD.store(false, Ordering::Relaxed);
    if !destroyed_hwnd.is_null() {
        let _ = GAME_HWND.compare_exchange(
            destroyed_hwnd as usize,
            0,
            Ordering::SeqCst,
            Ordering::Relaxed,
        );
    }
    set_map_mouse_cursor_active(false);
    clear_map_inputs();
    mnk::clear_wheel();
    *lock(&RADIO) = None;
    lock(&UI_STATE).reset();
    apply_effective_capture(std::ptr::null_mut(), false, false);
}

pub fn on_lbutton_up(hwnd: windows_sys::Win32::Foundation::HWND) {
    SWALLOW_LMB.store(false, Ordering::Relaxed);
    let mode = current_ui_mode();
    let ctx = ui_step_ctx();
    let drag_ended = lock(&UI_STATE).on_lmb_up(mode, ctx);
    if drag_ended && !hwnd.is_null() {
        notify_window_cursor(hwnd);
    }
}

pub fn on_rbutton_up() {
    SWALLOW_RMB.store(false, Ordering::Relaxed);
    lock(&UI_STATE).on_rmb_up();
}

pub fn on_mbutton_up(hwnd: windows_sys::Win32::Foundation::HWND) {
    SWALLOW_MMB.store(false, Ordering::Relaxed);
    let mode = current_ui_mode();
    let ctx = ui_step_ctx();
    let drag_ended = lock(&UI_STATE).on_mmb_up(mode, ctx);
    if drag_ended && !hwnd.is_null() {
        notify_window_cursor(hwnd);
    }
}

pub fn on_raw_input(hwnd: windows_sys::Win32::Foundation::HWND, lparam: isize) {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT, RAWINPUTHEADER, RID_INPUT,
        RIM_TYPEMOUSE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetCursorPos, SetCursorPos};
    if !mouse_captured() {
        return;
    }
    let mut buf = [0u64; 8];
    let mut size = size_of_val(&buf) as u32;
    let handle = lparam as HRAWINPUT;
    // SAFETY: stack buffer large enough for standard `RAWINPUT` (48 bytes on x64).
    let read = unsafe {
        GetRawInputData(
            handle,
            RID_INPUT,
            buf.as_mut_ptr().cast(),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX || (read as usize) < size_of::<RAWINPUTHEADER>() {
        return;
    }
    // SAFETY: `buf` is 8-byte aligned and contains at least `RAWINPUTHEADER`.
    let raw = unsafe { &*(buf.as_ptr() as *const RAWINPUT) };
    if raw.header.dwType != RIM_TYPEMOUSE {
        return;
    }
    // SAFETY: `dwType == RIM_TYPEMOUSE`.
    let mouse = unsafe { &raw.data.mouse };
    // Scoped look receives raw mouse packets, including signed wheel deltas.
    // Keep these pulses separate from legacy wheel bindings and telescope input.
    let buttons = unsafe { mouse.Anonymous.Anonymous };
    if buttons.usButtonFlags & 0x0400 != 0
        && !cached_radial_wheel_active()
        && !crate::mousehook::is_script_camera_active()
        && !mnk::current().uses_wheel()
    {
        let delta = buttons.usButtonData as i16;
        if crate::firstperson::on() {
            lock(&SCOPE_SCROLL).sights(delta);
        } else if crate::mousehook::is_first_person_aim_camera_active() {
            lock(&SCOPE_SCROLL).scroll(delta, now() / 1000);
        }
    }
    if (mouse.usFlags & MOUSE_MOVE_ABSOLUTE) == 0 {
        queue_motion(mouse.lLastX, mouse.lLastY, true);
    } else if !hwnd.is_null() {
        let mut rect = RECT::default();
        let mut cur = POINT::default();
        // SAFETY: queries window center and cursor screen position for absolute-pointer fallback.
        unsafe {
            if GetClientRect(hwnd, &mut rect) != 0 && GetCursorPos(&mut cur) != 0 {
                let mut center = POINT {
                    x: (rect.right - rect.left) / 2,
                    y: (rect.bottom - rect.top) / 2,
                };
                if ClientToScreen(hwnd, &mut center) != 0 {
                    queue_motion(cur.x - center.x, cur.y - center.y, false);
                    SetCursorPos(center.x, center.y);
                }
            }
        }
    }
}

/// Lets a test play: the title's window then counts as focused.
#[cfg(test)]
static TEST_FOCUS: AtomicBool = AtomicBool::new(false);

fn focused_window() -> Option<windows_sys::Win32::Foundation::HWND> {
    #[cfg(test)]
    if TEST_FOCUS.load(Ordering::Relaxed) {
        return Some(std::ptr::null_mut());
    }
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    // SAFETY: plain foreground window queries.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        (pid == GetCurrentProcessId()).then_some(hwnd)
    }
}

fn modifier_pair(a: u8, b: u8) -> bool {
    a != b && (same_key(a, b) || same_key(b, a))
}

fn same_key(bound: u8, held: u8) -> bool {
    bound == held || bound == mnk::normalize_rebind_vk(held)
}

/// F10 letter and punctuation bindings name exactly one scan. Plain bindings keep the old rule:
/// a US letter position wins, otherwise use the virtual key (either side for modifiers).
fn binding_held(bound: BoundKey, key: &KeyState) -> bool {
    if bound.scan != 0 {
        return u32::from(bound.scan) == key.scan_code;
    }
    same_key(bound.vk, mnk::legacy_vk(key))
}

#[cfg(test)]
pub(super) fn presses(b: &mnk::Bindings, control: &str, key: KeyState) -> bool {
    b.bound_keys(control).iter().any(|&vk| binding_held(vk, &key))
}

/// Whether any control has `key`.
pub(super) fn is_bound(b: &mnk::Bindings, key: &KeyState) -> bool {
    mnk::CONTROLS
        .iter()
        .flat_map(|c| b.bound_keys(c.key))
        .any(|vk| binding_held(vk, key))
}

/// Whether a key bound to the camera (`bindings.ini` `Camera`) is held (`crate::firstperson::camera`).
pub(crate) fn camera_key_held(keys: &[KeyState]) -> bool {
    let b = mnk::current();
    b.camera
        .iter()
        .any(|&vk| keys.iter().any(|k| binding_held(vk, k)))
}

/// [`camera_key_held`] for the mouse's buttons, polled where no window messages reach us.
pub(super) fn camera_button_held() -> bool {
    mouse_captured()
        && mnk::current()
            .camera
            .iter()
            .any(|key| mnk::is_mouse_button(key.vk) && mnk::button_down(key.vk))
}

fn scale_key_sticks(mut pad: PadState, factor: f32, in_menu: bool, scale_right: bool) -> PadState {
    if !in_menu || factor >= 1.0 {
        return pad;
    }
    let f = if factor.is_finite() {
        factor.clamp(0.1, 1.0)
    } else {
        1.0
    };
    pad.left_x *= f;
    pad.left_y *= f;
    if scale_right {
        pad.right_x *= f;
        pad.right_y *= f;
    }
    pad
}

/// Whether `key` is one of the aircraft keys (`bindings.ini` `Aircraft*`); at a pilot's controls these press only
/// what [`aircraft_pad`] says, not what the ordinary binding of the same key does.
fn is_aircraft_key(b: &mnk::Bindings, key: BoundKey) -> bool {
    b.aircraft
        .iter()
        .flatten()
        .any(|&a| a.overlaps(key) || modifier_pair(a.vk, key.vk))
}

/// What the aircraft keys press at a pilot's controls: throttle on the triggers (up the right, down the left),
/// pitch and roll on the left stick (nose down is up on the stick), yaw on X and B, the landing gear on the stick's
/// click. `held` says which keys, mouse buttons or wheel notches are down. Space and Mouse1 are not among them:
/// they act as at any seat (A, which a mission uses to drop a package, and the right trigger).
fn aircraft_pad(b: &mnk::Bindings, held: impl Fn(BoundKey) -> bool) -> PadState {
    let any = |i: usize| b.aircraft[i].iter().any(|&vk| held(vk));
    let axis = |i: usize| f32::from(u8::from(any(i)));
    let mut buttons = 0;
    for (i, bit) in [
        (mnk::AC_YAW_LEFT, X),
        (mnk::AC_YAW_RIGHT, B),
        (mnk::AC_GEAR, LEFT_STICK),
    ] {
        if any(i) {
            buttons |= bit;
        }
    }
    PadState {
        buttons,
        left_trigger: axis(mnk::AC_THROTTLE_DOWN),
        right_trigger: axis(mnk::AC_THROTTLE_UP),
        left_x: axis(mnk::AC_ROLL_RIGHT) - axis(mnk::AC_ROLL_LEFT),
        left_y: axis(mnk::AC_PITCH_DOWN) - axis(mnk::AC_PITCH_UP),
        ..Default::default()
    }
}

fn fallback_with_bindings(
    b: &mnk::Bindings,
    keys: &[KeyState],
    seat: VehicleSeat,
    cinematic: bool,
    in_menu: bool,
    wheel_key: Option<u8>,
) -> PadState {
    if !b.enabled {
        return PadState::default();
    }
    let driving = seat == VehicleSeat::Driver;
    let flying = seat == VehicleSeat::AircraftPilot;
    let handbrake_active = driving && !cinematic;
    let held = |key: BoundKey| {
        let vk = key.vk;
        if mnk::is_mouse_button(vk) {
            return false; // Mouse buttons are handled with swallow + seat awareness in `sample_overlay`.
        }
        if matches!(vk, mnk::WHEEL_UP | mnk::WHEEL_DOWN) {
            return wheel_key == Some(vk);
        }
        keys.iter().any(|k| binding_held(key, k))
    };
    let axis = |i: usize| -> f32 {
        if b.axes[i].iter().any(|&vk| held(vk)) {
            1.0
        } else {
            0.0
        }
    };
    let strip_mod = (driving && !cinematic) || flying;
    let button_held = |bound: BoundKey, bit| {
        if strip_mod && mnk::on_foot_modifier(bound.vk, bit) {
            return false;
        }
        let handbrake = handbrake_active && bit == X;
        if !flying && !handbrake {
            return held(bound);
        }
        let reserved = |key: BoundKey| {
            (flying && is_aircraft_key(b, key))
                || (handbrake && b.handbrake.iter().any(|&h| {
                    h.overlaps(key) || modifier_pair(h.vk, key.vk)
                }))
        };
        // One of a legacy letter's two positions can be reserved while the other still
        // presses this button. Apply the seat's priority to the actual press.
        if bound.scan == 0 && bound.vk.is_ascii_uppercase() {
            return keys.iter().any(|k| binding_held(bound, k) && !reserved(BoundKey::captured(k)));
        }
        held(bound) && !reserved(bound)
    };
    let mut buttons = b
        .buttons
        .iter()
        .filter(|&&(key, bit)| button_held(key, bit))
        .fold(0, |all, &(_, bit)| all | bit);
    if handbrake_active && b.handbrake.iter().any(|&vk| held(vk)) {
        buttons |= A;
    }
    // Cinematic camera in a vehicle: the handbrake key holds X (Auto Drive), and its A (jump on foot) stays out.
    if driving && cinematic && b.handbrake.iter().any(|&vk| held(vk)) {
        buttons = (buttons & !A) | X;
    }
    if b.focus.iter().any(|&vk| held(vk)) {
        buttons |= LEFT_STICK | RIGHT_STICK;
    }
    let (lt, rt, mut left_x, up, down) = (axis(0), axis(1), axis(3) - axis(2), axis(5), axis(4));
    let (left_trigger, right_trigger, left_y) = if driving {
        let pitch = if cinematic {
            0.0
        } else {
            f32::from(u8::from(held(BoundKey::plain(0x10))))
                - f32::from(u8::from(held(BoundKey::plain(0x11))))
        };
        (lt.max(down), rt.max(up), pitch)
    } else if flying {
        // Aircraft controls supply pitch, roll, throttle, yaw and landing gear.
        let ac = aircraft_pad(b, held);
        buttons |= ac.buttons;
        left_x = ac.left_x;
        (ac.left_trigger.max(lt), ac.right_trigger.max(rt), ac.left_y)
    } else {
        (lt, rt, up - down)
    };
    let (mut right_x, mut right_y) = (axis(7) - axis(6), axis(9) - axis(8));
    let r_len = right_x.hypot(right_y);
    if r_len > 1.0 {
        right_x /= r_len;
        right_y /= r_len;
    }

    scale_key_sticks(
        PadState {
            buttons,
            left_trigger,
            right_trigger,
            left_x,
            left_y,
            right_x,
            right_y,
        },
        *KEY_STICK_MENU,
        in_menu,
        true,
    )
}

/// Builds the stand-in gamepad state from held keys + `bindings.ini` (and legacy
/// cursor recentering when `JAXE_NATIVE_MOUSE=0`).
pub(super) fn fallback_for_seat(keys: &[KeyState], seat: VehicleSeat, cinematic: bool) -> PadState {
    let in_menu = crate::mousehook::is_menu_or_paused();
    if !native_mouse_enabled()
        && let Some(state) = mnk::sample(keys)
    {
        return scale_key_sticks(state, *KEY_STICK_MENU, in_menu, false);
    }
    let mut b = mnk::current();
    if seat == VehicleSeat::AircraftPilot && crate::mousehook::flying_drone() {
        b = Arc::new(drone_bindings(&b));
    }
    let wheel_key = if !in_menu && !crate::settings::menu_open() && !mouse_captured() {
        mnk::poll_wheel_key()
    } else {
        None
    };
    fallback_with_bindings(&b, keys, seat, cinematic, in_menu, wheel_key)
}

pub(super) fn merged(a: PadState, b: PadState) -> PadState {
    let further = |x: f32, y: f32| if y.abs() > x.abs() { y } else { x };
    PadState {
        buttons: a.buttons | b.buttons,
        left_trigger: further(a.left_trigger, b.left_trigger),
        right_trigger: further(a.right_trigger, b.right_trigger),
        left_x: further(a.left_x, b.left_x),
        left_y: further(a.left_y, b.left_y),
        right_x: further(a.right_x, b.right_x),
        right_y: further(a.right_y, b.right_y),
    }
}

/// The drone's keys, in place of the aircraft ones: Mouse1 / Mouse2 the throttle, W A S D the pitch and roll (left
/// stick), the middle button resets the zoom (stick click) and the wheel zooms (the bumpers). The mouse rotates it.
fn drone_bindings(b: &mnk::Bindings) -> mnk::Bindings {
    let mut d = b.clone();
    for (i, keys) in [
        (mnk::AC_THROTTLE_UP, &[1][..]),
        (mnk::AC_THROTTLE_DOWN, &[2]),
        (mnk::AC_YAW_LEFT, &[]),
        (mnk::AC_YAW_RIGHT, &[]),
        (mnk::AC_PITCH_DOWN, b"W"),
        (mnk::AC_PITCH_UP, b"S"),
        (mnk::AC_ROLL_LEFT, b"A"),
        (mnk::AC_ROLL_RIGHT, b"D"),
        (mnk::AC_GEAR, &[4]),
    ] {
        d.aircraft[i] = keys.iter().copied().map(BoundKey::plain).collect();
    }
    d.buttons.retain(|&(key, _)| !matches!(key.vk, mnk::WHEEL_UP | mnk::WHEEL_DOWN));
    d.buttons.push((BoundKey::plain(mnk::WHEEL_UP), RIGHT_SHOULDER));
    d.buttons.push((BoundKey::plain(mnk::WHEEL_DOWN), LEFT_SHOULDER));
    d
}

fn trigger_keys(b: &mnk::Bindings, keys: &[KeyState]) -> analog::Keys {
    let held = |i: usize| {
        b.analog[i].iter().any(|&bound| {
            if mnk::is_mouse_button(bound.vk) {
                mnk::mouse_or_wheel_held(bound.vk, None, false, false, false)
            } else {
                keys.iter().any(|k| binding_held(bound, k))
            }
        })
    };
    analog::Keys {
        light: [held(0), held(1)],
        less: [held(2), held(4)],
        more: [held(3), held(5)],
        full_rt: held(6),
        light_rt_start: b.light_rt_start,
    }
}

/// Apply keyboard and mouse pressure before merging any physical controller.
pub(super) fn analog_triggers(
    keys: &[KeyState],
    seat: VehicleSeat,
    typed: &mut PadState,
    mouse: &mut PadState,
) {
    static STATE: Mutex<Option<(analog::AnalogTriggers, std::time::Instant)>> = Mutex::new(None);
    let pressed = trigger_keys(&mnk::current(), keys);
    let drill = crate::drillhook::context() == crate::drillhook::TriggerContext::Drill;
    let mode = if seat == VehicleSeat::Driver && crate::revstep::active() {
        analog::Mode::Rev
    } else {
        trigger_mode(seat, drill, pressed)
    };
    let active = mode != analog::Mode::Off
        && native_mouse_enabled()
        && !crate::settings::menu_open()
        && !jaxe_gpu::pipeline::holding_input()
        && !cached_radial_wheel_active()
        && focused_window().is_some()
        && !crate::mousehook::is_menu_or_paused();
    let now = std::time::Instant::now();
    let mut state = lock(&STATE);
    let (triggers, last) = state.get_or_insert_with(|| (Default::default(), now));
    let dt = now
        .duration_since(std::mem::replace(last, now))
        .as_secs_f32();
    let mode = if active { mode } else { analog::Mode::Off };
    apply_pressure(triggers, dt, mode, pressed, typed, mouse);
}

fn trigger_mode(seat: VehicleSeat, drill: bool, pressed: analog::Keys) -> analog::Mode {
    use analog::Mode;
    match seat {
        VehicleSeat::Driver if pressed.light[1] => Mode::Throttle,
        VehicleSeat::None if drill => Mode::Drill,
        VehicleSeat::None => Mode::OnFoot,
        _ => Mode::Off,
    }
}

fn apply_pressure(
    triggers: &mut analog::AnalogTriggers,
    dt: f32,
    mode: analog::Mode,
    pressed: analog::Keys,
    typed: &mut PadState,
    mouse: &mut PadState,
) {
    let digital = [
        typed.left_trigger.max(mouse.left_trigger),
        typed.right_trigger.max(mouse.right_trigger),
    ];
    let out = triggers.step(dt, mode, digital, pressed);
    if mode != analog::Mode::Off {
        [typed.left_trigger, typed.right_trigger] = out;
        [mouse.left_trigger, mouse.right_trigger] = out;
    }
}

pub(super) fn apply_trigger_overrides(
    mut pad: PadState,
    lt: Option<f32>,
    rt: Option<f32>,
) -> PadState {
    if let Some(v) = lt {
        pad.left_trigger = v;
    }
    if let Some(v) = rt {
        pad.right_trigger = v;
    }
    pad
}

fn effective_base_triggers(
    pads: &[Option<PadState>; PADS],
    keys: &[KeyState],
    seat: VehicleSeat,
    cinematic: bool,
    overlay_lt: f32,
    overlay_rt: f32,
) -> (f32, f32) {
    let base = pads
        .iter()
        .flatten()
        .fold(fallback_for_seat(keys, seat, cinematic), |a, b| {
            merged(a, *b)
        });
    (
        base.left_trigger.max(overlay_lt),
        base.right_trigger.max(overlay_rt),
    )
}

/// Samples the per-poll native mouse overlay (auto-capture transitions,
/// mouse triggers/buttons, radial weapon wheel, and pause/map UI pulses).
pub(super) fn sample_overlay(pads: &[Option<PadState>; PADS], keys: &[KeyState]) -> PadOverlay {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
    };

    if !native_mouse_enabled() {
        jaxe_gpu::set_lighting_ui(crate::mousehook::menu_or_paused_cause());
        ON_FOOT_HELD.store(false, Ordering::Relaxed);
        CACHED_RADIAL_WHEEL_ACTIVE.store(false, Ordering::Relaxed);
        apply_effective_capture(std::ptr::null_mut(), false, false);
        return PadOverlay::default();
    }

    let menu_open = crate::settings::menu_open();
    let prev_menu_open = WAS_MENU_OPEN.swap(menu_open, Ordering::Relaxed);
    if menu_open || prev_menu_open {
        crate::mousehook::sync_vehicle_auto_center_from_env();
    }
    let focused = focused_window();
    if let Some(hwnd) = focused {
        GAME_HWND.store(hwnd as usize, Ordering::Relaxed);
    }
    let map_active = crate::mousehook::is_map_active();
    let menu_cause = crate::mousehook::menu_or_paused_cause_with_map(map_active);
    jaxe_gpu::set_lighting_ui(menu_cause);
    let in_menu = menu_cause.is_some();
    let want = should_capture_mouse(
        native_mouse_enabled(),
        USER_WANT_CAPTURE.load(Ordering::Relaxed),
        focused.is_some(),
        in_menu,
    );
    if CAPTURED.load(Ordering::Relaxed) != want {
        tracing::info!(
            want,
            window_focused = focused.is_some(),
            in_menu,
            menu_cause = menu_cause.unwrap_or("none"),
            map_active,
            user_wants = USER_WANT_CAPTURE.load(Ordering::Relaxed),
            "native mouse capture changes"
        );
    }
    apply_effective_capture(focused.unwrap_or(std::ptr::null_mut()), want, false);

    let seat = crate::mousehook::vehicle_seat_with_menu(in_menu);
    let cinematic = !in_menu && crate::mousehook::is_cinematic_camera_active();
    let wheel_active = crate::mousehook::is_radial_wheel_active_with_flags(in_menu, map_active);
    CACHED_RADIAL_WHEEL_ACTIVE.store(wheel_active, Ordering::Relaxed);
    let mode = resolve_input_mode(
        menu_open,
        map_active,
        in_menu,
        wheel_active,
        mouse_captured(),
    );

    // Use real host controls before merging the keyboard overlay. A connected
    // but untouched pad must not change the mouse's starting threshold.
    let driving = seat == VehicleSeat::Driver
        && mode == InputMode::Gameplay
        && !cinematic
        && crate::mousehook::auto_follow()
        && !crate::mousehook::is_first_person_aim_camera_active();
    let pad = driving && pads.iter().flatten().any(PadState::pressed);
    set_look_threshold(look_threshold(driving, pad));
    if pad && pads.iter().flatten().any(|p| p.right_x.abs().max(p.right_y.abs()) > 0.25) {
        // A deliberate stick look takes over from an earlier mouse gesture.
        crate::mousehook::clear_vehicle_look();
    }

    // Serialize the physical snapshot with button messages so an old "up"
    // sample cannot consume a new press.
    let mut ui = lock(&UI_STATE);
    // For button release / entry-exit swallow.
    let [phys_lmb, phys_rmb, phys_mmb, phys_xb1, phys_xb2] =
        [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
            .map(|vk| mnk::button_down(vk as u8));

    let ui_mode = if focused.is_some() {
        resolve_ui_mode(menu_open, menu_mouse_enabled(), map_active, in_menu)
    } else {
        UiMode::None
    };
    let ui_ctx = ui_step_ctx();
    let (ui_pad, drag_ended) = {
        let transition_drag_ended = ui.sync_mode(ui_mode, phys_lmb, phys_rmb, phys_mmb);
        if ui_mode != UiMode::Map {
            set_map_mouse_cursor_active(false);
        }
        if transition_drag_ended || ui_mode != UiMode::Map {
            clear_map_inputs();
        }
        let (pad, step_drag_ended) = ui.step(
            ui_mode,
            ui_ctx,
            PhysMouseButtons {
                lmb: phys_lmb,
                rmb: phys_rmb,
                mmb: phys_mmb,
                xb1: phys_xb1,
                xb2: phys_xb2,
            },
        );
        (pad, transition_drag_ended || step_drag_ended)
    };
    drop(ui);
    if drag_ended && let Some(hwnd) = focused {
        notify_window_cursor(hwnd);
    }

    // Notches scrolled where the bindings do not act must not act later, back in play.
    if !matches!(mode, InputMode::Gameplay | InputMode::Idle) {
        mnk::clear_wheel();
    }
    if !matches!(mode, InputMode::Gameplay | InputMode::RadialWheel) {
        ON_FOOT_HELD.store(false, Ordering::Relaxed);
        mnk::forget_clicks();
        if *RADIO_SCROLL {
            *lock(&RADIO) = None;
        }
    }
    match mode {
        InputMode::SettingsMenu | InputMode::Idle => {
            RIGHT_STICK_MOUSE_HELD.store(false, Ordering::Relaxed);
            *lock(&RIGHT_STICK_STATE) = RightStickMouseState::default();
            clear_map_inputs();
            PadOverlay {
                seat,
                cinematic,
                ..Default::default()
            }
        }
        InputMode::Map => {
            RIGHT_STICK_MOUSE_HELD.store(false, Ordering::Relaxed);
            *lock(&RIGHT_STICK_STATE) = RightStickMouseState::default();
            let mut pad = ui_pad;
            if !crate::mousehook::map_drag_hook_active() {
                let (dx, dy) = take_map_drag_delta();
                let (lx, ly) =
                    map_drag_stick_fallback(dx, dy, map_drag_sensitivity(), map_drag_invert());
                pad.left_x = lx;
                pad.left_y = ly;
            }
            PadOverlay {
                pad,
                seat,
                cinematic,
                ..Default::default()
            }
        }
        InputMode::Menu => {
            RIGHT_STICK_MOUSE_HELD.store(false, Ordering::Relaxed);
            *lock(&RIGHT_STICK_STATE) = RightStickMouseState::default();
            clear_map_inputs();
            PadOverlay {
                pad: ui_pad,
                seat,
                cinematic,
                ..Default::default()
            }
        }
        InputMode::RadialWheel | InputMode::Gameplay => {
            clear_map_inputs();
            if !phys_lmb {
                SWALLOW_LMB.store(false, Ordering::Relaxed);
            }
            if !phys_rmb {
                SWALLOW_RMB.store(false, Ordering::Relaxed);
            }
            if !phys_mmb {
                SWALLOW_MMB.store(false, Ordering::Relaxed);
            }
            let sw_lmb = SWALLOW_LMB.load(Ordering::Relaxed);
            let sw_rmb = SWALLOW_RMB.load(Ordering::Relaxed);
            let sw_mmb = SWALLOW_MMB.load(Ordering::Relaxed);
            let mut b = mnk::current();
            let wheel_key = if wheel_active {
                None
            } else {
                mnk::poll_wheel_key()
            };
            let ignored = |vk| match vk {
                1 => sw_lmb,
                2 => sw_rmb,
                4 => sw_mmb,
                _ => false,
            };
            let clicks = mnk::take_clicks(ignored);
            let held = |vk: u8| match vk {
                mnk::WHEEL_UP | mnk::WHEEL_DOWN => wheel_key == Some(vk),
                _ => mnk::is_mouse_button(vk) && clicks & (1 << vk) != 0,
            };
            let actual_seat = seat;
            let seat = control_seat(
                actual_seat,
                mode,
                crate::snapgun::two_sticks_active(),
                &b,
                keys,
                held,
            );
            ON_FOOT_HELD.store(seat != actual_seat, Ordering::Relaxed);
            let drone = seat == VehicleSeat::AircraftPilot && crate::mousehook::flying_drone();
            if drone {
                b = Arc::new(drone_bindings(&b));
            }
            let now_us = now();
            let script_look = !wheel_active
                && seat == VehicleSeat::None
                && crate::mousehook::is_script_camera_active();
            let (mut buttons, left_trigger, right_trigger, lt_mouse) = overlay_mouse_mapping(
                &b,
                seat,
                cinematic,
                wheel_active,
                script_look,
                wheel_key,
                held,
            );
            // Mouse buttons and wheel notches bound to the aircraft keys (the others are the keyboard's).
            let aircraft = if seat == VehicleSeat::AircraftPilot && !wheel_active {
                aircraft_pad(&b, |key| held(key.vk))
            } else {
                PadState::default()
            };
            buttons |= aircraft.buttons;
            let sticks = mouse_sticks(&b, seat, held);
            let left_trigger = left_trigger.max(aircraft.left_trigger).max(sticks.left_trigger);
            let right_trigger = right_trigger.max(aircraft.right_trigger).max(sticks.right_trigger);
            if *RADIO_SCROLL {
                buttons |= radio_buttons(
                    &mut lock(&RADIO),
                    mode,
                    seat == VehicleSeat::Driver && !cinematic && focused.is_some(),
                    now_us / 1000,
                );
            }
            if *WHEEL_HOLD_ON && seat == VehicleSeat::Driver {
                let mut latch = WHEEL_HOLD_LATCH.load(Ordering::Relaxed);
                if wheel_hold_step(&mut latch, lt_mouse, wheel_active) {
                    buttons |= LEFT_SHOULDER;
                }
                WHEEL_HOLD_LATCH.store(latch, Ordering::Relaxed);
            } else {
                WHEEL_HOLD_LATCH.store(false, Ordering::Relaxed);
            }

            let wheel = {
                let mut ws = lock(&WHEEL_STATE);
                if wheel_active || ws.active {
                    let dx = RAW_DX.swap(0, Ordering::AcqRel);
                    let dy = RAW_DY.swap(0, Ordering::AcqRel);
                    *lock(&BLEND_LATCH) = (0, 0, 0, 0);
                    let (base_lt, base_rt) = effective_base_triggers(
                        pads,
                        keys,
                        seat,
                        cinematic,
                        left_trigger,
                        right_trigger,
                    );
                    let ctx = WheelStepCtx {
                        now_us: now(),
                        engine_time_ms: crate::mousehook::engine_time_ms(),
                        pad_delivered_ts: PAD_DELIVERED_TS.load(Ordering::Relaxed),
                        base_lt,
                        base_rt,
                    };
                    step_radial_wheel(&mut ws, wheel_active, dx, dy, wheel_sensitivity(), ctx)
                } else {
                    RadialWheelOut::default()
                }
            };

            // The snap gun's step: the mouse is the left stick, with no key held, and
            // not the right one. WASD still reaches the left stick (`merged`).
            let snap_gun = !wheel_active && seat == VehicleSeat::None && crate::snapgun::active();
            let (snap_x, snap_y) = {
                let mut ls = lock(&SNAP_GUN_STICK);
                if snap_gun {
                    let dx = RAW_DX.swap(0, Ordering::AcqRel);
                    let dy = RAW_DY.swap(0, Ordering::AcqRel);
                    *lock(&BLEND_LATCH) = (0, 0, 0, 0);
                    // Keep the camera look from reading this as an idle one.
                    LAST_LOOK_PULL_US.store(now_us, Ordering::Relaxed);
                    // The stick is held where the mouse leaves it, so this is the right stick's
                    // held-modifier sensitivity (the radial wheel's), not the per-flick one.
                    let sens = DEFAULT_WHEEL_SENS
                        * (mouse_sensitivity() / mnk::DEFAULT_NATIVE_SENS).clamp(0.4, 2.5);
                    snap_gun_stick(&mut ls, dx, dy, sens, mouse_invert_y())
                } else {
                    *ls = RightStickMouseState::default();
                    (0.0, 0.0)
                }
            };
            let (right_x, right_y) = if wheel_active {
                RIGHT_STICK_MOUSE_HELD.store(false, Ordering::Relaxed);
                *lock(&RIGHT_STICK_STATE) = RightStickMouseState::default();
                (wheel.right_x, wheel.right_y)
            } else {
                // The garage door's step steers the right stick with the mouse as if the modifier
                // were held (so the camera stands down too); holding it works as well.
                let manual_rs = crate::snapgun::garage_active()
                    || b.right_stick_mouse.iter().copied().any(|bound| {
                        if mnk::is_mouse_button(bound.vk) {
                            held(bound.vk)
                        } else {
                            keys.iter().any(|k| binding_held(bound, k))
                        }
                    });
                // The drone turns on the right stick, so its mouse drives that stick as a scripted camera's does.
                let stick_look = script_look || drone;
                let mut rs = lock(&RIGHT_STICK_STATE);
                let last_look = LAST_LOOK_PULL_US.load(Ordering::Relaxed);
                let auto_rs =
                    last_look != 0 && now_us.saturating_sub(last_look) >= AUTO_RIGHT_STICK_IDLE_US;
                RIGHT_STICK_MOUSE_HELD.store(manual_rs || stick_look, Ordering::Relaxed);
                if manual_rs || stick_look {
                    // Refresh so releasing the modifier returns cleanly to camera aiming
                    // instead of tripping `auto_rs` before the next `look_pull` frame.
                    LAST_LOOK_PULL_US.store(now_us, Ordering::Relaxed);
                }
                let active_rs = !snap_gun && (manual_rs || stick_look || auto_rs);
                if active_rs {
                    rs.automatic = auto_rs && !manual_rs && !stick_look;
                    let dx = RAW_DX.swap(0, Ordering::AcqRel);
                    let dy = RAW_DY.swap(0, Ordering::AcqRel);
                    *lock(&BLEND_LATCH) = (0, 0, 0, 0);
                    let rs_sens = if stick_look {
                        0.065
                    } else {
                        DEFAULT_WHEEL_SENS
                    } * (mouse_sensitivity() / mnk::DEFAULT_NATIVE_SENS)
                        .clamp(0.4, 2.5);
                    // A stick-only camera needs a brief deflection per mouse movement.
                    // Let the game sample it across polls, then center the stick.
                    if !manual_rs && (dx != 0 || dy != 0 || now_us >= rs.motion_until_us) {
                        rs.cx = 0.0;
                        rs.cy = 0.0;
                        if dx != 0 || dy != 0 {
                            rs.motion_until_us = now_us + 32_000;
                        }
                    }
                    step_right_stick_mouse(
                        &mut rs,
                        true,
                        manual_rs,
                        dx,
                        dy,
                        rs_sens,
                        mouse_invert_y(),
                    )
                } else {
                    if rs.active {
                        *rs = RightStickMouseState::default();
                        RAW_DX.store(0, Ordering::Relaxed);
                        RAW_DY.store(0, Ordering::Relaxed);
                        *lock(&BLEND_LATCH) = (0, 0, 0, 0);
                    }
                    (0.0, 0.0)
                }
            };

            let pad = PadState {
                buttons,
                left_trigger,
                right_trigger,
                left_x: aircraft.left_x + snap_x,
                left_y: aircraft.left_y + snap_y,
                right_x,
                right_y,
            };
            PadOverlay {
                pad: merged(pad, sticks),
                lt_override: wheel.lt_override,
                rt_override: wheel.rt_override,
                seat,
                cinematic,
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn test_map_confirm() -> bool {
    TEST_FOCUS.store(true, Ordering::Relaxed);
    sample_overlay(&[None; PADS], &[]).pad.buttons & A != 0
}

#[cfg(test)]
pub(crate) fn test_driver_motion(mouse_x: i32, stick_x: f32) {
    TEST_FOCUS.store(true, Ordering::Relaxed);
    let mut pads = [None; PADS];
    pads[0] = Some(PadState { left_x: 0.6, right_x: stick_x, ..Default::default() });
    assert_eq!(sample_overlay(&pads, &[]).seat, VehicleSeat::Driver);
    assert!(mouse_captured());
    queue_motion(mouse_x, 0, true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driving_noise_expires_but_a_slow_pan_delivers_all_counts() {
        let mut look = DrivingLook::idle();
        let threshold = look_threshold(true, true);
        for t in [10, 200_000, 400_000] {
            assert_eq!(look.motion(1, 0, t, threshold), (0, 0));
            assert_eq!(look.motion(-1, 0, t + 1, threshold), (0, 0));
        }
        // Three small movements in the same direction are retained.
        for t in [410_000, 420_000, 430_000] {
            assert_eq!(look.motion(1, 0, t, threshold), (0, 0));
        }
        assert_eq!(look.motion(1, -1, 440_000, threshold), (4, -1));
        assert_eq!(look.motion(0, 1, 500_000, threshold), (0, 1));
        assert_eq!(look.motion(0, -1, 550_000, threshold), (0, 0));
        assert_eq!(look.motion(0, -1, 700_000, threshold), (0, 0));
        assert_eq!(look.motion(0, -1, 710_000, look_threshold(true, false)), (0, -2));
    }

    #[test]
    fn idle_mouse_leaves_vehicle_look_neutral_in_prediction_and_both_camera_blocks() {
        const NAME: &str = concat!(
            "modules::gameinput::native_mouse::tests::",
            "idle_mouse_leaves_vehicle_look_neutral_in_prediction_and_both_camera_blocks"
        );
        if mnk::alone(NAME, None, &[]).is_none() {
            return;
        }
        CAPTURED.store(true, Ordering::SeqCst);
        let pad = PadState { right_trigger: 0.8, ..Default::default() };
        set_look_threshold(look_threshold(true, pad.pressed()));
        queue_motion(1, 1, true);
        queue_motion(-1, -1, true);
        queue_motion(2, 0, false);
        assert_eq!(pending_mouse_delta(), (0, 0));
        assert_eq!(take_mouse_delta_at(1, 20_000), (0, 0));
        assert_eq!(take_mouse_delta_at(2, 20_100), (0, 0));

        queue_motion(6, -2, true);
        assert_eq!(pending_mouse_delta(), (8, -2));
        assert_eq!(take_mouse_delta_at(1, 30_000), (8, -2));
        assert_eq!(take_mouse_delta_at(2, 30_100), (8, -2));
        assert_eq!(pending_mouse_delta(), (0, 0));

        // On foot, a single count reaches the look block immediately.
        set_look_threshold(look_threshold(false, true));
        queue_motion(1, 0, true);
        assert_eq!(take_mouse_delta_at(1, 40_000), (1, 0));
    }

    #[test]
    fn driver_can_hold_and_trim_revs_without_switching_to_on_foot_controls() {
        let b = mnk::parse(include_str!("../../../../../bindings.ini")).unwrap();
        let mut triggers = analog::AnalogTriggers::default();
        let mut sample = |seat, down: &[u8]| {
            let keys: Vec<_> = down
                .iter()
                .map(|&virtual_key| KeyState {
                    virtual_key,
                    ..Default::default()
                })
                .collect();
            let mut typed = fallback_with_bindings(&b, &keys, seat, false, false, None);
            let mut mouse = PadState::default();
            let pressed = trigger_keys(&b, &keys);
            let mode = trigger_mode(seat, false, pressed);
            apply_pressure(&mut triggers, 0.01, mode, pressed, &mut typed, &mut mouse);
            let pad = merged(typed, mouse);
            [pad.left_trigger, pad.right_trigger]
        };
        use VehicleSeat::{AircraftPilot, Driver, Passenger};
        assert_eq!(sample(Driver, b"W"), [0.0, 1.0]);
        assert_eq!(sample(Driver, b"O"), [0.0, 0.5]);
        assert_eq!(sample(Driver, b"O9"), [0.0, 0.48]);
        for _ in 0..500 {
            assert_eq!(sample(Driver, b"O"), [0.0, 0.48]);
        }
        assert_eq!(sample(Driver, b"WO0"), [0.0, 0.5]);
        assert_eq!(sample(Driver, b"SO"), [1.0, 0.5]);
        assert_eq!(sample(Driver, b"OU"), [0.0, 0.5]);
        assert_eq!(sample(Driver, b"9"), [0.0, 0.0]);
        assert_eq!(sample(Driver, b"W"), [0.0, 1.0]);
        assert_eq!(sample(Driver, b"O9"), [0.0, 0.48]);
        assert_eq!(sample(Passenger, b"O"), [0.0, 0.0]);
        assert_eq!(sample(AircraftPilot, b"O"), [0.0, 0.0]);
        assert_eq!(sample(AircraftPilot, b"WO"), [0.0, 1.0]);
        assert_eq!(sample(Driver, b"O"), [0.0, 0.5]);
    }

    #[test]
    fn driver_light_rt_start_follows_the_binding_and_resets_after_release() {
        let b = mnk::parse("LightRT = P\nLightRTStart = 25\n").unwrap();
        let b = mnk::parse(&b.to_ini()).unwrap();
        let mut triggers = analog::AnalogTriggers::default();
        let mut sample = |seat, drill, held: &[u8]| {
            let keys: Vec<_> = held.iter().map(|&virtual_key| KeyState {
                virtual_key,
                ..Default::default()
            }).collect();
            let pressed = trigger_keys(&b, &keys);
            let mode = trigger_mode(seat, drill, pressed);
            let mut typed = PadState::default();
            let mut mouse = PadState::default();
            apply_pressure(&mut triggers, 0.01, mode, pressed, &mut typed, &mut mouse);
            merged(typed, mouse).right_trigger
        };
        use VehicleSeat::{Driver, None};
        assert_eq!(sample(Driver, false, b"O"), 0.0);
        assert_eq!(sample(Driver, false, b"P"), 0.25);
        assert_eq!(sample(Driver, false, b"P9"), 0.23);
        assert_eq!(sample(Driver, false, b"P"), 0.23);
        assert_eq!(sample(Driver, false, b"P0"), 0.25);
        assert_eq!(sample(Driver, false, b"P0"), 0.25);
        assert_eq!(sample(Driver, false, b"P"), 0.25);
        assert_eq!(sample(Driver, false, b"P0"), 0.27);
        assert_eq!(sample(Driver, false, b""), 0.0);
        assert_eq!(sample(Driver, false, b"P"), 0.25);
        assert_eq!(sample(None, false, b"P"), 0.5);
        assert_eq!(sample(None, true, b"P"), 0.5);
    }

    #[test]
    fn remapped_driver_throttle_survives_restart_and_leaves_the_host_pad_alone() {
        let mut b = mnk::Bindings::default();
        assert!(b.set_keys_for("LightRT", vec![b'P']));
        assert!(b.set_keys_for("RTMore", vec![b'6']));
        let b = mnk::parse(&b.to_ini()).unwrap();
        let key = |virtual_key| KeyState {
            virtual_key,
            ..Default::default()
        };
        let driver =
            |keys: &[KeyState]| trigger_mode(VehicleSeat::Driver, true, trigger_keys(&b, keys));
        assert_eq!(driver(&[key(b'O')]), analog::Mode::Off);
        assert_eq!(driver(&[key(b'P')]), analog::Mode::Throttle);
        let mut triggers = analog::AnalogTriggers::default();
        let mut typed = PadState::default();
        let mut mouse = PadState {
            right_trigger: 1.0,
            ..Default::default()
        };
        let keys = [key(b'P'), key(b'6')];
        apply_pressure(
            &mut triggers,
            0.01,
            driver(&keys),
            trigger_keys(&b, &keys),
            &mut typed,
            &mut mouse,
        );
        let host = PadState {
            right_trigger: 0.8,
            ..Default::default()
        };
        assert_eq!(merged(typed, mouse).right_trigger, 0.52);
        assert_eq!(merged(merged(host, typed), mouse).right_trigger, 0.8);
    }

    #[test]
    fn notches_scrolled_in_the_pause_menu_do_not_act_back_in_play() {
        const NAME: &str = concat!(
            "modules::gameinput::native_mouse::tests::",
            "notches_scrolled_in_the_pause_menu_do_not_act_back_in_play"
        );
        if mnk::alone(NAME, Some(b"RB = WheelUp\n"), &[]).is_none() {
            return;
        }
        let poll = || sample_overlay(&[None; PADS], &[]);
        crate::mousehook::test_pause(true);
        mnk::queue_wheel(3 * 120);
        poll();
        crate::mousehook::test_pause(false);
        poll();
        assert_eq!(mnk::poll_wheel_key(), None);
        // In play, not over a menu, a notch waits for the poll that maps it.
        mnk::queue_wheel(120);
        poll();
        assert_eq!(mnk::poll_wheel_key(), Some(mnk::WHEEL_UP));
    }

    #[test]
    fn the_stick_turns_the_warped_picture_in_play_only() {
        const NAME: &str = concat!(
            "modules::gameinput::native_mouse::tests::",
            "the_stick_turns_the_warped_picture_in_play_only"
        );
        if mnk::alone(NAME, None, &[]).is_none() {
            return;
        }
        let pad = Some(PadState { right_x: 0.75, right_y: -0.5, ..Default::default() });
        crate::mousehook::test_pause(false);
        assert_eq!(warp_stick(pad), Some((0.75, -0.5)));
        crate::mousehook::test_pause(true);
        assert_eq!(warp_stick(pad), Some((0.0, 0.0)));
        // No pad is not a pad at rest.
        assert_eq!(warp_stick(None), None);
    }

    #[test]
    fn a_button_released_outside_the_window_is_up_when_play_goes_on() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDOWN, WM_RBUTTONDOWN};
        const NAME: &str = concat!(
            "modules::gameinput::native_mouse::tests::",
            "a_button_released_outside_the_window_is_up_when_play_goes_on"
        );
        if mnk::alone(NAME, None, &[]).is_none() {
            return;
        }
        let held = |vk| mnk::mouse_or_wheel_held(vk, None, false, false, false);
        // Both pressed in the menu, the right one let go where the window gets no message.
        mnk::note_button(WM_LBUTTONDOWN, 0);
        mnk::note_button(WM_RBUTTONDOWN, 0);
        mnk::TEST_MOUSE.1.store(1 << 1, Ordering::Relaxed);
        assert!(held(1) && held(2));
        apply_effective_capture(std::ptr::null_mut(), true, false);
        assert!(!held(2), "let go");
        assert!(held(1), "still down");
        // A press in play latches as before.
        mnk::note_button(WM_RBUTTONDOWN, 0);
        assert!(held(2));
    }

    #[test]
    fn mouse_buttons_move_look_and_switch_the_camera_like_keys() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{WM_XBUTTONDOWN, WM_XBUTTONUP};
        const NAME: &str = concat!(
            "modules::gameinput::native_mouse::tests::",
            "mouse_buttons_move_look_and_switch_the_camera_like_keys"
        );
        const FILE: &[u8] = b"Focus = none\nMoveUp = Mouse4\nLookLeft = Mouse5\n\
            Camera = Mouse3, WheelUp\nRS = C\n";
        if mnk::alone(NAME, Some(FILE), &[]).is_none() {
            return;
        }
        TEST_FOCUS.store(true, Ordering::Relaxed);
        let poll = || sample_overlay(&[None; PADS], &[]).pad;
        poll();
        mnk::note_button(WM_XBUTTONDOWN, 1 << 16);
        assert_eq!((poll().left_y, poll().right_x), (1.0, 0.0));
        mnk::note_button(WM_XBUTTONDOWN, 2 << 16);
        let pad = poll();
        assert_eq!((pad.left_y, pad.right_x, pad.buttons), (1.0, -1.0, 0));
        mnk::note_button(WM_XBUTTONUP, 1 << 16);
        mnk::note_button(WM_XBUTTONUP, 2 << 16);
        note_pad_delivered(now());
        assert_eq!(poll(), PadState::default());

        // In a car the same bindings are the pedals, and a pilot has keys of their own.
        let b = mnk::parse("MoveUp = Mouse4\nMoveDown = Mouse5\nMoveLeft = Mouse3").unwrap();
        let sticks = |seat, down: &[u8]| mouse_sticks(&b, seat, |vk| down.contains(&vk));
        let car = sticks(VehicleSeat::Driver, &[4, 5]);
        assert_eq!((car.right_trigger, car.left_trigger, car.left_y), (1.0, 0.0, 0.0));
        assert_eq!(car.left_x, -1.0);
        assert_eq!(sticks(VehicleSeat::Driver, &[6]).left_trigger, 1.0);
        assert_eq!(sticks(VehicleSeat::AircraftPilot, &[4, 5, 6]), PadState::default());

        // One press or notch, one step of the camera. None from the pause menu.
        use windows_sys::Win32::UI::WindowsAndMessaging::{WM_MBUTTONDOWN, WM_MBUTTONUP};
        use crate::firstperson::take_presses;
        take_presses();
        mnk::note_button(WM_MBUTTONDOWN, 0);
        mnk::note_button(WM_MBUTTONUP, 0);
        assert_eq!(take_presses(), 1);
        mnk::queue_wheel(60);
        assert_eq!(take_presses(), 0);
        mnk::queue_wheel(60);
        assert_eq!(take_presses(), 1);
        mnk::queue_wheel(-120);
        assert_eq!(take_presses(), 0);
        crate::mousehook::test_pause(true);
        poll();
        mnk::note_button(WM_MBUTTONDOWN, 0);
        mnk::queue_wheel(120);
        assert_eq!(take_presses(), 0);
    }

    #[test]
    fn a_click_between_two_polls_acts_until_the_title_reads_it_and_once() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
        };
        const NAME: &str = concat!(
            "modules::gameinput::native_mouse::tests::",
            "a_click_between_two_polls_acts_until_the_title_reads_it_and_once"
        );
        if mnk::alone(NAME, None, &[]).is_none() {
            return;
        }
        TEST_FOCUS.store(true, Ordering::Relaxed);
        let fire = || sample_overlay(&[None; PADS], &[]).pad.right_trigger;
        // The click that takes the mouse back does not fire.
        assert!(!mouse_captured());
        mnk::note_button(WM_LBUTTONDOWN, 0);
        on_client_lbutton_down(std::ptr::null_mut(), 0, 0, None);
        mnk::note_button(WM_LBUTTONUP, 0);
        on_lbutton_up(std::ptr::null_mut());
        assert_eq!(fire(), 0.0);
        assert!(mouse_captured());

        mnk::note_button(WM_LBUTTONDOWN, 0);
        mnk::note_button(WM_LBUTTONUP, 0);
        assert_eq!([fire(), fire()], [1.0; 2], "not read yet");
        note_pad_delivered(now());
        assert_eq!([fire(), fire()], [0.0; 2], "read");

        // A hold lasts as long as the button is down, its message handled late.
        mnk::TEST_MOUSE.1.store(1 << 1, Ordering::Relaxed);
        assert_eq!(fire(), 1.0);
        note_pad_delivered(now());
        assert_eq!(fire(), 1.0);
        mnk::TEST_MOUSE.1.store(0, Ordering::Relaxed);
        mnk::note_button(WM_LBUTTONDOWN, 0);
        mnk::note_button(WM_LBUTTONUP, 0);
        assert_eq!(fire(), 0.0);

        // A click in the pause menu does not act in play.
        crate::mousehook::test_pause(true);
        fire();
        mnk::note_button(WM_RBUTTONDOWN, 0);
        mnk::note_button(WM_RBUTTONUP, 0);
        crate::mousehook::test_pause(false);
        assert_eq!(sample_overlay(&[None; PADS], &[]).pad.left_trigger, 0.0);
    }

    #[test]
    fn quick_space_tap_maps_to_one_pad_press() {
        const NAME: &str = concat!(
            "modules::gameinput::native_mouse::tests::",
            "quick_space_tap_maps_to_one_pad_press"
        );
        if mnk::alone(NAME, None, &[]).is_none() {
            return;
        }
        let bindings = mnk::Bindings::default();
        let poll = || {
            let mut keys = Vec::new();
            mnk::take_taps(&mut keys);
            let keys = keys
                .into_iter()
                .map(|virtual_key| KeyState {
                    virtual_key,
                    ..Default::default()
                })
                .collect::<Vec<_>>();
            fallback_with_bindings(&bindings, &keys, VehicleSeat::None, false, false, None).buttons
                & A
        };
        mnk::note_key(b' ', true, false);
        mnk::note_key(b' ', false, false);
        assert_eq!(poll(), A);
        assert_eq!(poll(), A, "until the title has read it");
        note_pad_delivered(now());
        assert_eq!(poll(), 0);
        mnk::note_key(b' ', true, false);
        mnk::note_key(b' ', false, false);
        mnk::forget_buttons();
        assert_eq!(poll(), 0);
    }

    #[test]
    fn snap_gun_stick_follows_the_mouse_and_stays_where_it_is_left() {
        let mut rs = RightStickMouseState::default();
        // The first frame of the step is centred, whatever the mouse did.
        assert_eq!(snap_gun_stick(&mut rs, 500, -500, 0.01, false), (0.0, 0.0));
        // Mouse right and up: the left stick goes right and up, not the other way.
        let (x, y) = snap_gun_stick(&mut rs, 10, -10, 0.01, false);
        assert!(x > 0.0 && y > 0.0, "{x} {y}");
        // The mouse rests: the stick stays, however long.
        for _ in 0..100 {
            assert_eq!(snap_gun_stick(&mut rs, 0, 0, 0.01, false), (x, y));
        }
        // Moving the mouse back brings it back.
        let (x2, y2) = snap_gun_stick(&mut rs, -10, 10, 0.01, false);
        assert!(x2.abs() < 1e-5 && y2.abs() < 1e-5, "{x2} {y2}");
        // Never past the unit circle, however far the mouse moved.
        let (x, y) = snap_gun_stick(&mut rs, 5_000, 5_000, 1.0, false);
        assert!(x.hypot(y) <= 1.0001, "{x} {y}");
        // The step ending (state reset) centres it for the next one.
        rs = RightStickMouseState::default();
        assert_eq!(snap_gun_stick(&mut rs, 10, 10, 0.01, false), (0.0, 0.0));
        // Inverted vertical flips only y.
        let mut inv = RightStickMouseState::default();
        snap_gun_stick(&mut inv, 0, 0, 0.01, true);
        let (ix, iy) = snap_gun_stick(&mut inv, 10, -10, 0.01, true);
        assert!(ix > 0.0 && iy < 0.0, "{ix} {iy}");
    }

    #[test]
    fn a_two_stick_step_gives_the_driver_wasd_as_the_left_stick_until_it_ends() {
        let b = mnk::Bindings::default();
        let sample = |virtual_key, two_sticks| {
            let keys = [KeyState { virtual_key, ..Default::default() }];
            let seat = control_seat(
                VehicleSeat::Driver,
                InputMode::Gameplay,
                two_sticks,
                &b,
                &keys,
                |_| false,
            );
            let pad = fallback_with_bindings(&b, &keys, seat, false, false, None);
            [pad.left_x, pad.left_y, pad.left_trigger, pad.right_trigger]
        };
        for (key, step, driving) in [
            (b'W', [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
            (b'S', [0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]),
            (b'A', [-1.0, 0.0, 0.0, 0.0], [-1.0, 0.0, 0.0, 0.0]),
            (b'D', [1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]),
        ] {
            assert_eq!(sample(key, true), step);
            assert_eq!(sample(key, false), driving);
        }
        // Only a driver's keys change, and only in play.
        let seat = |seat, mode| control_seat(seat, mode, true, &b, &[], |_| false);
        assert_eq!(
            seat(VehicleSeat::AircraftPilot, InputMode::Gameplay),
            VehicleSeat::AircraftPilot
        );
        assert_eq!(seat(VehicleSeat::Driver, InputMode::Menu), VehicleSeat::Driver);
    }

    #[test]
    fn on_foot_hold_routes_driver_aim_and_fire_to_triggers_until_release() {
        let mut b = mnk::Bindings::default();
        let w = KeyState {
            virtual_key: b'W',
            scan_code: 0x11,
            ..Default::default()
        };
        let p = KeyState {
            virtual_key: b'P',
            scan_code: 0x19,
            ..Default::default()
        };
        let sample = |b: &mnk::Bindings, keys: &[KeyState], wheel: bool| {
            let held = |vk| matches!(vk, 1 | 2);
            let mode = resolve_input_mode(false, false, false, wheel, true);
            let seat = control_seat(VehicleSeat::Driver, mode, false, b, keys, held);
            let typed = fallback_with_bindings(b, keys, seat, false, false, None);
            let (buttons, left_trigger, right_trigger, _) =
                overlay_mouse_mapping(b, seat, false, wheel, false, None, held);
            merged(
                typed,
                PadState {
                    buttons,
                    left_trigger,
                    right_trigger,
                    ..Default::default()
                },
            )
        };
        let shoulders = LEFT_SHOULDER | RIGHT_SHOULDER;
        assert_eq!(sample(&b, &[p], false).buttons, shoulders);
        assert!(b.set_keys_for("OnFootHold", vec![b'P']));
        for wheel in [false, true, false] {
            let driving = sample(&b, &[], wheel);
            assert_eq!(driving.buttons, shoulders);
            assert_eq!([driving.left_trigger, driving.right_trigger], [0.0, 0.0]);
            let aim = sample(&b, &[p, w], wheel);
            assert_eq!(aim.buttons & shoulders, 0);
            assert_eq!([aim.left_trigger, aim.right_trigger, aim.left_y], [1.0; 3]);
            let released = sample(&b, &[w], wheel);
            assert_eq!(released.buttons, shoulders);
            assert_eq!(
                [
                    released.left_trigger,
                    released.right_trigger,
                    released.left_y
                ],
                [0.0, 1.0, 0.0]
            );
        }
    }

    #[test]
    fn on_foot_hold_respects_capture_and_leaves_other_seats_alone() {
        let mut b = mnk::Bindings::default();
        assert!(b.set_keys_for("OnFootHold", vec![6]));
        let seat = |seat, mode, down| control_seat(seat, mode, false, &b, &[], |vk| down && vk == 6);
        for mode in [
            InputMode::Menu,
            InputMode::SettingsMenu,
            InputMode::Map,
            InputMode::Idle,
        ] {
            assert_eq!(seat(VehicleSeat::Driver, mode, true), VehicleSeat::Driver);
        }
        for actual in [
            VehicleSeat::AircraftPilot,
            VehicleSeat::Passenger,
            VehicleSeat::None,
        ] {
            assert_eq!(seat(actual, InputMode::Gameplay, true), actual);
        }
        assert_eq!(
            seat(VehicleSeat::Driver, InputMode::Gameplay, false),
            VehicleSeat::Driver
        );
        assert_eq!(
            seat(VehicleSeat::Driver, InputMode::Gameplay, true),
            VehicleSeat::None
        );
    }

    #[test]
    fn map_click_survives_polled_release_before_message() {
        let mut ui = UiState::default();
        let mode = UiMode::Map;
        let ctx = WheelStepCtx::default();
        ui.on_lmb_down_norm(mode, 10, 10, [0.0; 2], ctx);
        let (pad, _) = ui.step(mode, ctx, PhysMouseButtons::default());
        assert_eq!(pad.buttons & A, A);
        let later = WheelStepCtx {
            now_us: UI_PHASE_FALLBACK_US,
            ..ctx
        };
        ui.on_lmb_up(mode, later);
        let (pad, _) = ui.step(mode, later, PhysMouseButtons::default());
        assert_eq!(pad.buttons & A, 0);
    }

    #[test]
    fn map_middle_click_survives_polled_release() {
        let mut ui = UiState::default();
        let mode = UiMode::Map;
        ui.on_mmb_down_norm(mode, 10, 10, [0.0; 2]);
        let (pad, _) = ui.step(mode, WheelStepCtx::default(), PhysMouseButtons::default());
        assert_eq!(pad.buttons & (A | X), X);
    }

    #[test]
    fn map_drag_release_does_not_confirm() {
        let mut ui = UiState::default();
        let mode = UiMode::Map;
        let ctx = WheelStepCtx::default();
        ui.on_lmb_down_norm(mode, 10, 10, [0.0; 2], ctx);
        ui.on_mouse_move_with_norm(mode, 20, 10, [0.1, 0.0]);
        let (pad, ended) = ui.step(mode, ctx, PhysMouseButtons::default());
        assert!(ended);
        assert_eq!(pad.buttons & A, 0);
    }

    #[test]
    fn sights_follow_the_last_nonzero_delta() {
        let mut scroll = ScopeScroll::default();
        for delta in [120, -120] {
            for _ in 0..10_000 {
                scroll.sights(delta);
            }
            scroll.sights(0);
            assert_eq!(scroll.aim, delta > 0);
            scroll.sights(-delta.signum());
            assert_eq!(scroll.aim, delta < 0);
        }
    }

    #[test]
    fn sights_click_once_after_aim_and_cancel_on_reverse() {
        let mut scroll = ScopeScroll::default();
        for ms in 0..1000 {
            scroll.sights(120);
            assert_eq!(scroll.sight_click(false, ms), (180..250).contains(&ms));
        }
        scroll.sights(-1);
        assert!(!scroll.sight_click(false, 1000));
        scroll.sights(1);
        assert!(!scroll.sight_click(false, 1001));
        scroll.sights(-1);
        assert!(!scroll.sight_click(false, 1200));
    }

    #[test]
    fn sights_toggle_back_when_manual_aim_stays_held() {
        let mut scroll = ScopeScroll::default();
        assert!(!scroll.sight_click(true, 0));
        scroll.sights(120);
        assert!(scroll.sight_click(true, 300));
        assert!(!scroll.sight_click(true, 400));
        scroll.sights(-1);
        assert!(scroll.sight_click(true, 410));
        assert!(!scroll.sight_click(true, 500));
    }

    #[test]
    fn scope_scroll_reverses_immediately_after_a_burst() {
        let mut zoom = ScopeScroll::default();
        for ms in 0..24 {
            zoom.scroll(120, ms);
            assert_eq!(zoom.direction(ms), Some(mnk::WHEEL_UP));
        }
        zoom.scroll(-15, 24);
        assert_eq!(zoom.direction(24), Some(mnk::WHEEL_DOWN));
        zoom.scroll(-120, 75);
        assert_eq!(zoom.direction(174), Some(mnk::WHEEL_DOWN));
        assert_eq!(zoom.direction(175), None);
    }

    #[test]
    fn radio_waits_for_hud_then_steps_and_releases() {
        use InputMode::*;
        let mut state = None;
        assert_eq!(radio_buttons(&mut state, Gameplay, true, 0), 0);
        let wheel = &mut state.as_mut().unwrap().wheel;
        wheel.scroll(60);
        wheel.scroll(60);
        wheel.scroll(-120);
        let left = super::super::LEFT;
        assert_eq!(radio_buttons(&mut state, Gameplay, true, 1), left);
        let mut sample = |ms| radio_buttons(&mut state, RadialWheel, true, ms);
        assert_eq!(sample(100), left);
        assert_eq!(sample(199), left);
        assert_eq!(sample(200), left | RIGHT_SHOULDER);
        assert_eq!(sample(280), left);
        assert_eq!(sample(320), left | LEFT_SHOULDER);
        assert_eq!(sample(400), left);
        assert_eq!(sample(1319), left);
        assert_eq!(sample(1320), 0);
        assert!(state.is_none());
    }

    #[test]
    fn radio_scroll_during_hold_extends_the_selector_without_reopening() {
        use InputMode::*;
        let mut state = None;
        let left = super::super::LEFT;
        radio_buttons(&mut state, Gameplay, true, 0);
        state.as_mut().unwrap().wheel.scroll(120);
        assert_eq!(radio_buttons(&mut state, Gameplay, true, 1), left);
        assert_eq!(radio_buttons(&mut state, RadialWheel, true, 20), left);
        assert_eq!(
            radio_buttons(&mut state, RadialWheel, true, 120),
            left | RIGHT_SHOULDER
        );
        assert_eq!(radio_buttons(&mut state, RadialWheel, true, 500), left);
        state.as_mut().unwrap().wheel.scroll(-120);
        assert_eq!(
            radio_buttons(&mut state, RadialWheel, true, 900),
            left | LEFT_SHOULDER
        );
        assert_eq!(radio_buttons(&mut state, RadialWheel, true, 1200), left);
        assert_eq!(radio_buttons(&mut state, Menu, true, 1201), 0);
        assert!(state.is_none());
    }

    #[test]
    fn radio_cancels_on_timeout_menu_or_driver_exit() {
        use InputMode::*;
        for (mode, driving, ms) in [
            (Gameplay, true, 751),
            (RadialWheel, true, 751),
            (Menu, true, 2),
            (RadialWheel, false, 2),
        ] {
            let mut state = None;
            radio_buttons(&mut state, Gameplay, true, 0);
            state.as_mut().unwrap().wheel.scroll(120);
            radio_buttons(&mut state, Gameplay, true, 1);
            assert_eq!(radio_buttons(&mut state, mode, driving, ms), 0);
            assert!(state.is_none());
            assert_eq!(radio_buttons(&mut state, RadialWheel, true, 800), 0);
        }
    }

    #[test]
    fn azerty_m_and_comma_bound_together_send_separate_pad_buttons() {
        let Some(path) = mnk::alone(
            concat!(
                "modules::gameinput::native_mouse::tests::",
                "azerty_m_and_comma_bound_together_send_separate_pad_buttons"
            ),
            Some(b"Y = F\nX = R\n"),
            &[],
        ) else {
            return;
        };
        let m = super::super::message_key(b'M', 0x27 << 16);
        let comma = super::super::message_key(0xBC, 0x32 << 16);
        for (control, key) in [("Y", m), ("X", comma)] {
            crate::settings::listen_for_rebind(control);
            super::super::menu_input([None; PADS], vec![key]);
            super::super::menu_input([None; PADS], Vec::new());
        }
        let file = std::fs::read_to_string(path).unwrap();
        let b = mnk::parse(&file).unwrap();
        let press = |keys: &[KeyState]| {
            fallback_with_bindings(&b, keys, VehicleSeat::None, false, false, None).buttons
        };
        assert_eq!(press(&[m]), super::super::Y);
        assert_eq!(press(&[comma]), X);
        assert_eq!(press(&[m, comma]), super::super::Y | X);
        assert!(b.conflicts("Y").is_empty());
    }

    #[test]
    fn a_rebound_handbrake_leaves_the_other_legacy_key_for_x() {
        let Some(path) = mnk::alone(
            concat!(
                "modules::gameinput::native_mouse::tests::",
                "a_rebound_handbrake_leaves_the_other_legacy_key_for_x"
            ),
            Some(b"X = M\n"),
            &[],
        ) else {
            return;
        };
        let m = super::super::message_key(b'M', 0x27 << 16);
        let comma = super::super::message_key(0xBC, 0x32 << 16);
        crate::settings::listen_for_rebind("Handbrake");
        super::super::menu_input([None; PADS], vec![m]);
        super::super::menu_input([None; PADS], Vec::new());
        let b = mnk::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
        let press = |keys: &[KeyState]| {
            fallback_with_bindings(&b, keys, VehicleSeat::Driver, false, false, None).buttons
        };
        assert_eq!(press(&[m]), A);
        assert_eq!(press(&[comma]), X);
        assert_eq!(press(&[m, comma]), A | X);
    }

    #[test]
    fn azerty_keys_match_bindings_by_place_only() {
        let key = |scan_code, vk: u8| KeyState {
            scan_code,
            virtual_key: vk,
            ..Default::default()
        };
        // AZERTY: printed Q at the US A place, printed A at the US Q place.
        assert!(binding_held(BoundKey::plain(b'A'), &key(0x1E, b'Q')));
        assert!(!binding_held(BoundKey::plain(b'Q'), &key(0x1E, b'Q')));
        assert!(binding_held(BoundKey::plain(b'Q'), &key(0x10, b'A')));
        // Shift either side.
        assert!(binding_held(BoundKey::plain(0x10), &key(0x2A, 0xA0)));
    }

    #[test]
    fn right_stick_mouse_clamps_to_unit_circle_and_resets() {
        let mut rs = RightStickMouseState::default();
        // Manual entry starts dead-center even with stale delta.
        assert_eq!(
            step_right_stick_mouse(&mut rs, true, true, 50, -50, 0.01, false),
            (0.0, 0.0)
        );
        // Move up to top of circle, then left along arc -> clamped to radius 1.0.
        let (x1, y1) = step_right_stick_mouse(&mut rs, true, true, 0, -150, 0.01, false);
        assert!(x1.abs() < 1e-6 && (y1 - 1.0).abs() < 1e-6);
        let (x2, y2) = step_right_stick_mouse(&mut rs, true, true, -100, 0, 0.01, false);
        assert!(x2 < -0.6 && y2 > 0.6);
        assert!((x2.hypot(y2) - 1.0).abs() < 1e-5);
        // Release resets cleanly to center.
        assert_eq!(
            step_right_stick_mouse(&mut rs, false, false, 10, 10, 0.01, false),
            (0.0, 0.0)
        );
        assert!(!rs.active);
    }

    #[test]
    fn back_prompt_and_button_agree_on_foot_in_menus_and_in_aircraft() {
        use jaxe_game::prompts::PadControl;
        let old = mnk::parse("Enabled = true\nLS = Shift, Ctrl\nB = R, Backspace\nX = X").unwrap();
        let fps = mnk::parse(&mnk::standard_fps().to_ini()).unwrap();
        for (b, ctrl) in [(mnk::Bindings::default(), B), (old, B), (fps, A)] {
            let prompts = mnk::prompt_keys_for(&b);
            let back = &prompts.iter().find(|p| p.0 == PadControl::B).unwrap().1;
            assert_eq!(back.first(), Some(&8));
            for seat in [VehicleSeat::None, VehicleSeat::Driver, VehicleSeat::AircraftPilot] {
                for menu in [false, true] {
                    let press = |virtual_key| {
                        let key = KeyState { virtual_key, ..Default::default() };
                        fallback_with_bindings(&b, &[key], seat, false, menu, None)
                    };
                    assert_eq!(press(8).buttons & (A | B), B);
                    let pad = press(0x11);
                    let expected = if seat == VehicleSeat::None { ctrl } else { 0 };
                    assert_eq!(pad.buttons & (A | B), expected, "{seat:?}, menu={menu}");
                    if seat == VehicleSeat::AircraftPilot {
                        // Ctrl is no brake any more (S is), and the aircraft keys stay what they are.
                        assert_eq!(pad.left_trigger, 0.0);
                    }
                }
            }
        }
    }

    #[test]
    fn space_stays_a_and_mouse1_stays_the_trigger_at_an_aircraft_pilots_controls() {
        let b = mnk::Bindings::default();
        // A mission asks the pilot to drop a package with A, which is Space.
        let space = [KeyState { virtual_key: 0x20, ..Default::default() }];
        let pad = fallback_with_bindings(&b, &space, VehicleSeat::AircraftPilot, false, false, None);
        assert_eq!(pad.buttons & (A | RIGHT_SHOULDER), A);
        // Mouse1 is the right trigger, as in every other seat.
        let mouse1 = |seat| overlay_mouse_mapping(&b, seat, false, false, false, None, |vk| vk == 1);
        let (buttons, _, rt, _) = mouse1(VehicleSeat::AircraftPilot);
        assert_eq!((buttons & RIGHT_SHOULDER, rt), (0, 1.0));
    }

    #[test]
    fn a_mouse_button_remapped_to_an_aircraft_key_no_longer_pulls_its_trigger_when_piloting() {
        // LT = Mouse2 and RT = Mouse1 are the defaults; the roll takes over one button at a time.
        for (action, vk, roll) in [("AircraftRollLeft", 2, -1.0), ("AircraftRollRight", 1, 1.0)] {
            let mut b = mnk::Bindings::default();
            assert!(b.set_keys_for(action, vec![vk]));
            let mouse = |seat| overlay_mouse_mapping(&b, seat, false, false, false, None, |k| k == vk);
            let (_, lt, rt, _) = mouse(VehicleSeat::AircraftPilot);
            let ac = aircraft_pad(&b, |key| key.vk == vk);
            assert_eq!(
                (ac.left_x, lt.max(ac.left_trigger), rt.max(ac.right_trigger)),
                (roll, 0.0, 0.0),
                "{action}"
            );
            // On foot the button is still its trigger.
            let (_, lt, rt, _) = mouse(VehicleSeat::None);
            assert_eq!((lt, rt), if vk == 2 { (1.0, 0.0) } else { (0.0, 1.0) }, "{action}");
        }
    }

    #[test]
    fn one_bad_line_keeps_a_legacy_pilots_gear_and_confirm_buttons() {
        const NAME: &str = concat!(
            "modules::gameinput::native_mouse::tests::",
            "one_bad_line_keeps_a_legacy_pilots_gear_and_confirm_buttons"
        );
        let file = b"A = Space, Enter\nAircraftGear = P\nAircraftFire = Mouse1, Space\nY = badkey\n";
        let Some(path) = mnk::alone(NAME, Some(file), &[]) else {
            return;
        };
        let b = mnk::current();
        let press = |vk| {
            let keys = [KeyState { virtual_key: vk, ..Default::default() }];
            fallback_with_bindings(&b, &keys, VehicleSeat::AircraftPilot, false, false, None).buttons
        };
        assert_eq!(press(0x20) & (A | RIGHT_SHOULDER), A);
        assert_eq!(press(0x0d) & (A | RIGHT_SHOULDER), A);
        assert_eq!(press(b'P') & LEFT_STICK, LEFT_STICK);
        assert_eq!(press(b'G') & LEFT_STICK, 0);
        mnk::update(|live| live.invert_y = true).unwrap();
        let saved = std::fs::read_to_string(path).unwrap();
        assert!(!saved.contains("AircraftFire"));
        assert_eq!(mnk::parse(&saved).unwrap().keys_for("AircraftGear"), b"P");
    }

    #[test]
    fn legacy_fire_profile_keeps_both_confirm_keys_and_custom_gear_while_piloting() {
        let b = mnk::parse(
            "A = Space, Enter\nAircraftGear = P\nAircraftFire = Mouse1, Space\n",
        )
        .unwrap();
        let press = |vk, seat| {
            let keys = [KeyState { virtual_key: vk, ..Default::default() }];
            fallback_with_bindings(&b, &keys, seat, false, false, None).buttons
        };
        let pilot = VehicleSeat::AircraftPilot;
        assert_eq!(press(b'P', pilot) & LEFT_STICK, LEFT_STICK);
        assert_eq!(press(0x20, VehicleSeat::None) & (A | RIGHT_SHOULDER), A);
        assert_eq!(press(0x0d, pilot) & (A | RIGHT_SHOULDER), A);
        assert_eq!(press(0x20, pilot) & (A | RIGHT_SHOULDER), A);
    }

    #[test]
    fn the_drone_flies_on_the_mouse_buttons_and_wasd() {
        let b = drone_bindings(&mnk::Bindings::default());
        let key = |vk: u8| {
            let keys = [KeyState { virtual_key: vk, ..Default::default() }];
            fallback_with_bindings(&b, &keys, VehicleSeat::AircraftPilot, false, false, None)
        };
        for (vk, stick) in [(b'W', (0.0, 1.0)), (b'S', (0.0, -1.0)), (b'A', (-1.0, 0.0)), (b'D', (1.0, 0.0))] {
            let p = key(vk);
            assert_eq!((p.left_x, p.left_y), stick, "{vk}");
            assert_eq!((p.left_trigger, p.right_trigger, p.buttons), (0.0, 0.0, 0), "{vk}");
        }
        // The drone keeps the US W position, labelled Z on AZERTY.
        for (vk, scan, pitch) in [(b'Z', 0x11, 1.0), (b'W', 0x2C, 0.0)] {
            let keys = [super::super::message_key(vk, scan << 16)];
            let pad = fallback_with_bindings(&b, &keys, VehicleSeat::AircraftPilot, false, false, None);
            assert_eq!(pad.left_y, pitch);
        }
        // Mouse and wheel, merged as `sample_overlay` does.
        let mouse = |vk: u8| {
            let held = |k| k == vk;
            let (buttons, lt, rt, _) =
                overlay_mouse_mapping(&b, VehicleSeat::AircraftPilot, false, false, false, None, held);
            let ac = aircraft_pad(&b, |key| held(key.vk));
            (buttons | ac.buttons, lt.max(ac.left_trigger), rt.max(ac.right_trigger))
        };
        assert_eq!(mouse(1), (0, 0.0, 1.0));
        assert_eq!(mouse(2), (0, 1.0, 0.0));
        assert_eq!(mouse(4), (LEFT_STICK, 0.0, 0.0));
        assert_eq!(mouse(mnk::WHEEL_UP), (RIGHT_SHOULDER, 0.0, 0.0));
        assert_eq!(mouse(mnk::WHEEL_DOWN), (LEFT_SHOULDER, 0.0, 0.0));
        assert_eq!(key(0x20).buttons, A);
        // A plane keeps W for the throttle.
        let w = [KeyState { virtual_key: b'W', ..Default::default() }];
        let plane = fallback_with_bindings(&mnk::Bindings::default(), &w, VehicleSeat::AircraftPilot, false, false, None);
        assert_eq!((plane.right_trigger, plane.left_y), (1.0, 0.0));
    }

    #[test]
    fn both_default_confirm_keys_send_a_in_menus() {
        let b = mnk::Bindings::default();
        for (virtual_key, scan_code) in [(0x20, 0x39), (0x0d, 0x1c)] {
            let keys = [KeyState {
                virtual_key,
                scan_code,
                ..Default::default()
            }];
            let pad = fallback_with_bindings(&b, &keys, VehicleSeat::None, false, true, None);
            assert_eq!(pad.buttons, A);
        }
    }

    #[test]
    fn driving_stick_prompts_match_arm_motion_without_moving_the_vehicle() {
        use jaxe_game::prompts::PadControl as C;

        let b = mnk::Bindings::default();
        let caps = mnk::prompt_keys_driving_for(&b);
        let first = |control| caps.iter().find(|c| c.0 == control).unwrap().1[0];
        let press = |virtual_key| {
            let key = KeyState { virtual_key, ..Default::default() };
            fallback_with_bindings(&b, &[key], VehicleSeat::Driver, false, false, None)
        };
        for (stick, modifier, trigger, pedal, sign) in [
            (C::LeftStickUp, 0x10, C::RightTrigger, b'W', 1.0),
            (C::LeftStickDown, 0x11, C::LeftTrigger, b'S', -1.0),
        ] {
            assert_eq!(first(stick), modifier);
            let arm = press(modifier);
            assert_eq!((arm.left_y, arm.left_trigger, arm.right_trigger), (sign, 0.0, 0.0));
            assert_eq!(first(trigger), pedal);
            let drive = press(pedal);
            assert_eq!(drive.left_y, 0.0);
            assert_eq!(drive.right_trigger - drive.left_trigger, sign);
        }
    }

    #[test]
    fn driving_stick_click_label_matches_the_key_that_sends_the_click() {
        use jaxe_game::prompts::PadControl;
        for (bindings, click) in [
            (mnk::Bindings::default(), b'H'),
            (mnk::parse("Enabled = on\nLS = Shift, P").unwrap(), b'P'),
        ] {
            let press = |seat, virtual_key| {
                let key = KeyState { virtual_key, ..Default::default() };
                fallback_with_bindings(&bindings, &[key], seat, false, false, None)
            };
            let caps = mnk::prompt_keys_driving_for(&bindings);
            let (_, keys) = caps.iter().find(|c| c.0 == PadControl::LeftStick).unwrap();
            assert_eq!(keys, &[click]);
            assert_eq!(press(VehicleSeat::Driver, click).buttons & LEFT_STICK, LEFT_STICK);
            let shift = press(VehicleSeat::Driver, 0xA0);
            assert_eq!(shift.buttons & LEFT_STICK, 0);
            assert!(shift.left_y > 0.0);
            assert_eq!(press(VehicleSeat::None, 0xA0).buttons & LEFT_STICK, LEFT_STICK);
        }
    }

    #[test]
    fn shift_and_ctrl_leave_the_car_but_do_not_sprint_or_crouch_in_a_vehicle() {
        use jaxe_game::prompts::PadControl as C;
        use VehicleSeat::{AircraftPilot, Driver};
        const CTRL: u8 = 0xA2;
        const SHIFT: u8 = 0xA0;
        let press = |b: &mnk::Bindings, seat, virtual_key| {
            let key = KeyState { virtual_key, ..Default::default() };
            fallback_with_bindings(b, &[key], seat, false, false, None).buttons
        };
        let own = mnk::parse("Y = Ctrl\nX = Shift\nLB = Shift, Tab\nMenu = Ctrl").unwrap();
        for seat in [Driver, AircraftPilot] {
            assert_eq!(press(&own, seat, CTRL), super::super::Y | super::super::MENU, "{seat:?}");
            assert_eq!(press(&own, seat, SHIFT), X | LEFT_SHOULDER, "{seat:?}");
            // The pairs of on foot: sprint, and crouch in both presets.
            for b in [mnk::Bindings::default(), mnk::standard_fps()] {
                assert_eq!(press(&b, seat, CTRL), 0, "{seat:?}");
                assert_eq!(press(&b, seat, SHIFT), 0, "{seat:?}");
            }
        }
        // The key caps in the car name what works there.
        let caps = |b: &mnk::Bindings, control| {
            let caps = mnk::prompt_keys_driving_for(b);
            caps.into_iter().find(|c| c.0 == control).unwrap().1
        };
        assert_eq!(caps(&own, C::Y), [0x11]);
        assert_eq!(caps(&own, C::X), [0x10]);
        assert_eq!(caps(&own, C::LeftShoulder), [0x10, 9]);
        for b in [mnk::Bindings::default(), mnk::standard_fps()] {
            for control in [C::A, C::B, C::LeftStick] {
                assert!(!caps(&b, control).iter().any(|vk| matches!(vk, 0x10 | 0x11)));
            }
        }
    }

    #[test]
    fn space_routes_to_x_on_foot_handbrake_while_driving_and_x_in_cinematic_mode() {
        let b = mnk::Bindings::default();
        let space = [KeyState {
            scan_code: 0x39,
            code_point: 0x20,
            virtual_key: 0x20,
            dead_key: false,
        }];
        let x_key = [KeyState {
            scan_code: 0x2D,
            code_point: u32::from(b'x'),
            virtual_key: b'X',
            dead_key: false,
        }];
        // On foot: Space sends A (the title's jump), not X.
        let on_foot = fallback_with_bindings(&b, &space, VehicleSeat::None, false, false, None);
        assert_eq!(on_foot.buttons & (A | X), A);
        // Normal driving: Space sends A (Handbrake), not X; dedicated X key still sends X.
        let driving = fallback_with_bindings(&b, &space, VehicleSeat::Driver, false, false, None);
        assert_eq!(driving.buttons & (A | X), A);
        let driving_x = fallback_with_bindings(&b, &x_key, VehicleSeat::Driver, false, false, None);
        assert_eq!(driving_x.buttons & (A | X), X);
        // Cinematic camera in vehicle: Space sends X (Enable Auto Drive), not Handbrake A.
        let cinematic = fallback_with_bindings(&b, &space, VehicleSeat::Driver, true, false, None);
        assert_eq!(cinematic.buttons & (A | X), X);
        // At an aircraft's controls Shift is the throttle and Ctrl the brake, W and S the nose, and neither clicks the stick.
        let key = |vk: u8| {
            [KeyState {
                scan_code: 0,
                code_point: 0,
                virtual_key: vk,
                dead_key: false,
            }]
        };
        let pilot = |vk: u8| {
            fallback_with_bindings(
                &b,
                &key(vk),
                VehicleSeat::AircraftPilot,
                false,
                false,
                None,
            )
        };
        // Shift and Ctrl are no throttle and no brake now, and still press nothing (no sprint click, no B).
        for vk in [0x10, 0x11] {
            let p = pilot(vk);
            assert_eq!(
                (p.left_trigger, p.right_trigger, p.buttons & (LEFT_STICK | B)),
                (0.0, 0.0, 0)
            );
        }
        // W / S the throttle, A / D the rudder (X / B), Num8 / Num5 the nose, Num4 / Num6 the roll.
        let up = pilot(b'W');
        assert_eq!((up.right_trigger, up.left_y), (1.0, 0.0));
        assert_eq!(pilot(b'S').left_trigger, 1.0);
        assert_eq!(pilot(b'A').buttons & (X | B), X);
        assert_eq!(pilot(b'D').buttons & (X | B), B);
        assert_eq!(pilot(b'A').left_x, 0.0);
        assert_eq!(pilot(0x68).left_y, 1.0);
        assert_eq!(pilot(0x65).left_y, -1.0);
        assert_eq!(pilot(0x64).left_x, -1.0);
        assert_eq!(pilot(0x66).left_x, 1.0);
        assert_eq!(pilot(b'G').buttons & LEFT_STICK, LEFT_STICK);
        // Space is still A (a mission's drop a package) and nothing fires on RB; Mouse1 is the right trigger.
        assert_eq!(pilot(0x20).buttons & (A | RIGHT_SHOULDER), A);
        let mouse1 = |seat| overlay_mouse_mapping(&b, seat, false, false, false, None, |vk| vk == 1);
        let (buttons, _, rt, _) = mouse1(VehicleSeat::AircraftPilot);
        assert_eq!((buttons & RIGHT_SHOULDER, rt), (0, 1.0));
        assert_eq!(aircraft_pad(&b, |key| matches!(key.vk, 1 | 0x20)), PadState::default());
        assert_eq!(mouse1(VehicleSeat::None).2, 1.0);
        // Every other seat is what it was: the aircraft keys do nothing there, the ordinary keys act as before.
        let keys_of = |vks: &[u8]| -> Vec<KeyState> {
            vks.iter()
                .map(|&virtual_key| KeyState { virtual_key, ..Default::default() })
                .collect()
        };
        for seat in [VehicleSeat::None, VehicleSeat::Driver, VehicleSeat::Passenger] {
            // Num8 Num5 Num4 Num6 G press nothing (Space and W are the ordinary keys, tested above).
            let idle = fallback_with_bindings(&b, &keys_of(&[0x68, 0x65, 0x64, 0x66, b'G']), seat, false, false, None);
            assert_eq!(idle, PadState::default(), "{seat:?}");
            // Space still jumps (A) on foot and handbrakes (A) in a car; it never fires (RB).
            let space = fallback_with_bindings(&b, &keys_of(&[0x20]), seat, false, false, None);
            assert_eq!(space.buttons & RIGHT_SHOULDER, 0, "{seat:?}");
            if seat != VehicleSeat::Passenger {
                assert_eq!(space.buttons & A, A, "{seat:?}");
            }
            // A and D do not press X and B (yaw) outside an aircraft: they are the stick.
            let a = fallback_with_bindings(&b, &keys_of(b"A"), seat, false, false, None);
            assert_eq!((a.left_x, a.buttons & (X | B)), (-1.0, 0), "{seat:?}");
        }
        // The mouse's trigger buttons are untouched on foot and in a driver seat (Mouse1 is RT, not RB, on foot).
        let (on_foot_buttons, _, rt_foot, _) =
            overlay_mouse_mapping(&b, VehicleSeat::None, false, false, false, None, |vk| vk == 1);
        assert_eq!((on_foot_buttons & RIGHT_SHOULDER, rt_foot), (0, 1.0));
        let (driver_buttons, _, _, _) =
            overlay_mouse_mapping(&b, VehicleSeat::Driver, false, false, false, None, |vk| vk == 1);
        assert_eq!(driver_buttons & RIGHT_SHOULDER, RIGHT_SHOULDER);
        // On foot W is still the left stick and the aircraft keys do nothing.
        let walk = fallback_with_bindings(&b, &key(b'W'), VehicleSeat::None, false, false, None);
        assert_eq!((walk.left_y, walk.right_trigger), (1.0, 0.0));
        let foot_num = fallback_with_bindings(&b, &key(0x68), VehicleSeat::None, false, false, None);
        assert_eq!(foot_num.left_y, 0.0);
        // Normal driving: Ctrl leans back on the left stick and does not press B.
        let drive_ctrl =
            fallback_with_bindings(&b, &key(0x11), VehicleSeat::Driver, false, false, None);
        assert_eq!((drive_ctrl.left_y, drive_ctrl.buttons & B), (-1.0, 0));
        // Cinematic camera in vehicle: Ctrl sends B (Hold CTRL to enable auto drive), not stick lean.
        let cine_ctrl =
            fallback_with_bindings(&b, &key(0x11), VehicleSeat::Driver, true, false, None);
        assert_eq!((cine_ctrl.left_y, cine_ctrl.buttons & B), (0.0, B));
    }

    #[test]
    #[ignore]
    fn hot_path_bench() {
        use std::hint::black_box;
        use std::time::Instant;

        // Warm up store once.
        let _ = mnk::current();
        CAPTURED.store(true, Ordering::SeqCst);

        // 1. Single-threaded scalar getters (1,000,000 calls = 250k x 4 getters).
        let n1 = 250_000u64;
        let t0 = Instant::now();
        let mut acc = 0.0f64;
        for _ in 0..n1 {
            acc += f64::from(u8::from(black_box(native_mouse_enabled())));
            acc += f64::from(u8::from(black_box(menu_mouse_enabled())));
            acc += f64::from(black_box(mouse_sensitivity()));
            acc += f64::from(u8::from(black_box(mouse_invert_y())));
        }
        black_box(acc);
        let d1 = t0.elapsed();

        // 2. 4-thread contended scalar getters (4 threads x 250,000 x 4 calls).
        let t0 = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    let mut local = 0.0f64;
                    for _ in 0..n1 {
                        local += f64::from(u8::from(black_box(native_mouse_enabled())));
                        local += f64::from(u8::from(black_box(menu_mouse_enabled())));
                        local += f64::from(black_box(mouse_sensitivity()));
                        local += f64::from(u8::from(black_box(mouse_invert_y())));
                    }
                    black_box(local);
                });
            }
        });
        let d2 = t0.elapsed();

        // 3. Captured-gameplay WM_MOUSEMOVE path (200,000 events).
        let n3 = 200_000u64;
        let t0 = Instant::now();
        for i in 0..n3 {
            on_ui_mouse_move(
                std::ptr::null_mut(),
                (i & 0x3ff) as i32,
                ((i >> 4) & 0x3ff) as i32,
                Some((3840, 2160)),
            );
        }
        let d3 = t0.elapsed();

        // 4. Captured-gameplay UI screen guard path (200,000 calls).
        let t0 = Instant::now();
        let mut hits = 0u64;
        for _ in 0..n3 {
            let skip = mouse_captured()
                || !has_pending_menu_hover()
                || crate::settings::menu_open()
                || !menu_mouse_enabled()
                || crate::mousehook::is_map_active()
                || is_map_dragging()
                || cached_radial_wheel_active()
                || !crate::mousehook::is_menu_or_paused();
            if !skip {
                hits += 1;
            }
        }
        black_box(hits);
        let d4 = t0.elapsed();

        // 5. Captured-gameplay look_returned hot checks (200,000 calls).
        let t0 = Instant::now();
        let mut s_acc = 0.0f32;
        for _ in 0..n3 {
            if !cached_radial_wheel_active() && !right_stick_mouse_active() {
                s_acc += mouse_sensitivity() * if mouse_invert_y() { -1.0 } else { 1.0 };
            }
        }
        black_box(s_acc);
        let d5 = t0.elapsed();

        CAPTURED.store(false, Ordering::SeqCst);

        println!("=== MNK HOT-PATH BENCHMARK ===");
        println!(
            "1. 1-thread getters (1M calls):         {:8.2} ms ({:6.1} ns/call)",
            d1.as_secs_f64() * 1e3,
            d1.as_nanos() as f64 / (n1 * 4) as f64
        );
        println!(
            "2. 4-thread contended getters (4M):     {:8.2} ms ({:6.1} ns/call wall, {:6.1} ns/call/thread)",
            d2.as_secs_f64() * 1e3,
            d2.as_nanos() as f64 / (n1 * 16) as f64,
            d2.as_nanos() as f64 / (n1 * 4) as f64
        );
        println!(
            "3. Gameplay WM_MOUSEMOVE (200k):        {:8.2} ms ({:6.1} ns/event)",
            d3.as_secs_f64() * 1e3,
            d3.as_nanos() as f64 / n3 as f64
        );
        println!(
            "4. Gameplay UI guard (200k):            {:8.2} ms ({:6.1} ns/frame)",
            d4.as_secs_f64() * 1e3,
            d4.as_nanos() as f64 / n3 as f64
        );
        println!(
            "5. Gameplay look_returned (200k):       {:8.2} ms ({:6.1} ns/call)",
            d5.as_secs_f64() * 1e3,
            d5.as_nanos() as f64 / n3 as f64
        );
    }
}

#[cfg(test)]
pub(super) fn probe_input(x: i32, y: i32) {
    TEST_FOCUS.store(true, Ordering::Relaxed);
    if x != 0 || y != 0 {
        assert!(mouse_captured());
        queue_motion(x, y, true);
    }
}
#[cfg(test)]
pub(super) fn probe_elapsed(us: u64) {
    assert!(now() > us);
    LAST_LOOK_PULL_US.store(now() - us, Ordering::Relaxed);
}
