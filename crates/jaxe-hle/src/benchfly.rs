//! The unattended moving benchmark. With `JAXE_DRIVE_BENCH=1` the default
//! camera follows a closed route independently of the character and input.
//! Depth of field is disabled for this view. The world and population stream around it. The benchmark never
//! moves the player on this path, so route obstacles cannot hit the player.
//! While the player is unattended, clear outstanding crimes, witnesses,
//! police response and wanted level, including reports that arrive late.
//!
//! The driver waits for shader preparation, enters the world, fixes noon,
//! and holds the camera at the start for `JAXE_DRIVE_SETTLE` seconds (60,
//! or 0 for no warmup). Then it flies at `JAXE_DRIVE_SPEED` m/s (20) or
//! `JAXE_DRIVE_STEP` m per frame, `JAXE_DRIVE_UP` m above the waypoints,
//! for `JAXE_DRIVE_LAPS` laps (2). The presented viewport must match the
//! requested position, direction and field of view. Unsupported builds
//! refuse the drive. The route hash distinguishes the camera policy.
//!
//! `JAXE_DRIVE_CAMERA=0` explicitly requests the legacy player-warp route
//! for reproduction. That mode uses the title's physics and can collide.
//! `JAXE_DRIVE_TAPS` and the optional death guard apply to that mode.
//!
//! `JAXE_DRIVE_DIR=<folder>` (default: the folder of `JAXE_DRIVE_DONE`):
//! `tp-log.txt` (the route line and `lap N start/end unix=..` lines, used to
//! cut a frame-time capture into laps), `fly-progress.txt` every second and
//! `fly-end.txt` (ends with `done`).
//!
//! A player change or a displacement over 50 m invalidates a detached flight.
//! Only a completed, validated flight reports success via `JAXE_DRIVE_DONE`.
//!
//! Unset (or not `1`): [`install`] returns at once, no thread, no hook; the
//! input poll's [`pad_hold`] is one relaxed load.
//!
//! Title addresses (Ghidra, image base 0x140000000; the image as mapped is
//! image + (address - 0x140000000)); they fit one known build of the
//! executable, and every one is checked before use, so another build stops
//! the benchmark instead of writing anywhere: the global 0x14ab56e38 holds
//! the local player entity; its transform: right +0x40, forward +0x50, up
//! +0x60, the position +0x70 packed as `f32` local x, y, z, `i16` cell x,
//! cell y of 32 m. 0x14a02cf70: the streaming focus, packed the same way.
//! The setter `Entity_SetMatrix` 0x145270110 (entity, &matrix, notify,
//! physics, warp); the entity's vtable slot +0x170 must hold it or a known
//! override, checked before each use and every 60 frames during the fly. The
//! clock: `i32` hour, minute, second at 0x14ab5cdd0, the pause its missions and
//! scripts set at 0x1492e0031.

mod camera;
mod law;
mod titlecalls;

use std::collections::VecDeque;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE,
    PAGE_WRITECOPY, VirtualQuery,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The loop (x y z at road level): from the
/// first city spot north past the second, round a block of about 600 m x
/// 1800 m, and back to the start: 4,698.6 m a lap.
const ROUTE: [[f32; 3]; 6] = [
    [-690.2, 170.8, 3.7],
    [-709.2, 514.6, 4.1],
    [-747.0, 1199.0, 4.0],
    [-150.0, 1200.0, 4.0],
    [-150.0, -600.0, 4.0],
    [-650.0, -600.0, 4.0],
];
/// How far above the route's start the warp puts the player.
const WARP_UP: f32 = 1.5;

/// The protections that allow a write (and so a read).
const WRITABLE: u32 =
    PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
/// The protections that allow a read.
const READABLE: u32 = WRITABLE | PAGE_READONLY | PAGE_EXECUTE_READ;
const GHIDRA_BASE: u64 = 0x1_4000_0000;
const PLAYER_GLOBAL: u64 = 0x1_4ab5_6e38;
const FOCUS_GLOBAL: u64 = 0x1_4a02_cf70;
const BASIS_AT: usize = 0x40;
const ENTITY_LEN: usize = 0x40;
const POS_LEN: usize = 16;
const CELL: f64 = 32.0;
const BASIS_TOLERANCE: f32 = 0.1;
const KEPT: f32 = 1.0;
const USER_END: u64 = 0x8000_0000_0000;
const XY_MOST: f32 = 20000.0;
const Z_MOST: f32 = 3000.0;
const ENTITY_SET_MATRIX: u64 = 0x1_4527_0110;
const PHYSICAL_SET_MATRIX: u64 = 0x1_401a_5f20;
const PED_SET_MATRIX: u64 = 0x1_4506_e300;
const SET_MATRIX_SLOT: usize = 0x170;
const CLOCK_GLOBAL: u64 = 0x1_4ab5_cdd0;
/// While it is 1 the title's clock adds no minutes. The length of a minute
/// (0x147f028e4) is not for this: the title divides by it.
const CLOCK_PAUSE: u64 = 0x1_492e_0031;
/// How long a job for the main thread is waited for.
const CALL_WAIT: Duration = Duration::from_secs(5);
/// The setter's flags: bit 0 notify, bit 1 physics, bit 2 warp.
const FLAGS: u8 = 0b111;
/// How often (in frame boundaries) the entity's vtable slot is checked again during the fly.
const FLY_RECHECK_EVERY: u64 = 60;
const FLY_RUNNING: u8 = 0;
const FLY_FINISHED: u8 = 1;
const FLY_STOPPED: u8 = 2;
const FLY_FAILED: u8 = 3;
/// A displacement beyond this from the start (or between legacy warps)
/// is treated as a possible death or respawn.
const DEATH_DRIFT: f32 = 50.0;

const _: () = assert!(size_of::<MEMORY_BASIC_INFORMATION>() == 48);

fn var(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Set when the fly's lap 1 starts (the first lap marker), for other code
/// that splits loading from play.
pub static LAP_STARTED: AtomicBool = AtomicBool::new(false);

/// `JAXE_DRIVE_BENCH=1`. Read once.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| var("JAXE_DRIVE_BENCH").is_some_and(|v| v == "1"))
}

/// Only the detached drive needs samples from the Jaxe upscaler dispatch.
pub fn detached() -> bool {
    var("JAXE_DRIVE_CAMERA").as_deref() != Some("0")
}

/// The run's settings, from the switches.
#[derive(Clone, Debug)]
struct Plan {
    laps: u32,
    settle_s: u64,
    /// m/s of real time, when `step` is `None`.
    speed: f32,
    /// m per frame boundary.
    step: Option<f32>,
    up: f32,
    detached: bool,
    taps: bool,
    /// `JAXE_DRIVE_GOD=1`.
    god: bool,
    boot: Duration,
    dir: Option<PathBuf>,
    exit_file: Option<PathBuf>,
}

fn number(name: &str, default: f32, lo: f32, hi: f32) -> f32 {
    match var(name) {
        None => default,
        Some(v) => match v
            .parse::<f32>()
            .ok()
            .filter(|x| x.is_finite() && (lo..=hi).contains(x))
        {
            Some(x) => x,
            None => {
                tracing::warn!("{name}={v:?} is not a number from {lo} to {hi}; {default} is used");
                default
            }
        },
    }
}

fn settle_ticks(seconds: u64) -> u64 {
    if seconds == 0 {
        0
    } else {
        (seconds / 5).max(1)
    }
}

fn plan() -> Plan {
    let exit_file = var("JAXE_DRIVE_DONE").map(PathBuf::from);
    let dir = var("JAXE_DRIVE_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            exit_file
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
        })
        .filter(|d| !d.as_os_str().is_empty());
    let step = var("JAXE_DRIVE_STEP").map(|_| number("JAXE_DRIVE_STEP", 0.5, 0.001, 50.0));
    let detached = detached();
    Plan {
        detached,
        laps: number("JAXE_DRIVE_LAPS", 2.0, 1.0, 100.0) as u32,
        settle_s: number("JAXE_DRIVE_SETTLE", 60.0, 0.0, 3600.0) as u64,
        speed: number("JAXE_DRIVE_SPEED", 20.0, 0.1, 200.0),
        step,
        up: number(
            "JAXE_DRIVE_UP",
            if var("JAXE_STREET_ROUTE").is_some() {
                1.5
            } else {
                6.0
            },
            -100.0,
            1000.0,
        ),
        taps: !detached && var("JAXE_DRIVE_TAPS").is_none_or(|v| v != "0"),
        god: var("JAXE_DRIVE_GOD").is_some_and(|v| v == "1"),
        boot: Duration::from_secs(number("JAXE_DRIVE_BOOT", 600.0, 30.0, 7200.0) as u64),
        dir,
        exit_file,
    }
}

/// With `JAXE_DRIVE_BENCH=1`: installs the frame boundary and starts the
/// driver thread; else does nothing.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize, hash: &str) {
    if !on() {
        return;
    }
    // SAFETY: the caller's promise.
    unsafe { titlecalls::install(base) };
    let plan = plan();
    if plan.detached {
        let installed = title_image().and_then(|image| {
            if image.base != base {
                return Err("unmatched drive image".into());
            }
            // SAFETY: install is only called before any title thread runs.
            unsafe { camera::install(&image, hash) }
        });
        if let Err(why) = installed {
            tracing::error!(%why, "drive camera unavailable");
            request_exit(&plan, &format!("STOP: {why}"));
            return;
        }
    }
    tracing::info!(
        "drive bench (JAXE_DRIVE_BENCH=1): laps {}, {}, up {} m, settle {} s, taps during the fly {}, boot limit {} s, folder {}, done file {}",
        plan.laps,
        plan.step.map_or_else(
            || format!("{} m/s", plan.speed),
            |s| format!("{s} m a frame")
        ),
        plan.up,
        plan.settle_s,
        if plan.taps { "on" } else { "off" },
        plan.boot.as_secs(),
        plan.dir
            .as_ref()
            .map_or_else(|| "none".to_string(), |d| d.display().to_string()),
        plan.exit_file
            .as_ref()
            .map_or_else(|| "none".to_string(), |d| d.display().to_string()),
    );
    if plan.god && !plan.detached {
        tracing::info!(
            "drive bench: JAXE_DRIVE_GOD=1: death guard on: a death or respawn seen (a game move over {DEATH_DRIFT} m, or the player off the warp at the fly's start) refuses or ends the fly at once, so a polluted flight ends in seconds; the player's damage itself is NOT yet blocked (health and proof fields not located in this exe)"
        );
    }
    let _ = std::thread::Builder::new()
        .name("jaxe-drive-bench".into())
        .spawn(move || {
            jaxe_tracy::thread_name("drive bench");
            let log = TpLog {
                dir: plan.dir.clone(),
            };
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drive(&plan, &log)))
                    .unwrap_or_else(|_| Err("STOP: the driver panicked (ours)".to_string()));
            let why = match outcome {
                Ok(done) => done,
                Err(stop) => stop,
            };
            log.say(&why);
            log.say("hook finished");
            request_exit(&plan, &why);
        });
}

/// Writes the done file (`JAXE_DRIVE_DONE`), if set, with the reason.
fn request_exit(plan: &Plan, why: &str) {
    match &plan.exit_file {
        Some(f) => match std::fs::write(f, why) {
            Ok(()) => {
                tracing::info!(file = %f.display(), "drive bench: the done file is written ({why})")
            }
            Err(e) => {
                tracing::warn!(file = %f.display(), "drive bench: the done file cannot be written: {e}")
            }
        },
        None => tracing::info!("drive bench: {why}; the game goes on (close it yourself)"),
    }
    if plan.exit_file.is_some() && var("JAXE_DRIVE_AUTO_EXIT").as_deref() == Some("1") {
        crate::modules::lifecycle::closed_by_user();
    }
}

// ---- keys (the pad the title sees) ----

#[derive(Clone, Copy, Debug, PartialEq)]
enum Key {
    /// The pad's A (Enter in the old keys file).
    Enter,
    /// Left stick forward.
    W,
    /// Left stick back.
    S,
}

/// Whether any press is held or pending (looked at before the lock, every poll).
static HOLDING: AtomicBool = AtomicBool::new(false);
/// Presses: from, until, key.
static HELD: Mutex<Vec<(Instant, Instant, Key)>> = Mutex::new(Vec::new());

fn press(key: Key, hold: Duration) {
    let now = Instant::now();
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    held.push((now, now + hold, key));
    HOLDING.store(true, Ordering::Release);
}

/// The input poll's hook: the driver's presses on top of the pad the title
/// gets (`a` the pad's A bit), whatever window has the focus. Off: one load.
pub(crate) fn pad_hold(buttons: &mut u32, left_y: &mut f32, a: u32) {
    if !HOLDING.load(Ordering::Relaxed) {
        return;
    }
    let now = Instant::now();
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    held.retain(|&(_, until, _)| now < until);
    if held.is_empty() {
        HOLDING.store(false, Ordering::Release);
        return;
    }
    let (mut enter, mut y) = (false, 0.0f32);
    for &(_, _, key) in held.iter().filter(|h| h.0 <= now) {
        match key {
            Key::Enter => enter = true,
            Key::W => y += 1.0,
            Key::S => y -= 1.0,
        }
    }
    if enter {
        *buttons |= a;
    }
    if y != 0.0 {
        *left_y = y.clamp(-1.0, 1.0);
    }
}

// ---- tp-log.txt ----

/// `tp-log.txt` (times of day in UTC), each line also logged.
struct TpLog {
    dir: Option<PathBuf>,
}

impl TpLog {
    fn say(&self, text: &str) {
        tracing::info!("drive bench: {text}");
        let Some(dir) = &self.dir else { return };
        let secs = unix_now() as u64 % 86_400;
        let line = format!(
            "{:02}:{:02}:{:02} {text}\r\n",
            secs / 3600,
            secs / 60 % 60,
            secs % 60
        );
        let _ = std::fs::create_dir_all(dir);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("tp-log.txt"))
        {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

// ---- the driver ----

fn sleep(d: Duration) {
    std::thread::sleep(d);
}

/// Menus: Enter every 4 s once the shader queue is drained, until sustained
/// gameplay (>= 1500 draws a frame, every 1 s sample >= 1000) over 5 s.
/// A loading transition briefly exceeds 500 draws/frame, then the
/// profile modal draws about 425. Require sustained gameplay before
/// moving the player, or the save can restore its position mid-warp.
fn wait_world(plan: &Plan, log: &TpLog) -> Result<(), String> {
    let started = Instant::now();
    let mut window: VecDeque<(Instant, u64, u64)> = VecDeque::new();
    let mut last_enter: Option<Instant> = None;
    loop {
        sleep(Duration::from_secs(1));
        let now = Instant::now();
        window.push_back((now, jaxe_gpu::draws_so_far(), jaxe_gpu::frame::current()));
        while window.len() > 2
            && window
                .get(1)
                .is_some_and(|w| now.duration_since(w.0) >= Duration::from_secs(5))
        {
            window.pop_front();
        }
        if let (Some(&(t0, d0, f0)), Some(&(_, d1, f1))) = (window.front(), window.back())
            && now.duration_since(t0) >= Duration::from_millis(4500)
            && f1 > f0
        {
            let per_frame = (d1 - d0) as f64 / (f1 - f0) as f64;
            if per_frame >= 1500.0
                && window.iter().zip(window.iter().skip(1)).all(|(a, b)| {
                    b.2 > a.2 && b.1.saturating_sub(a.1) >= 1000 * (b.2 - a.2)
                })
                && jaxe_gpu::pipeline::ready_for_benchmark()
            {
                log.say(&format!(
                    "the world is reached: {per_frame:.0} draws a frame over {:.1} s, {:.0} s after the start",
                    now.duration_since(t0).as_secs_f64(),
                    started.elapsed().as_secs_f64()
                ));
                return Ok(());
            }
        }
        if started.elapsed() >= plan.boot {
            return Err(format!(
                "STOP: the world was not reached in {} s",
                plan.boot.as_secs()
            ));
        }
        if jaxe_gpu::pipeline::ready_for_benchmark()
            && last_enter.is_none_or(|l| l.elapsed() >= Duration::from_secs(4))
        {
            if last_enter.is_none() {
                log.say("shader queue drained and menu hold released, first Enter");
            }
            press(Key::Enter, Duration::from_millis(200));
            last_enter = Some(Instant::now());
        }
    }
}

// Absolute, user-recorded coordinates. Require distinct, in-world street
// waypoints. The existing camera and movement validator runs on every route.
pub(crate) fn street_points(text: &str) -> Option<Vec<[f32; 3]>> {
    if text.len() > 64 * 1024 {
        return None;
    }
    let mut points = Vec::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let mut it = line.split_ascii_whitespace();
        let p: [f32; 3] = [
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
        ];
        if it.next().is_some()
            || !p.iter().all(|n| n.is_finite())
            || !in_world(p)
            || points.last().is_some_and(|&a| distance(a, p) < 0.1)
        {
            return None;
        }
        points.push(p);
    }
    ((3..=512).contains(&points.len())).then_some(points)
}

#[test]
fn street_route_rejects_repeated_and_invalid_positions() {
    let valid = ROUTE[..3]
        .iter()
        .map(|p| format!("{} {} {}", p[0], p[1], p[2]))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(street_points(&valid).unwrap(), ROUTE[..3]);
    assert!(street_points(&format!("{valid}\nNaN 1 1")).is_none());
    assert!(street_points("0 1 2\n0 1 2\n1 2 3").is_none());
}

pub(crate) fn queued_route(text: &str) -> Option<Vec<[f32; 3]>> {
    match text.trim() {
        "loop-forward" => Some(ROUTE.to_vec()),
        "loop-reverse" => {
            let mut points = ROUTE.to_vec();
            points[1..].reverse();
            Some(points)
        }
        route if route.starts_with("street\n") => street_points(&route[7..]),
        _ => Some(scene(text)?.to_vec()),
    }
}

fn drive(plan: &Plan, log: &TpLog) -> Result<String, String> {
    log.say("waiting for shaders before menu input, then for the world");
    wait_world(plan, log)?;
    let custom = var("JAXE_REPLAY_SCENE").as_deref() == Some("1");
    let street = var("JAXE_STREET_ROUTE");
    let points = if let Some(path) = street.as_ref() {
        let path = Path::new(path);
        if !path.is_file() || path.metadata().map_err(|e| e.to_string())?.len() > 65536 {
            return Err("invalid street route file".into());
        }
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        street_points(&text).ok_or("invalid street waypoints")?
    } else if custom {
        let path = PathBuf::from(var("JAXE_HISTORY_DIR").ok_or("no history folder")?)
            .join("next-route.txt");
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let points = queued_route(&text).ok_or("invalid bookmarked scene or route")?;
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
        points
    } else {
        ROUTE.to_vec()
    };
    let mut route = Route::new(&points, true).ok_or("STOP: the route has no length")?;
    if let Some(path) = var("JAXE_CHECKPOINTS") {
        if !plan.detached || std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > 65536 {
            return Err("checkpoints require a detached camera and a small text file".into());
        }
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        route.stops = checkpoints(&text, &route).ok_or("invalid checkpoint list")?;
    }
    if let Some(value) = var("JAXE_DRIVE_SETTLED") {
        let seconds = value
            .parse::<u64>()
            .ok()
            .filter(|s| (6..=180).contains(s))
            .ok_or("expected 6..180 settled seconds")?;
        let along = route.length - 0.01;
        if !plan.detached || along <= 0.0 || route.stops.last().is_some_and(|p| p.along >= along) {
            return Err("settled sampling needs a free final camera stop".into());
        }
        route.stops.push(Checkpoint {
            along,
            yaw: route.at(along).1,
            pitch: -8.0,
            settled: true,
            hold: Duration::from_secs(seconds),
        });
    }
    let pts = points.iter().map(|p| xyz(*p)).collect::<Vec<_>>().join(" ");
    let pace = plan
        .step
        .map_or_else(|| format!("speed={}", plan.speed), |s| format!("step={s}"));
    let fly_args = format!("{pts} {pace} up={} laps={} loop", plan.up, plan.laps);
    let h0 = (-(points[1][0] - points[0][0]))
        .atan2(points[1][1] - points[0][1])
        .to_degrees();
    log.say("hook started (drive bench)");
    log.say(&format!(
        "route: {} points, {:.1} m a lap, {} laps, {pace}, up {} m",
        points.len(),
        route.length,
        plan.laps,
        plan.up
    ));
    titlecalls::ready().map_err(|why| format!("STOP: frame boundary not installed ({why})"))?;
    // Protect the player as soon as the save has supplied a valid character.
    // Use the existing startup wait, even when camera settle is zero.
    let wait = Instant::now() + Duration::from_secs(8);
    let mut police = None;
    while plan.detached && police.is_none() {
        match look().and_then(|seen| law::Guard::begin(&seen)) {
            Ok(guard) => police = Some(guard),
            Err(_) if Instant::now() < wait => sleep(Duration::from_millis(100)),
            Err(why) => return Err(format!("STOP: drive police cleanup unavailable: {why}")),
        }
    }
    sleep(wait.saturating_duration_since(Instant::now()));
    let (line, n) = titlecalls::status();
    log.say(&format!("calls -> {line}"));
    if n == 0 {
        sleep(Duration::from_secs(3));
        let (line, n) = titlecalls::status();
        log.say(&format!("calls -> {line}"));
        if n == 0 {
            return Err("STOP: boundary does not run in gameplay".into());
        }
    }
    if !plan.detached {
        press(Key::W, Duration::from_secs(3));
        sleep(Duration::from_secs(5));
    }
    let seen = look().map_err(|why| format!("STOP: player structure not readable: {why}"))?;
    log.say(&format!("player -> {}", seen.summary()));
    let (player, _) = seen
        .checked()
        .map_err(|why| format!("STOP: player structure not plausible: {why}"))?;
    if let Some(guard) = &police {
        log.say(&format!(
            "drive police cleanup before camera {}",
            guard.check(player)?
        ));
    }
    match clock(12, 0) {
        Ok(line) | Err(line) => log.say(&format!("clock 12 0 freeze -> {line}")),
    }
    let mut flight = if plan.detached {
        log.say("detached camera v2, route heading, pitch -8 deg, vertical FOV 60 deg, depth of field off, player left in place");
        Some(camera::Flight::begin(&route, plan.up)?)
    } else {
        None
    };
    let start = [points[0][0], points[0][1], points[0][2] + WARP_UP];
    if !plan.detached {
        let line = warp(start, h0).map_err(|why| format!("STOP: warp failed ({why})"))?;
        log.say(&format!("warp {} 111 h={h0:.1} -> {line}", xyz(start)));
    }
    log.say(&format!("settling at the start for {} s", plan.settle_s));
    if plan.detached {
        sleep(Duration::from_secs(plan.settle_s));
    } else {
        for i in 1..=settle_ticks(plan.settle_s) {
            sleep(Duration::from_secs(5));
            press(if i % 2 == 1 { Key::W } else { Key::S }, Duration::from_millis(120));
        }
    }
    let fly_plan = FlyPlan {
        detached: plan.detached,
        speed: plan.speed,
        step: plan.step,
        up: plan.up,
        laps: plan.laps,
        guard: plan.god,
    };
    jaxe_gpu::dlssfg::watch_drive();
    if plan.detached {
        // A single matching pose can be presented just before loading
        // takes over. Keep the route at its origin through that transition.
        let began = Instant::now();
        let first = wait_for_detached_view(plan.boot.min(Duration::from_secs(120)))?;
        log.say(&format!(
            "detached camera ready recorded={} presented={} after {} ms",
            first.recorded, first.presented, began.elapsed().as_millis()
        ));
    }
    let route_hash = if !route.stops.is_empty() {
        blake3::hash(format!("camera-stops-v1|{pts}|{}|{:?}", plan.up, route.stops).as_bytes())
    } else if plan.detached {
        blake3::hash(format!("camera-v2|{pts}|{}", plan.up).as_bytes())
    } else {
        blake3::hash(pts.as_bytes())
    };
    log.say(&format!("viewport check required route_blake3={route_hash}"));
    #[cfg(feature = "diagnostics")]
    if jaxe_gpu::mip_trace::requested() {
        if plan.dir.is_none() {
            return Err("STOP: mip trace requires a drive folder".into());
        }
        jaxe_gpu::mip_trace::arm()
            .map_err(|e| format!("STOP: mip tracer allocation failed {e}"))?;
    }
    let (shared, reporter) =
        match fly_start(&route, fly_plan, start, plan.dir.clone(), log.dir.clone()) {
            Ok(started) => {
                log.say(&format!("fly {fly_args} -> {}", started.0.started));
                started
            }
            Err(why) => {
                log.say(&format!("fly {fly_args} -> ERROR {why}"));
                return Err("STOP: fly refused".into());
            }
        };
    let per_lap = match plan.step {
        Some(s) => route.length / f64::from(s) / 30.0,
        None => route.length / f64::from(plan.speed),
    };
    let per_lap = per_lap
        + route
            .stops
            .iter()
            .map(|p| p.hold.as_secs_f64() + if p.settled { 120.0 } else { 5.0 })
            .sum::<f64>();
    let allow = (per_lap * f64::from(plan.laps) * 1.5 + 300.0).max(900.0);
    let mut deadline = Instant::now() + Duration::from_secs_f64(allow);
    log.say(&format!(
        "fly allowed {allow:.0} s (per lap {per_lap:.1} s, laps {})",
        plan.laps
    ));
    let (mut last_tap, mut last_note, mut stops, mut tap) =
        (Instant::now(), Instant::now(), 0u32, 0u32);
    while shared.state.load(Ordering::Acquire) == FLY_RUNNING {
        sleep(Duration::from_millis(250));
        if last_note.elapsed() >= Duration::from_secs(30) {
            let r = shared.report(None);
            let first = r.lines().next().unwrap_or("");
            let drift = r.lines().find(|l| l.starts_with("drift")).unwrap_or("");
            log.say(&format!(
                "fly progress: {first} | {drift} | {}",
                shared.deaths_line()
            ));
            last_note = Instant::now();
        }
        if plan.taps && last_tap.elapsed() >= Duration::from_secs(5) {
            tap += 1;
            press(
                if tap % 2 == 1 { Key::W } else { Key::S },
                Duration::from_millis(120),
            );
            last_tap = Instant::now();
        }
        if Instant::now() > deadline {
            if stops >= 2 {
                log.say("STOP: the fly does not end");
                break;
            }
            log.say("fly took too long: stopping it");
            stops += 1;
            fly_stop(&shared);
            deadline = Instant::now() + Duration::from_secs(30);
        }
    }
    if shared.state.load(Ordering::Acquire) == FLY_RUNNING {
        fly_stop(&shared);
    }
    let report = reporter.join();
    #[cfg(feature = "diagnostics")]
    let trace_result = plan
        .dir
        .as_deref()
        .map(jaxe_gpu::mip_trace::finish)
        .transpose();
    if let Some(guard) = police {
        log.say(&format!(
            "drive police cleanup ended {}",
            guard.check(player)?
        ));
    }
    if let Some(guard) = &mut flight {
        guard.release()?;
    }
    report.map_err(|_| "STOP: drive reporter failed")?;
    #[cfg(feature = "diagnostics")]
    trace_result.map_err(|e| format!("STOP: mip trace write failed {e}"))?;
    log.say(&format!(
        "fly ended: {}",
        shared.report(None).lines().next().unwrap_or("")
    ));
    log.say(&format!("fly {}", shared.deaths_line()));
    match look() {
        Ok(l) => log.say(&format!("player -> {}", l.summary())),
        Err(why) => log.say(&format!("player -> ERROR {why}")),
    }
    if shared.state.load(Ordering::Acquire) != FLY_FINISHED
        || !shared.view_valid.load(Ordering::Acquire)
    {
        return Err("STOP: flight or rendered viewport check failed".to_string());
    }
    if shared.deaths.load(Ordering::Relaxed) == 0 {
        crate::settings::activity::result(
            shared.frames.load(Ordering::Relaxed).saturating_sub(1),
            shared.elapsed.get().copied().unwrap_or_default().as_secs_f64(),
            route.length * f64::from(plan.laps),
            custom || street.is_some(),
        );
    }
    Ok("drive benchmark done".into())
}

// ---- memory ----

fn query(at: usize) -> Option<MEMORY_BASIC_INFORMATION> {
    // SAFETY: plain data the call fills in; it reads the address space's
    // bookkeeping, not the memory at `at`.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    let n = unsafe {
        VirtualQuery(
            at as *const c_void,
            &mut info,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    (n != 0).then_some(info)
}

/// Whether the `len` bytes at `at` are committed, allowed by `mask`, not guarded, in one region.
fn region_allows(at: usize, len: usize, mask: u32) -> bool {
    let Some(end) = at.checked_add(len) else {
        return false;
    };
    let Some(info) = query(at) else { return false };
    info.State == MEM_COMMIT
        && info.Protect & (PAGE_GUARD | PAGE_NOACCESS) == 0
        && info.Protect & mask != 0
        && end <= (info.BaseAddress as usize).saturating_add(info.RegionSize)
}

fn readable_len(at: usize, len: usize) -> bool {
    region_allows(at, len, READABLE)
}

fn writable_len(at: usize, len: usize) -> bool {
    region_allows(at, len, WRITABLE)
}

/// Fills `into` from our own memory at `at`; false where any of it cannot be read.
fn read_into(at: usize, into: &mut [u8]) -> bool {
    let mut read = 0usize;
    // SAFETY: the kernel copies at most `into.len()` bytes into `into`, and
    // fails where there is nothing to read instead of faulting.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            at as *const c_void,
            into.as_mut_ptr().cast(),
            into.len(),
            &mut read,
        )
    };
    ok != 0 && read == into.len()
}

pub(crate) fn read_array<const N: usize>(at: usize) -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    read_into(at, &mut bytes).then_some(bytes)
}

fn read_u64(at: usize) -> Option<u64> {
    if !readable_len(at, 8) {
        return None;
    }
    read_array::<8>(at).map(u64::from_le_bytes)
}

/// Writes `bytes` at `at` in one call: only for addresses found [`writable_len`] just before.
fn write_bytes(at: usize, bytes: &[u8]) -> bool {
    let mut wrote = 0usize;
    // SAFETY: the kernel copies `bytes.len()` bytes from `bytes` into a page of
    // the title's found committed and writable just before, and fails where it cannot.
    let ok = unsafe {
        WriteProcessMemory(
            GetCurrentProcess(),
            at as *const c_void,
            bytes.as_ptr().cast(),
            bytes.len(),
            &mut wrote,
        )
    };
    ok != 0 && wrote == bytes.len()
}

// ---- the title's image and the player ----

struct Image {
    base: usize,
    size: usize,
}

impl Image {
    /// Where the Ghidra address `ghidra` is in the image as mapped, if its `len` bytes lie inside it.
    fn at(&self, ghidra: u64, len: usize) -> Option<usize> {
        let off = usize::try_from(ghidra.checked_sub(GHIDRA_BASE)?).ok()?;
        if off.checked_add(len)? > self.size {
            return None;
        }
        self.base.checked_add(off)
    }
}

fn title_image() -> Result<Image, String> {
    let base = crate::runtime::main_image()
        .ok_or_else(|| "the title's main image is not mapped yet".to_string())?;
    let lfanew = base
        .checked_add(0x3c)
        .and_then(read_array::<4>)
        .map(|b| u32::from_le_bytes(b) as usize)
        .filter(|&l| l <= 0x1000)
        .ok_or_else(|| format!("the image at 0x{base:x} has no PE headers that can be read"))?;
    let nt = base + lfanew;
    if read_array::<4>(nt).map(u32::from_le_bytes) != Some(0x4550) {
        return Err(format!("the image at 0x{base:x} has no PE signature"));
    }
    let size = read_array::<4>(nt + 0x50)
        .map(|b| u32::from_le_bytes(b) as usize)
        .ok_or_else(|| format!("the image at 0x{base:x}: SizeOfImage cannot be read"))?;
    Ok(Image { base, size })
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Transform {
    right: [f32; 3],
    forward: [f32; 3],
    up: [f32; 3],
    local: [f32; 3],
    cell: [i16; 2],
}

fn floats(bytes: &[u8]) -> Option<[f32; 3]> {
    let word = |i: usize| {
        bytes
            .get(i..i + 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(f32::from_le_bytes)
    };
    Some([word(0)?, word(4)?, word(8)?])
}

/// Decodes the entity's bytes from +0x40 (`raw` starts there).
fn decode(raw: &[u8]) -> Option<Transform> {
    let (local, cell) = unpack(raw.get(0x30..0x40)?)?;
    Some(Transform {
        right: floats(raw.get(0x00..0x0c)?)?,
        forward: floats(raw.get(0x10..0x1c)?)?,
        up: floats(raw.get(0x20..0x2c)?)?,
        local,
        cell,
    })
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Each vector of unit length and each pair at right angles (within [`BASIS_TOLERANCE`]).
fn basis_plausible(t: &Transform) -> bool {
    let unit = |v: [f32; 3]| (dot(v, v).sqrt() - 1.0).abs() <= BASIS_TOLERANCE;
    unit(t.right)
        && unit(t.forward)
        && unit(t.up)
        && [
            dot(t.right, t.forward),
            dot(t.right, t.up),
            dot(t.forward, t.up),
        ]
        .iter()
        .all(|d| d.abs() <= BASIS_TOLERANCE)
}

fn unpack(bytes: &[u8]) -> Option<([f32; 3], [i16; 2])> {
    let local = floats(bytes.get(..12)?)?;
    let half = |o: usize| {
        bytes
            .get(o..o + 2)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map(i16::from_le_bytes)
    };
    Some((local, [half(12)?, half(14)?]))
}

fn world(local: [f32; 3], cell: [i16; 2]) -> [f32; 3] {
    let w = |l: f32, c: i16| (f64::from(l) + CELL * f64::from(c)) as f32;
    [w(local[0], cell[0]), w(local[1], cell[1]), local[2]]
}

/// The packed bytes of a world position, as the title packs: cell =
/// trunc(world / 32), local = world - 32 * cell for x and y, z as it is.
fn pack(world: [f32; 3]) -> Option<[u8; POS_LEN]> {
    let split = |w: f32| -> Option<(f32, i16)> {
        let cell = (f64::from(w) / CELL).trunc();
        if !cell.is_finite() || cell < f64::from(i16::MIN) || cell > f64::from(i16::MAX) {
            return None;
        }
        let cell = cell as i16;
        Some(((f64::from(w) - CELL * f64::from(cell)) as f32, cell))
    };
    let (lx, cx) = split(world[0])?;
    let (ly, cy) = split(world[1])?;
    let mut bytes = [0u8; POS_LEN];
    for (part, v) in bytes.chunks_exact_mut(4).zip([lx, ly, world[2]]) {
        part.copy_from_slice(&v.to_le_bytes());
    }
    for (part, c) in bytes.get_mut(12..)?.chunks_exact_mut(2).zip([cx, cy]) {
        part.copy_from_slice(&c.to_le_bytes());
    }
    Some(bytes)
}

/// Shared by the radio listener and vehicle. Positions cross 32 m cells.
pub(crate) fn entity_position(bytes: &[u8]) -> Option<[f32; 3]> {
    let (local, cell) = unpack(bytes)?;
    let pos = world(local, cell);
    (cells_ok(cell) && in_world(pos)).then_some(pos)
}

fn in_world(v: [f32; 3]) -> bool {
    v.iter().all(|c| c.is_finite())
        && v[0].abs() <= XY_MOST
        && v[1].abs() <= XY_MOST
        && v[2].abs() <= Z_MOST
}

fn cells_ok(cell: [i16; 2]) -> bool {
    cell.iter()
        .all(|&c| (CELL * f64::from(c)).abs() <= f64::from(XY_MOST) + CELL)
}

fn across(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    (dx * dx + dy * dy).sqrt()
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(p, q)| (q - p) * (q - p))
        .sum::<f32>()
        .sqrt()
}

fn xyz(v: [f32; 3]) -> String {
    format!("{} {} {}", v[0], v[1], v[2])
}

fn opt_xyz(v: Option<[f32; 3]>) -> String {
    v.map_or_else(|| "? ? ?".to_string(), xyz)
}

/// The rows right, forward, up of a pure yaw of `degrees` about +z: heading 0
/// looks along +y, a positive heading turns to the left.
fn yaw_rows(degrees: f32) -> [[f32; 3]; 3] {
    let (s, c) = degrees.to_radians().sin_cos();
    [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0]]
}

fn heading_of(forward: [f32; 3]) -> f32 {
    (-forward[0]).atan2(forward[1]).to_degrees()
}

/// Why the player pointer cannot be an entity, if it cannot.
fn entity_problem(entity: u64) -> Option<String> {
    if entity == 0 {
        return Some("null (no player now: a menu, a load or a cut scene?)".to_string());
    }
    if entity % 8 != 0 {
        return Some(format!("0x{entity:x} is not aligned to 8"));
    }
    if entity >= USER_END {
        return Some(format!("0x{entity:x} lies above user addresses"));
    }
    let Ok(at) = usize::try_from(entity) else {
        return Some(format!("0x{entity:x} is no address here"));
    };
    match at.checked_add(BASIS_AT) {
        Some(from) if readable_len(from, ENTITY_LEN) => None,
        _ => Some(format!(
            "0x{entity:x}: its bytes +0x40..+0x80 are not committed and readable"
        )),
    }
}

fn focus_now(at: usize) -> Option<([f32; 3], [i16; 2])> {
    if !readable_len(at, POS_LEN) {
        return None;
    }
    read_array::<POS_LEN>(at).and_then(|b| unpack(&b))
}

/// The player global, its entity and the focus; reads only.
struct Look {
    image: Image,
    global: usize,
    entity: Option<u64>,
    problem: Option<String>,
    raw: Option<[u8; ENTITY_LEN]>,
    focus_at: usize,
    focus: Option<([f32; 3], [i16; 2])>,
}

fn look() -> Result<Look, String> {
    let image = title_image()?;
    let global = image.at(PLAYER_GLOBAL, 8).ok_or_else(|| {
        format!(
            "the player global 0x{PLAYER_GLOBAL:x} lies outside the image (0x{:x} bytes)",
            image.size
        )
    })?;
    let focus_at = image.at(FOCUS_GLOBAL, POS_LEN).ok_or_else(|| {
        format!(
            "the focus global 0x{FOCUS_GLOBAL:x} lies outside the image (0x{:x} bytes)",
            image.size
        )
    })?;
    let entity = read_u64(global);
    let problem = match entity {
        None => Some("the player global cannot be read".to_string()),
        Some(e) => entity_problem(e),
    };
    let raw = match (entity, &problem) {
        (Some(e), None) => usize::try_from(e)
            .ok()
            .and_then(|e| e.checked_add(BASIS_AT))
            .and_then(read_array::<ENTITY_LEN>),
        _ => None,
    };
    Ok(Look {
        image,
        global,
        entity,
        problem,
        raw,
        focus_at,
        focus: focus_now(focus_at),
    })
}

impl Look {
    fn transform(&self) -> Option<Transform> {
        self.raw.as_ref().and_then(|r| decode(r))
    }

    /// The entity's address and transform, if the pointer is plausible, the
    /// vectors are a plausible basis and the position lies in the world.
    fn checked(&self) -> Result<(usize, Transform), String> {
        if let Some(why) = &self.problem {
            return Err(format!("the player pointer is not plausible: {why}"));
        }
        let entity = self
            .entity
            .and_then(|e| usize::try_from(e).ok())
            .ok_or("the player global cannot be read")?;
        let t = self
            .transform()
            .ok_or("the entity's bytes +0x40..+0x80 cannot be read")?;
        if !basis_plausible(&t) {
            return Err("the vectors are not a plausible basis: the structure is not what it is thought to be".into());
        }
        let at = world(t.local, t.cell);
        if !cells_ok(t.cell) || !in_world(at) {
            return Err(format!(
                "the decoded position {} (cell {} {}) is not in the world",
                xyz(at),
                t.cell[0],
                t.cell[1]
            ));
        }
        Ok((entity, t))
    }

    /// One line: the pointer, the basis, the world position, heading, focus.
    fn summary(&self) -> String {
        let t = self.transform();
        format!(
            "image 0x{:x}, player global at 0x{:x} holds {}; basis {}; world {}; heading {}; focus {}",
            self.image.base,
            self.global,
            match (self.entity, &self.problem) {
                (Some(e), None) => format!("0x{e:x} plausible"),
                (_, Some(why)) => format!("not plausible: {why}"),
                (None, None) => "unreadable".to_string(),
            },
            match &t {
                Some(t) if basis_plausible(t) => "plausible",
                Some(_) => "NOT plausible",
                None => "not read",
            },
            opt_xyz(t.map(|t| world(t.local, t.cell))),
            t.map_or_else(
                || "?".to_string(),
                |t| format!("{:.1}", heading_of(t.forward))
            ),
            opt_xyz(self.focus.map(|(l, c)| world(l, c))),
        )
    }
}

/// The matrix the setter takes: rows right, forward, up, then the packed position.
#[repr(C, align(16))]
struct Matrix([u8; 64]);

const _: () = assert!(size_of::<Matrix>() == 64 && align_of::<Matrix>() == 16);

/// The rows as they are (their fourth lanes kept), replaced by a pure yaw,
/// then the packed target.
fn matrix(raw: &[u8; ENTITY_LEN], heading: f32, packed: &[u8; POS_LEN]) -> Matrix {
    let mut m = Matrix([0u8; 64]);
    m.0[..0x30].copy_from_slice(&raw[..0x30]);
    for (row, v) in yaw_rows(heading).iter().enumerate() {
        for (lane, c) in v.iter().enumerate() {
            m.0[row * 0x10 + lane * 4..][..4].copy_from_slice(&c.to_le_bytes());
        }
    }
    m.0[0x30..].copy_from_slice(packed);
    m
}

/// The entity's matrix setter as found.
struct Setter {
    vtable: u64,
    slot_at: usize,
    function: usize,
    known: &'static str,
    /// `Entity_SetMatrix` as mapped: what is called (the title's own callers call it directly).
    expected: usize,
}

fn matrix_setter(image: &Image, entity: usize) -> Result<Setter, String> {
    let expected = image
        .at(ENTITY_SET_MATRIX, 1)
        .ok_or("0x145270110 lies outside the image; nothing called")?;
    let physical = image
        .at(PHYSICAL_SET_MATRIX, 1)
        .ok_or("0x1401a5f20 lies outside the image; nothing called")?;
    let vtable = read_u64(entity).ok_or_else(|| {
        format!("refused: the entity 0x{entity:x}'s vtable cannot be read; nothing called")
    })?;
    if !usize::try_from(vtable).is_ok_and(|v| v >= image.base && v - image.base < image.size) {
        return Err(format!(
            "refused: the entity's vtable 0x{vtable:x} lies outside the title's image; nothing called"
        ));
    }
    let slot_at = vtable as usize + SET_MATRIX_SLOT;
    let function = read_u64(slot_at).ok_or_else(|| {
        format!("refused: the vtable slot at 0x{slot_at:x} cannot be read; nothing called")
    })?;
    let known = if function == expected as u64 {
        "Entity_SetMatrix 0x145270110"
    } else if function == physical as u64 {
        "the physical override 0x1401a5f20"
    } else if image
        .at(PED_SET_MATRIX, 1)
        .is_some_and(|ped| function == ped as u64)
    {
        "the ped override 0x14506e300"
    } else {
        return Err(format!(
            "refused: the vtable slot +0x170 (vtable 0x{vtable:x}) holds 0x{function:x}, none of the known setters; nothing called"
        ));
    };
    Ok(Setter {
        vtable,
        slot_at,
        function: function as usize,
        known,
        expected,
    })
}

/// Writes `hour`:`minute`:00 to the clock at `at` and pauses it; the pause before.
fn pause_clock(
    at: usize,
    pause_at: usize,
    hour: i32,
    minute: i32,
) -> Result<Option<[u8; 1]>, String> {
    let mut hms = [0u8; 12];
    hms[..4].copy_from_slice(&hour.to_le_bytes());
    hms[4..8].copy_from_slice(&minute.to_le_bytes());
    let old = read_array::<1>(pause_at);
    let wrote = |to: usize, bytes: &[u8]| writable_len(to, bytes.len()) && write_bytes(to, bytes);
    if !wrote(at, &hms) {
        return Err(format!("the clock at 0x{at:x} cannot be written"));
    }
    if !wrote(pause_at, &[1]) {
        return Err(format!("the pause at 0x{pause_at:x} cannot be written"));
    }
    Ok(old)
}

/// The clock set to `hour`:`minute`:00 and paused, on the main thread.
fn clock(hour: i32, minute: i32) -> Result<String, String> {
    let image = title_image()?;
    let at = image
        .at(CLOCK_GLOBAL, 12)
        .ok_or("the clock lies outside the image")?;
    let pause_at = image
        .at(CLOCK_PAUSE, 1)
        .ok_or("the clock's pause lies outside the image")?;
    let ran = titlecalls::run_on_main("clock", CALL_WAIT, move || {
        pause_clock(at, pause_at, hour, minute)
    })?;
    let old = ran.value?;
    let show = |b: Option<[u8; 12]>| {
        b.map_or_else(
            || "unreadable".to_string(),
            |b| {
                let w = |i: usize| i32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
                format!("{:02}:{:02}:{:02}", w(0), w(4), w(8))
            },
        )
    };
    let now = read_array::<12>(at);
    sleep(Duration::from_secs(1));
    let later = read_array::<12>(at);
    Ok(format!(
        "clock: set and paused; {} at once, {} 1 s after (it {}); the pause was {} (frame {}, {:.0} ms after asking)",
        show(now),
        show(later),
        if now.is_some() && now == later {
            "did not move"
        } else {
            "moved or could not be read"
        },
        old.map_or_else(|| "unreadable".to_string(), |[b]| b.to_string()),
        ran.frame,
        ran.waited.as_secs_f64() * 1000.0,
    ))
}

/// The player put at `target` facing `heading` through the title's setter on
/// its main thread (notify, physics, warp); the result read 2 s after.
fn warp(target: [f32; 3], heading: f32) -> Result<String, String> {
    titlecalls::ready()?;
    let before = look()?;
    let (entity, t) = before.checked()?;
    let from = world(t.local, t.cell);
    if !in_world(target) {
        return Err(format!(
            "{} is not a position in the world; nothing called",
            xyz(target)
        ));
    }
    let packed = pack(target).ok_or("a cell does not fit 16 bits; nothing called")?;
    let setter = matrix_setter(&before.image, entity)?;
    let (global, pointer) = (before.global, entity as u64);
    let (vtable, slot_at, function, base) = (
        setter.vtable,
        setter.slot_at,
        setter.function,
        setter.expected,
    );
    let ran = titlecalls::run_on_main("warp", CALL_WAIT, move || -> Result<(), String> {
        if read_u64(global) != Some(pointer) {
            return Err("the player global points elsewhere now".into());
        }
        if read_u64(entity) != Some(vtable) || read_u64(slot_at) != Some(function as u64) {
            return Err("the entity's vtable or its setter slot changed".into());
        }
        let raw = read_array::<ENTITY_LEN>(entity + BASIS_AT)
            .ok_or("the entity's bytes +0x40..+0x80 cannot be read")?;
        if !decode(&raw).is_some_and(|t| basis_plausible(&t)) {
            return Err("the vectors are no longer a plausible basis".into());
        }
        let m = matrix(&raw, heading, &packed);
        let flag = |bit: u8| u64::from(FLAGS >> bit & 1);
        // SAFETY: `Entity_SetMatrix` of the title (the entity's slot checked
        // just now to hold it or a known override), on the title's main
        // thread at the start of a frame, from where its respawn code makes
        // the same call with (entity, &matrix, 1, 1, 1). The matrix is 64
        // bytes, aligned to 16, and lives over the call.
        let _ = unsafe {
            titlecalls::call5(
                base,
                [
                    pointer,
                    std::ptr::from_ref(&m) as u64,
                    flag(0),
                    flag(1),
                    flag(2),
                ],
            )
        };
        Ok(())
    })?;
    ran.value
        .map_err(|why| format!("on the main thread, before the call: {why}; nothing called"))?;
    sleep(Duration::from_millis(2000));
    let after = look()
        .ok()
        .and_then(|l| (l.entity == Some(pointer)).then(|| l.transform()).flatten())
        .map(|t| world(t.local, t.cell));
    let word = match after {
        None => "unknown",
        Some(w) if across(w, target) <= KEPT => "kept",
        Some(w) if across(w, from) <= KEPT => "snapped",
        Some(_) => "elsewhere",
    };
    let line = format!(
        "warp: {word} 2 s after; {} -> {}, now {}; {} at 0x{base:x} called on the main thread (frame {}, {:.0} ms after asking)",
        xyz(from),
        xyz(target),
        opt_xyz(after),
        setter.known,
        ran.frame,
        ran.waited.as_secs_f64() * 1000.0,
    );
    if word == "kept" { Ok(line) } else { Err(line) }
}

// ---- the fly ----

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// `yyyy-mm-ddThh:mm:ss.fffZ` of a unix time.
fn iso_utc(unix: f64) -> String {
    let ms = (unix * 1000.0).round() as i64;
    let (days, rest) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    // Days to a civil date (proleptic Gregorian).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000
    )
}

/// A polyline, with the distance along it at each point.
#[derive(Clone)]
struct Route {
    stops: Vec<Checkpoint>,
    points: Vec<[f32; 3]>,
    along: Vec<f64>,
    length: f64,
}

#[derive(Debug, Clone, Copy)]
struct Checkpoint {
    along: f64,
    yaw: f32,
    pitch: f32,
    settled: bool,
    hold: Duration,
}

fn checkpoints(text: &str, route: &Route) -> Option<Vec<Checkpoint>> {
    let mut stops = Vec::<Checkpoint>::new();
    for row in text
        .lines()
        .map(|s| s.split('#').next().unwrap().trim())
        .filter(|s| !s.is_empty())
    {
        let mut words = row.split_ascii_whitespace();
        let point: usize = words.next()?.parse().ok()?;
        let yaw: f32 = words.next()?.parse().ok()?;
        let pitch: f32 = words.next()?.parse().ok()?;
        let ms: u64 = words.next()?.parse().ok()?;
        let along = *route.along.get(point.checked_sub(1)?)?;
        if words.next().is_some()
            || !(-360.0..=360.0).contains(&yaw)
            || !(-89.0..=89.0).contains(&pitch)
            || !(100..=600_000).contains(&ms)
            || along >= route.length
            || stops.last().is_some_and(|p| p.along >= along)
        {
            return None;
        }
        stops.push(Checkpoint {
            along,
            yaw,
            pitch,
            settled: false,
            hold: Duration::from_millis(ms),
        });
    }
    (!stops.is_empty()).then_some(stops)
}

#[test]
fn checkpoints_have_ordered_stops_and_independent_angles() {
    let route = Route::new(&ROUTE, true).unwrap();
    let stops = checkpoints("1 90 -10 500\n3 -180 15 1000", &route).unwrap();
    assert_eq!(stops[1].along, route.along[2]);
    assert_eq!(stops[0].hold, Duration::from_millis(500));
    for bad in [
        "0 1 1 500",
        "1 NaN 0 500",
        "1 0 90 500",
        "2 0 1 500\n1 1 1 500",
    ] {
        assert!(checkpoints(bad, &route).is_none());
    }
}

impl Route {
    fn new(points: &[[f32; 3]], closed: bool) -> Option<Route> {
        let mut points = points.to_vec();
        if closed && points.len() >= 2 && points.first() != points.last() {
            points.push(points[0]);
        }
        if points.len() < 2 {
            return None;
        }
        let mut along = vec![0.0f64];
        for w in points.windows(2) {
            let d: f64 = (0..3)
                .map(|i| (f64::from(w[1][i]) - f64::from(w[0][i])).powi(2))
                .sum::<f64>()
                .sqrt();
            along.push(along.last().copied().unwrap_or(0.0) + d);
        }
        let length = along.last().copied()?;
        (length > 0.0).then_some(Route {
            stops: Vec::new(),
            points,
            along,
            length,
        })
    }

    /// The point `d` m along and its segment's heading in degrees.
    fn at(&self, d: f64) -> ([f32; 3], f32) {
        let d = d.clamp(0.0, self.length);
        let last = self.points.len() - 2;
        let mut i = self
            .along
            .partition_point(|&a| a <= d)
            .saturating_sub(1)
            .min(last);
        while i < last && self.along[i + 1] <= self.along[i] {
            i += 1;
        }
        let (a, b) = (self.points[i], self.points[i + 1]);
        let len = self.along[i + 1] - self.along[i];
        let t = if len > 0.0 {
            ((d - self.along[i]) / len).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let p =
            [0, 1, 2].map(|k| (f64::from(a[k]) + (f64::from(b[k]) - f64::from(a[k])) * t) as f32);
        (p, self.heading(i))
    }

    fn heading(&self, i: usize) -> f32 {
        let of = |j: usize| -> Option<f32> {
            let (a, b) = (self.points.get(j)?, self.points.get(j + 1)?);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            (dx.hypot(dy) > 0.01).then(|| (-dx).atan2(dy).to_degrees())
        };
        (i..self.points.len())
            .chain((0..i).rev())
            .find_map(of)
            .unwrap_or(0.0)
    }
}

struct FlyPlan {
    detached: bool,
    speed: f32,
    step: Option<f32>,
    up: f32,
    laps: u32,
    /// `JAXE_DRIVE_GOD=1`: a death or respawn ends the fly at once (and stops it starting).
    guard: bool,
}

/// An event of the fly: a lap's start or the end (with its word), the line, its unix time.
struct Event {
    line: String,
    lap: Option<u32>,
    end: Option<&'static str>,
    unix: f64,
}

/// What the fly's per-frame routine (main thread) and its reporter share.
struct FlyShared {
    detached: bool,
    view_valid: AtomicBool,
    plan: String,
    started: String,
    length: f64,
    laps: u32,
    stop: AtomicBool,
    state: AtomicU8,
    frames: AtomicU64,
    elapsed: std::sync::OnceLock<Duration>,
    travelled: AtomicU64,
    lap: AtomicU32,
    at: [AtomicU32; 3],
    drift: AtomicU32,
    drift_most: AtomicU32,
    gap_most_us: AtomicU64,
    /// Deaths or respawns seen (must be 0): a game move over [`DEATH_DRIFT`],
    /// or the player not where the warp put it when the fly starts.
    deaths: AtomicU32,
    events: Mutex<Vec<Event>>,
}

impl FlyShared {
    fn event(&self, line: String, lap: Option<u32>, unix: f64) {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Event {
                line,
                lap,
                end: None,
                unix,
            });
    }

    /// Ends the fly with `state` and a last line, once.
    fn end(&self, state: u8, line: String) {
        let mut events = self.events.lock().unwrap_or_else(|e| e.into_inner());
        if self.state.load(Ordering::Acquire) == FLY_RUNNING {
            let word = match state {
                FLY_FINISHED => "finished",
                FLY_STOPPED => "stopped",
                _ => "failed",
            };
            events.push(Event {
                line,
                lap: None,
                end: Some(word),
                unix: unix_now(),
            });
            self.state.store(state, Ordering::Release);
        }
    }

    /// One death or respawn seen: counted and told (tp-log.txt and the log) with its time and place on the route.
    fn death(&self, what: String) {
        let n = self.deaths.fetch_add(1, Ordering::Relaxed) + 1;
        if n > 20 {
            return; // counted; the first 20 are told
        }
        let travelled = f64::from_bits(self.travelled.load(Ordering::Relaxed));
        let unix = unix_now();
        self.event(
            format!(
                "DEATH/RESPAWN {n} seen: {what}; lap {}, {travelled:.1} m along, unix={unix:.3} utc={}",
                self.lap.load(Ordering::Relaxed),
                iso_utc(unix)
            ),
            None,
            unix,
        );
    }

    fn deaths_line(&self) -> String {
        let n = self.deaths.load(Ordering::Relaxed);
        format!(
            "deaths/respawns seen {n} (must be 0; {}): player displacement over {DEATH_DRIFT} m",
            if n == 0 {
                "clean"
            } else {
                "POLLUTED: this flight's timing is not valid"
            }
        )
    }

    fn at(&self) -> [f32; 3] {
        self.at
            .each_ref()
            .map(|a| f32::from_bits(a.load(Ordering::Relaxed)))
    }

    fn report(&self, focus: Option<(f32, f32, f32)>) -> String {
        let state = match self.state.load(Ordering::Acquire) {
            FLY_RUNNING => "running",
            FLY_FINISHED => "finished",
            FLY_STOPPED => "stopped",
            _ => "failed",
        };
        let travelled = f64::from_bits(self.travelled.load(Ordering::Relaxed));
        let total = self.length * f64::from(self.laps);
        let f32_of = |a: &AtomicU32| f32::from_bits(a.load(Ordering::Relaxed));
        let mut body = format!(
            "fly: {state}, lap {} of {}, {travelled:.1} of {total:.1} m ({:.1} %), {} frames, at {}\n",
            self.lap.load(Ordering::Relaxed),
            self.laps,
            if total > 0.0 {
                travelled / total * 100.0
            } else {
                0.0
            },
            self.frames.load(Ordering::Relaxed),
            xyz(self.at()),
        );
        let _ = writeln!(body, "plan {}", self.plan);
        let _ = writeln!(
            body,
            "drift last {:.2} m, most {:.2} m ({})",
            f32_of(&self.drift),
            f32_of(&self.drift_most),
            if self.detached { "player displacement from start" } else { "player displacement between warps" },
        );
        let _ = writeln!(body, "{}", self.deaths_line());
        match focus {
            Some((last, mean, most)) => {
                let _ = writeln!(
                    body,
                    "focus from the route across the ground: last {last:.1} m, mean {mean:.1} m, most {most:.1} m"
                );
            }
            None => body.push_str("focus not measured\n"),
        }
        let _ = writeln!(
            body,
            "longest time between two frame boundaries {:.1} ms",
            self.gap_most_us.load(Ordering::Relaxed) as f64 / 1000.0
        );
        for e in self.events.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            let _ = writeln!(body, "event {}", e.line);
        }
        body
    }
}

const MAX_VIEW_AGE: Duration = Duration::from_millis(500);

// A loading spinner can retain the previous camera. Require fresh matching
// presents and the same minimum draw density as wait_world in every interval.
// Do not count this readiness window as settle time or part of the lap.
#[derive(Default)]
struct StartView {
    last: Option<(u64, u64, Instant)>,
    baseline: Option<(u64, u64, Instant)>,
    intervals: u8,
}

impl StartView {
    fn observe(
        &mut self,
        view: &jaxe_gpu::dlssfg::DriveCamera,
        now: Instant,
        draws: u64,
        matches: bool,
    ) -> bool {
        if !matches || now.saturating_duration_since(view.when) > MAX_VIEW_AGE {
            *self = Self::default();
            return false;
        }
        if let Some((recorded, presented, when)) = self.last {
            if view.recorded == recorded || view.presented == presented {
                return false;
            }
            if view.presented < presented
                || view.recorded < recorded
                || view.when <= when
                || view.when.duration_since(when) > MAX_VIEW_AGE
            {
                *self = Self::default();
            }
        }
        self.last = Some((view.recorded, view.presented, view.when));
        let sample = (draws, view.presented, view.when);
        let (before, frame, start) = *self.baseline.get_or_insert(sample);
        if view.when.duration_since(start) < Duration::from_millis(250) {
            return false;
        }
        self.baseline = Some(sample);
        if draws.saturating_sub(before) < 1000 * (view.presented - frame) {
            self.intervals = 0;
            return false;
        }
        self.intervals += 1;
        self.intervals >= 4
    }
}

fn wait_for_detached_view(timeout: Duration) -> Result<jaxe_gpu::dlssfg::DriveCamera, String> {
    let start = Instant::now();
    let mut window = StartView::default();
    while start.elapsed() < timeout {
        if let Some(view) = jaxe_gpu::dlssfg::drive_camera() {
            if window.observe(
                &view,
                Instant::now(),
                jaxe_gpu::draws_so_far(),
                camera::matches(&view),
            ) {
                return Ok(view);
            }
        } else {
            window = StartView::default();
        }
        sleep(Duration::from_millis(5));
    }
    Err("STOP: detached camera did not sustain the starting viewport through loading".into())
}

#[test]
fn zero_settle_requires_fresh_matching_views_and_sustained_scene_draws() {
    let mut window = StartView::default();
    let mut view = jaxe_gpu::dlssfg::DriveCamera {
        recorded: 7,
        presented: 8,
        when: Instant::now(),
        position: [1., 2., 3.],
        forward: [1., 0., 0.],
        fov_degrees: 60.,
    };
    let mut draws = 4000;
    assert!(!window.observe(&view, view.when, draws, true));
    assert!(!window.observe(&view, view.when + Duration::from_millis(300), draws, true));
    assert!(!window.observe(&view, view.when + Duration::from_secs(1), draws, true));
    let mut next = |count, matches| {
        view.recorded += 1;
        view.presented += 1;
        view.when += Duration::from_millis(250);
        draws += count;
        window.observe(&view, view.when, draws, matches)
    };
    for _ in 0..4 {
        assert!(!next(4000, true));
    }
    for _ in 0..80 {
        assert!(!next(3, true));
    }
    for _ in 0..3 {
        assert!(!next(7000, true));
    }
    assert!(!next(7000, false));
    for _ in 0..4 {
        assert!(!next(7000, true));
    }
    assert!(next(7000, true));
}

/// Install the route on the main thread. The player setter is legacy-only.
fn fly_start(
    route: &Route,
    plan: FlyPlan,
    warped_to: [f32; 3],
    folder: Option<PathBuf>,
    tplog: Option<PathBuf>,
) -> Result<(Arc<FlyShared>, std::thread::JoinHandle<()>), String> {
    titlecalls::ready()?;
    let route = route.clone();
    let before = look()?;
    let (entity, t) = before.checked()?;
    let setter = if plan.detached {
        None
    } else {
        Some(matrix_setter(&before.image, entity)?)
    };
    let (global, pointer) = (before.global, entity as u64);
    let raw_at = entity + BASIS_AT;
    let pace = plan.step.map_or_else(
        || format!("{} m/s of real time", plan.speed),
        |s| format!("{s} m per frame (fixed step)"),
    );
    let total = route.length * f64::from(plan.laps);
    let mode = if plan.detached { "detached camera" } else { "player warp" };
    let describe = format!(
        "{pace}, {} m up, {} lap(s) of {:.1} m (closed), {mode}, {} waypoints: {}",
        plan.up, plan.laps, route.length, route.points.len() - 1,
        route.points[..route.points.len() - 1].iter().map(|p| xyz(*p)).collect::<Vec<_>>().join(" ; "),
    );
    let started = format!("fly: {mode} from {}, {total:.1} m in all", xyz(route.points[0]));
    let shared = Arc::new(FlyShared {
        detached: plan.detached,
        view_valid: AtomicBool::new(false),
        plan: describe,
        started,
        length: route.length,
        laps: plan.laps,
        stop: AtomicBool::new(false),
        state: AtomicU8::new(FLY_RUNNING),
        frames: AtomicU64::new(0),
        elapsed: std::sync::OnceLock::new(),
        travelled: AtomicU64::new(0f64.to_bits()),
        lap: AtomicU32::new(0),
        at: [0, 1, 2].map(|_| AtomicU32::new(0)),
        drift: AtomicU32::new(0),
        drift_most: AtomicU32::new(0),
        gap_most_us: AtomicU64::new(0),
        deaths: AtomicU32::new(0),
        events: Mutex::new(Vec::new()),
    });
    let from = world(t.local, t.cell);
    let off = across(from, warped_to);
    if !plan.detached && off > DEATH_DRIFT {
        shared.death(format!(
            "before the fly: the player is at {}, {off:.1} m from where the warp put it ({}), so the game moved it during the settle",
            xyz(from),
            xyz(warped_to)
        ));
    }
    if plan.guard && shared.deaths.load(Ordering::Relaxed) > 0 {
        let why = shared
            .events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .last()
            .map_or_else(String::new, |e| e.line.clone());
        return Err(format!(
            "{why}; JAXE_DRIVE_GOD=1 does not start a fly after a death"
        ));
    }
    let s = Arc::clone(&shared);
    let FlyPlan {
        detached,
        speed,
        step,
        up,
        laps,
        guard,
    } = plan;
    let (mut first, mut last, mut lap_now, mut set_last): (
        Option<Instant>,
        Option<Instant>,
        u32,
        Option<[f32; 3]>,
    ) = (None, None, 0, None);
    let mut progress = 0.0f64;
    let mut stop_index = 0usize;
    let mut holding: Option<(Instant, Option<Instant>)> = None;
    let routine = move |frame: u64| -> bool {
        if s.stop.load(Ordering::Acquire) {
            s.end(
                FLY_STOPPED,
                format!("stopped unix={:.3} frame {frame}", unix_now()),
            );
            return false;
        }
        let now = Instant::now();
        let ticks = s.frames.fetch_add(1, Ordering::Relaxed) + 1;
        #[cfg(feature = "diagnostics")]
        if ticks == 1 {
            jaxe_gpu::mip_trace::start(now);
        }
        let start = *first.get_or_insert(now);
        let elapsed = last.map_or(Duration::ZERO, |l| now.duration_since(l));
        if let Some(l) = last {
            let gap = u64::try_from(now.duration_since(l).as_micros()).unwrap_or(u64::MAX);
            s.gap_most_us.fetch_max(gap, Ordering::Relaxed);
        }
        last = Some(now);
        let d = match step {
            Some(m) => f64::from(m) * (ticks - 1) as f64,
            None => f64::from(speed) * now.duration_since(start).as_secs_f64(),
        };
        let d = if route.stops.is_empty() {
            d
        } else {
            if holding.is_none() && ticks > 1 {
                progress +=
                    step.map_or_else(|| f64::from(speed) * elapsed.as_secs_f64(), f64::from);
            }
            let cycle = stop_index / route.stops.len();
            let point = route.stops[stop_index % route.stops.len()];
            let target = cycle as f64 * route.length + point.along;
            if cycle < laps as usize && progress >= target {
                progress = target;
                let (arrived, seen) = holding.get_or_insert((now, None));
                // Start the hold only after a new matching viewport reaches Present.
                if let Some(view) = jaxe_gpu::dlssfg::drive_camera()
                    && view.when >= *arrived
                    && now.saturating_duration_since(view.when) < Duration::from_millis(500)
                    && camera::at_stop(&route, point, up, &view)
                    && (!point.settled
                        || (jaxe_gpu::pipeline::ready_for_benchmark()
                            && jaxe_gpu::texevents::pending_bytes() == Some(0)))
                {
                    if view
                        .when
                        .saturating_duration_since(*seen.get_or_insert(view.when))
                        >= point.hold
                    {
                        let unix = unix_now();
                        if point.settled {
                            let end = unix - now.saturating_duration_since(view.when).as_secs_f64();
                            let start = end - point.hold.as_secs_f64();
                            s.event(
                                format!("settled lap {} start={start:.3} end={end:.3}", cycle + 1),
                                None,
                                unix,
                            );
                        }
                        s.event(
                            format!(
                                "checkpoint {} verified unix={unix:.3} frame {frame}",
                                stop_index + 1
                            ),
                            None,
                            unix,
                        );
                        stop_index += 1;
                        holding = None;
                    }
                } else {
                    *seen = None;
                }
                if holding.is_some_and(|(t, _)| {
                    now.duration_since(t)
                        > point.hold + Duration::from_secs(if point.settled { 120 } else { 5 })
                }) {
                    s.end(
                        FLY_FAILED,
                        format!("checkpoint {} never settled", stop_index + 1),
                    );
                    return false;
                }
            }
            progress
        };
        let done = d >= total;
        let d = d.min(total);
        let lap = if done {
            laps
        } else {
            ((d / route.length).floor() as u32 + 1).min(laps)
        };
        let along = if done {
            route.length
        } else {
            d - f64::from(lap - 1) * route.length
        };
        if lap != lap_now {
            lap_now = lap;
            s.lap.store(lap, Ordering::Relaxed);
            LAP_STARTED.store(true, Ordering::Relaxed);
            let unix = unix_now();
            s.event(
                format!("lap {lap} of {laps} started unix={unix:.3} frame {frame}"),
                Some(lap),
                unix,
            );
        }
        s.travelled.store(d.to_bits(), Ordering::Relaxed);
        if read_u64(global) != Some(pointer) {
            s.end(FLY_FAILED, format!("failed: the player global points elsewhere now (a death, a load, a cut scene?) unix={:.3}", unix_now()));
            return false;
        }
        if let Some(setter) = &setter
            && ticks % FLY_RECHECK_EVERY == 1
            && (read_u64(entity) != Some(setter.vtable)
                || read_u64(setter.slot_at) != Some(setter.function as u64))
        {
            s.end(
                FLY_FAILED,
                format!(
                    "failed: the entity's vtable or its setter slot changed unix={:.3}",
                    unix_now()
                ),
            );
            return false;
        }
        let Some(raw) = read_array::<ENTITY_LEN>(raw_at) else {
            s.end(
                FLY_FAILED,
                format!(
                    "failed: the entity's bytes +0x40..+0x80 cannot be read unix={:.3}",
                    unix_now()
                ),
            );
            return false;
        };
        if let (Some(prev), Some(now_t)) = (if detached { Some(from) } else { set_last }, decode(&raw)) {
            let moved = distance(world(now_t.local, now_t.cell), prev);
            s.drift.store(moved.to_bits(), Ordering::Relaxed);
            if moved > f32::from_bits(s.drift_most.load(Ordering::Relaxed)) {
                s.drift_most.store(moved.to_bits(), Ordering::Relaxed);
            }
            if moved > DEATH_DRIFT {
                s.death(format!(
                    "player displacement reached {moved:.1} m (now at {}, frame {frame})",
                    xyz(world(now_t.local, now_t.cell))
                ));
                if guard || detached {
                    s.end(
                        FLY_FAILED,
                        format!("failed: a death or respawn was seen (JAXE_DRIVE_GOD=1 ends a polluted fly at once) unix={:.3} frame {frame}", unix_now()),
                    );
                    return false;
                }
            }
        }
        let (p, heading) = route.at(along);
        let p = [p[0], p[1], p[2] + up];
        if let Some(setter) = &setter {
            let Some(packed) = pack(p) else {
                s.end(
                    FLY_FAILED,
                    format!(
                        "failed: {} does not pack (a cell outside 16 bits) unix={:.3}",
                        xyz(p),
                        unix_now()
                    ),
                );
                return false;
            };
            let m = matrix(&raw, heading, &packed);
            let flag = |bit: u8| u64::from(FLAGS >> bit & 1);
            // SAFETY: as the warp's call: the base setter, the entity's slot
            // checked at the start and every FLY_RECHECK_EVERY boundaries, on the
            // title's main thread at the start of a frame, the player global
            // checked to still point at the entity just now. The matrix is 64
            // bytes, aligned to 16, and lives over the call.
            let _ = unsafe {
                titlecalls::call5(
                    setter.expected,
                    [
                        pointer,
                        std::ptr::from_ref(&m) as u64,
                        flag(0),
                        flag(1),
                        flag(2),
                    ],
                )
            };
        } else if let Err(why) = camera::publish(&route, along, up, elapsed) {
            s.end(FLY_FAILED, format!("failed: {why} unix={:.3}", unix_now()));
            return false;
        }
        for (a, v) in s.at.iter().zip(p) {
            a.store(v.to_bits(), Ordering::Relaxed);
        }
        set_last = Some(p);
        if done {
            // Use the first and last route callbacks, excluding the monitor's polling delay.
            let _ = s.elapsed.set(now.duration_since(start));
            s.end(FLY_FINISHED, format!("finished: {laps} lap(s), {total:.1} m in {ticks} frames unix={:.3} frame {frame}", unix_now()));
            return false;
        }
        true
    };
    titlecalls::run_per_frame("fly", routine)?;
    let reporter = Arc::clone(&shared);
    let focus_at = before.focus_at;
    let handle = std::thread::Builder::new()
        .name("jaxe-drive-report".into())
        .spawn(move || fly_report(folder.as_deref(), tplog.as_deref(), &reporter, focus_at))
        .map_err(|e| {
            titlecalls::end_per_frame();
            format!("the reporter thread cannot start: {e}")
        })?;
    Ok((shared, handle))
}

/// Asks the routine to end at the next boundary; drops it if no boundary comes within 1 s.
fn fly_stop(f: &FlyShared) {
    f.stop.store(true, Ordering::Release);
    let until = Instant::now() + Duration::from_secs(1);
    while f.state.load(Ordering::Acquire) == FLY_RUNNING && Instant::now() < until {
        sleep(Duration::from_millis(20));
    }
    if f.state.load(Ordering::Acquire) == FLY_RUNNING {
        titlecalls::end_per_frame();
        f.end(
            FLY_STOPPED,
            format!(
                "stopped with no frame boundary within 1 s unix={:.3}",
                unix_now()
            ),
        );
    }
}

/// Writes `body` to `name` in `folder` through a temporary name.
fn write_text(folder: &Path, name: &str, body: &str) {
    let path = folder.join(name);
    let temp = folder.join(format!("{name}.tmp"));
    if let Err(e) = std::fs::write(&temp, body).and_then(|()| std::fs::rename(&temp, &path)) {
        tracing::debug!(file = %path.display(), "drive bench: a progress file cannot be written: {e}");
    }
}

// Sample at the reporter's existing 100 ms cadence, outside the render
// thread. The chase camera can trail the player and cut across corners.
#[derive(Default)]
struct ViewCheck {
    total: u32,
    tracked: u32,
    last: Option<(u64, u64)>,
    anchor: Option<([f32; 3], [f32; 3])>,
    stalled: bool,
    missing: u32,
    mismatches: u32,
}

impl ViewCheck {
    /// Return the first unexpected view for this sample, including a cut back
    /// to a player far outside the normal chase-camera tracking radius.
    fn observe(
        &mut self,
        target: [f32; 3],
        camera: Option<jaxe_gpu::dlssfg::DriveCamera>,
        now: Instant,
        accepts: impl FnOnce(&jaxe_gpu::dlssfg::DriveCamera) -> bool,
    ) -> Option<jaxe_gpu::dlssfg::DriveCamera> {
        self.total += 1;
        let Some(c) = camera.filter(|c| {
            c.position.iter().all(|n| n.is_finite())
                && now.saturating_duration_since(c.when) <= MAX_VIEW_AGE
                && self.last != Some((c.recorded, c.presented))
        }) else {
            self.missing += 1;
            return None;
        };
        self.last = Some((c.recorded, c.presented));
        if distance(c.position, target) <= 50.0 {
            self.tracked += 1;
        }
        let (from, eye) = *self.anchor.get_or_insert((target, c.position));
        if distance(target, from) >= 25.0 {
            self.stalled |= distance(c.position, eye) < 1.0;
            self.anchor = Some((target, c.position));
        }
        if accepts(&c) {
            None
        } else {
            self.mismatches += 1;
            Some(c)
        }
    }

    fn valid(&self) -> bool {
        self.mismatches == 0 && self.total >= 10 && self.tracked * 10 >= self.total * 9 && !self.stalled
    }

    fn summary(&self) -> String {
        let verdict = if self.valid() { "pass" } else { "invalid" };
        format!("viewport check {verdict} tracked={} samples={} missing={} stalled={} last_frames={:?}",
            self.tracked, self.total, self.missing, self.stalled, self.last)
    }
}

#[test]
fn moving_chase_camera_passes_but_frozen_or_missing_views_do_not() {
    let now = Instant::now();
    let mut checks: [ViewCheck; 4] = Default::default();
    for frame in 0..30 {
        let player = [frame as f32 * 2.0, 0.0, 0.0];
        let sample = jaxe_gpu::dlssfg::DriveCamera {
            recorded: frame,
            presented: frame + 1,
            when: now,
            position: [player[0] - 8.0, 0.0, 1.5],
            forward: [0., 1., 0.],
            fov_degrees: 60.,
        };
        let frozen = jaxe_gpu::dlssfg::DriveCamera { position: [0.0; 3], ..sample };
        checks[0].observe(player, Some(sample), now, |_| true);
        checks[1].observe(player, Some(frozen), now, |_| true);
        checks[2].observe(player, None, now, |_| true);
        checks[3].observe(player, Some(sample), now + Duration::from_secs(1), |_| true);
    }
    assert!(checks[0].valid());
    assert!(checks[1].stalled);
    assert!(checks[1..].iter().all(|check| !check.valid()));
}

#[test]
fn one_cut_to_the_distant_player_invalidates_a_detached_lap() {
    let now = Instant::now();
    let mut view = ViewCheck::default();
    for frame in 0..20 {
        let target = [frame as f32 * 2.0, 0., 0.];
        let cut = frame == 15;
        let sample = jaxe_gpu::dlssfg::DriveCamera {
            recorded: frame,
            presented: frame + 1,
            when: now,
            position: if cut { [1000., 0., 0.] } else { target },
            forward: [1., 0., 0.],
            fov_degrees: 60.,
        };
        let mismatch = view.observe(target, Some(sample), now, |v| v.position == target);
        assert_eq!(mismatch.is_some(), cut);
    }
    assert_eq!(view.tracked, 19);
    assert_eq!(view.mismatches, 1);
    assert!(!view.valid());
}

/// The reporter: tells the log each lap's start and the end (`posfind fly: ..`,
/// the scorer's text), `tp-log.txt` the lap lines, and writes
/// `fly-progress.txt` every second and `fly-end.txt` (ending `done`) at the end.
fn fly_report(folder: Option<&Path>, tplog: Option<&Path>, s: &FlyShared, focus_at: usize) {
    let tp = TpLog {
        dir: tplog.map(Path::to_path_buf),
    };
    let mut view = ViewCheck::default();
    let began = Instant::now();
    let (mut told, mut written, mut last_lap) = (0usize, None::<Instant>, 0u32);
    let (mut focus_last, mut focus_sum, mut focus_n, mut focus_most) = (0f32, 0f64, 0u64, 0f32);
    loop {
        sleep(Duration::from_millis(100));
        let ended = s.state.load(Ordering::Acquire) != FLY_RUNNING;
        if !ended && (s.detached || began.elapsed() >= Duration::from_secs(5)) {
            let camera = jaxe_gpu::dlssfg::drive_camera();
            if let Some(viewport) = view.observe(s.at(), camera, Instant::now(), |c| {
                !s.detached || camera::matches(c)
            }) && view.mismatches <= 3 {
                tp.say(&format!(
                    "camera mismatch at {:.1} m, eye {:?}, forward {:?}, fov {:.3}",
                    f64::from_bits(s.travelled.load(Ordering::Relaxed)),
                    viewport.position, viewport.forward, viewport.fov_degrees
                ));
            }
        }
        if ended {
            tp.say(&view.summary());
            tp.say(&format!("detached={} camera mismatches={}", s.detached, view.mismatches));
            s.view_valid.store(view.valid(), Ordering::Release);
        }
        let fresh: Vec<(String, Option<u32>, Option<&'static str>, f64)> = s
            .events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .skip(told)
            .map(|e| (e.line.clone(), e.lap, e.end, e.unix))
            .collect();
        told += fresh.len();
        for (line, lap, end, unix) in &fresh {
            tracing::info!("posfind fly: {line}");
            if let Some(n) = lap {
                if *n > 1 {
                    tp.say(&format!(
                        "lap {} end unix={unix:.3} utc={}",
                        n - 1,
                        iso_utc(*unix)
                    ));
                }
                tp.say(&format!(
                    "lap {n} start unix={unix:.3} utc={}",
                    iso_utc(*unix)
                ));
                last_lap = *n;
            } else if let Some(word) = end {
                tp.say(&format!(
                    "lap {last_lap} end unix={unix:.3} utc={} ({word})",
                    iso_utc(*unix)
                ));
                tp.say(&format!("fly: {line}"));
            } else {
                tp.say(&format!("fly: {line}"));
            }
        }
        if s.frames.load(Ordering::Relaxed) > 0
            && let Some((l, c)) = focus_now(focus_at)
        {
            let lag = across(world(l, c), s.at());
            if lag.is_finite() {
                focus_last = lag;
                focus_sum += f64::from(lag);
                focus_n += 1;
                focus_most = focus_most.max(lag);
            }
        }
        let focus =
            (focus_n > 0).then(|| (focus_last, (focus_sum / focus_n as f64) as f32, focus_most));
        if ended || written.is_none_or(|w: Instant| w.elapsed() >= Duration::from_secs(1)) {
            let body = s.report(focus);
            if let Some(folder) = folder {
                write_text(folder, "fly-progress.txt", &body);
            }
            written = Some(Instant::now());
            if ended {
                tracing::info!("posfind fly: {}", body.lines().next().unwrap_or(""));
                if let Some(folder) = folder {
                    write_text(folder, "fly-end.txt", &format!("{body}done\n"));
                }
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_settle_skips_the_wait_and_input_before_the_lap() {
        assert_eq!(settle_ticks(0), 0);
        assert_eq!(settle_ticks(1), 1);
        assert_eq!(settle_ticks(5), 1);
        assert_eq!(settle_ticks(60), 12);
    }

    /// The time and the title's pause are written, and nothing beside them.
    #[test]
    fn the_clock_is_set_and_paused() {
        let mut title = [0xAAu8; 20];
        let at = title.as_mut_ptr() as usize;
        assert_eq!(pause_clock(at, at + 16, 12, 30), Ok(Some([0xAA])));
        assert_eq!(title[..12], [12, 0, 0, 0, 30, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(title[12..], [0xAA, 0xAA, 0xAA, 0xAA, 1, 0xAA, 0xAA, 0xAA]);
    }

    #[test]
    fn the_route_is_the_old_loop() {
        let r = Route::new(&ROUTE, true).unwrap();
        assert!((r.length - 4698.6).abs() < 0.5, "{}", r.length);
        let (p, _) = r.at(0.0);
        assert_eq!(p, ROUTE[0]);
        let (p, _) = r.at(r.length);
        assert_eq!(p, ROUTE[0]);
    }

    #[test]
    fn packed_positions_round_trip() {
        let w = [-690.2f32, 170.8, 5.2];
        let b = pack(w).unwrap();
        let (l, c) = unpack(&b).unwrap();
        let back = world(l, c);
        assert!(distance(back, w) < 0.01);
        assert_eq!(c, [-21, 5]);
    }

    #[test]
    fn iso_dates() {
        assert_eq!(iso_utc(0.0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_utc(1_796_515_200.5), "2026-12-06T00:00:00.500Z");
    }

    #[test]
    fn presses_on_the_pad() {
        let (mut b, mut y) = (0u32, 0.0f32);
        pad_hold(&mut b, &mut y, 4);
        assert_eq!((b, y), (0, 0.0));
        press(Key::W, Duration::from_secs(5));
        pad_hold(&mut b, &mut y, 4);
        assert_eq!(y, 1.0);
        HELD.lock().unwrap().clear();
    }
}

/// Only probe on a normal launcher Play. Repeat sparsely so the bounded
/// launch history can still see confirmation in a long session's log tail.
pub(crate) fn check_play_entry() {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};
    static LAST: OnceLock<Option<std::sync::Mutex<(Instant, u8)>>> = OnceLock::new();
    let Some(state) = LAST.get_or_init(|| {
        (std::env::var("JAXE_PLAY_ENTRY").as_deref() == Ok("1") && !on())
            .then(|| std::sync::Mutex::new((Instant::now(), 0)))
    }) else { return };
    let Ok(mut state) = state.try_lock() else { return };
    let interval = if state.1 == 3 { 30 } else { 1 };
    if state.0.elapsed() < Duration::from_secs(interval) { return; }
    state.0 = Instant::now();
    if position().is_some() {
        state.1 = (state.1 + 1).min(3);
        if state.1 == 3 {
            tracing::info!("play world confirmed");
        }
    } else {
        state.1 = 0;
    }
}

pub(crate) fn position() -> Option<[f32; 3]> {
    let (_, t) = look().ok()?.checked().ok()?;
    let p = world(t.local, t.cell);
    in_world(p).then_some(p)
}

pub(crate) fn scene(text: &str) -> Option<[[f32; 3]; 4]> {
    let mut parts = text.split_ascii_whitespace();
    let [x, y, z]: [f32; 3] = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    let route = [[x, y, z], [x + 40., y, z], [x, y + 40., z], [x - 40., y, z]];
    (parts.next().is_none() && route.iter().all(|p| in_world(*p))).then_some(route)
}
#[test]
fn replay_rejects_nonfinite_or_excess_coordinates() {
    assert!(scene("NaN 2 3").is_none());
    assert!(scene("1 2 3 4").is_none());
    let points = scene("1 2 3").unwrap();
    assert_eq!(points[0], [1., 2., 3.]);
    assert!(Route::new(&points, true).is_some());
}
