//! The player is teleported, not carried along: SET_ENTITY_COORDS_NO_OFFSET from every tick blocked the title after about 175 calls and its hang watchdog crashed it 30 s later.
//! While the camera flies, StopRendering calls returning to +0x18edde6 are held back by a detour.

use jaxe_game::pad_effects::BenchmarkControl;
pub use jaxe_game::pad_effects::benchmark_controls_player;
use jaxe_probe::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::script_hook::{LOCK_ENTER, LOCK_LEAVE, Native, Natives, SCRIPT_LOCK};
use super::{Ped, World, cells, lap, stamp, vector};
use crate::settings::{SessionView, settings};

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Waypoint {
    pub(crate) name: String,
    pub(crate) at: [f32; 3],
    pub(crate) heading: f32,
    pub(crate) pitch: f32,
    pub(crate) seconds: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Area {
    pub(crate) name: Option<String>,
    pub(crate) route: Vec<Waypoint>,
    pub(crate) player: Option<[f32; 3]>,
}

pub(crate) fn parse_route(text: &str) -> Result<Vec<Area>, String> {
    let mut areas = Vec::<Area>::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        let bad = |why: &str| format!("line {}: {why}: {line}", n + 1);
        let [name, rest @ ..] = &parts[..] else {
            unreachable!("a line that is not empty has a word");
        };
        if *name == "area" {
            let [area] = rest[..] else {
                return Err(bad("want area NAME"));
            };
            if areas.first().is_some_and(|a| a.name.is_none()) {
                return Err(bad(
                    "waypoints or a `player` line before the first `area` line",
                ));
            }
            areas.push(Area {
                name: Some(area.to_owned()),
                route: Vec::new(),
                player: None,
            });
            continue;
        }
        let v: Vec<f32> = rest
            .iter()
            .map(|p| p.parse::<f32>().ok().filter(|v| v.is_finite()))
            .collect::<Option<_>>()
            .ok_or_else(|| bad("not numbers after the name"))?;
        if areas.is_empty() {
            areas.push(Area {
                name: None,
                route: Vec::new(),
                player: None,
            });
        }
        let area = areas.last_mut().expect("an area");
        if *name == "player" {
            let [x, y, z] = v[..] else {
                return Err(bad("want player x y z"));
            };
            if area.player.replace([x, y, z]).is_some() {
                return Err(bad("a second `player` line in one area"));
            }
            continue;
        }
        let [x, y, z, heading, pitch, seconds] = v[..] else {
            return Err(bad("want name x y z heading pitch seconds"));
        };
        if !(-89.0..=89.0).contains(&pitch) {
            return Err(bad("pitch outside -89..89 degrees"));
        }
        let route = &mut area.route;
        if seconds < 0.0 || (!route.is_empty() && seconds <= 0.0) {
            return Err(bad(
                "a leg takes more than 0 seconds (an area's first line: 0 or more)",
            ));
        }
        route.push(Waypoint {
            name: (*name).to_owned(),
            at: [x, y, z],
            heading,
            pitch,
            seconds,
        });
    }
    if areas.is_empty() {
        return Err("fewer than two waypoints".into());
    }
    if let Some(a) = areas.iter().find(|a| a.route.len() < 2) {
        return Err(format!(
            "fewer than two waypoints in {}",
            a.name.as_deref().unwrap_or("the file")
        ));
    }
    if areas[0].player.is_none() {
        return Err(format!(
            "no `player x y z` line in {}",
            areas[0].name.as_deref().unwrap_or("the file")
        ));
    }
    Ok(areas)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Pose {
    pub(crate) at: [f32; 3],
    pub(crate) heading: f32,
    pub(crate) pitch: f32,
    pub(crate) velocity: [f32; 3],
}

fn hold(route: &[Waypoint]) -> f32 {
    route[0].seconds
}
fn length(route: &[Waypoint]) -> f32 {
    route.iter().map(|w| w.seconds).sum()
}

pub(crate) struct Measurement {
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) has_markers: bool,
}

pub(crate) fn measurement(route: &[Waypoint]) -> Result<Measurement, String> {
    let mut time = 0.0;
    let mut start = None;
    let mut end = None;
    for waypoint in route {
        time += f64::from(waypoint.seconds);
        match waypoint.name.as_str() {
            "measured" if start.is_none() && end.is_none() => start = Some(time),
            "cooldown" if start.is_some() && end.is_none() => end = Some(time),
            "measured" | "cooldown" => {
                return Err("duplicate or misordered benchmark marker".into());
            }
            _ => {}
        }
    }
    let window = Measurement {
        start: start.unwrap_or_else(|| f64::from(hold(route))),
        end: end.unwrap_or(time),
        has_markers: end.is_some(),
    };
    if window.start >= window.end || end == Some(time) {
        return Err("benchmark markers must enclose measurement and leave a cooldown leg".into());
    }
    Ok(window)
}

fn turn(a: f32, b: f32) -> f32 {
    (b - a + 180.0).rem_euclid(360.0) - 180.0
}

fn values(w: &Waypoint, near: f32) -> [f32; 5] {
    [
        w.at[0],
        w.at[1],
        w.at[2],
        near + turn(near, w.heading),
        w.pitch,
    ]
}

/// Speed is capped at 3 times the slower leg's (as Fritsch and Carlson) so a long slow leg between fast ones is not overshot and run back; applied to the whole vector, not each value.
fn rates(route: &[Waypoint], i: usize) -> [f32; 5] {
    if i == 0 {
        if hold(route) > 0.0 {
            return [0.0; 5];
        }
        let (a, b) = (&route[0], &route[1]);
        let (p, q) = (values(a, a.heading), values(b, a.heading));
        return std::array::from_fn(|k| (q[k] - p[k]) / b.seconds);
    }
    if i + 1 == route.len() {
        return [0.0; 5];
    }
    let (before, after) = (&route[i - 1], &route[i + 1]);
    let h = route[i].heading;
    let (p, c, q) = (values(before, h), values(&route[i], h), values(after, h));
    let (s, t) = (route[i].seconds, after.seconds);
    let speed = |v: [f32; 5]| v[0].hypot(v[1]).hypot(v[2]);
    let m = [0, 1, 2, 3, 4].map(|k| (q[k] - p[k]) / (s + t));
    let leg =
        |a: [f32; 5], b: [f32; 5], dt: f32| speed([0, 1, 2, 3, 4].map(|k| (b[k] - a[k]) / dt));
    let most = 3.0 * leg(p, c, s).min(leg(c, q, t));
    let fast = speed(m);
    if fast > most {
        m.map(|v| v * most / fast)
    } else {
        m
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Knot {
    pub(crate) at: [f32; 3],
    pub(crate) velocity: [f32; 3],
    view: [f32; 2],
    view_rate: [f32; 2],
}

impl Knot {
    fn new([x, y, z, heading, pitch]: [f32; 5], [vx, vy, vz, turning, tilting]: [f32; 5]) -> Self {
        Knot {
            at: [x, y, z],
            velocity: [vx, vy, vz],
            view: [heading, pitch],
            view_rate: [turning, tilting],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Leg {
    pub(crate) seconds: f32,
    pub(crate) start: Knot,
    pub(crate) end: Knot,
}

impl Leg {
    pub(crate) fn new(route: &[Waypoint], i: usize) -> Self {
        let (a, b) = (&route[i], &route[i + 1]);
        Leg {
            seconds: b.seconds,
            start: Knot::new(values(a, a.heading), rates(route, i)),
            end: Knot::new(values(b, a.heading), rates(route, i + 1)),
        }
    }

    pub(crate) fn pose(&self, f: f32) -> Pose {
        let span = self.seconds;
        let (f2, f3) = (f * f, f * f * f);
        let value = |p: f32, m: f32, q: f32, n: f32| {
            (2.0 * f3 - 3.0 * f2 + 1.0) * p
                + (f3 - 2.0 * f2 + f) * span * m
                + (3.0 * f2 - 2.0 * f3) * q
                + (f3 - f2) * span * n
        };
        let rate = |p: f32, m: f32, q: f32, n: f32| {
            (6.0 * f2 - 6.0 * f) * (p - q) / span
                + (3.0 * f2 - 4.0 * f + 1.0) * m
                + (3.0 * f2 - 2.0 * f) * n
        };
        let (a, b) = (&self.start, &self.end);
        let view = |k: usize| value(a.view[k], a.view_rate[k], b.view[k], b.view_rate[k]);
        Pose {
            at: std::array::from_fn(|k| value(a.at[k], a.velocity[k], b.at[k], b.velocity[k])),
            heading: view(0),
            pitch: view(1),
            velocity: std::array::from_fn(|k| rate(a.at[k], a.velocity[k], b.at[k], b.velocity[k])),
        }
    }
}

fn stationary_pose(w: &Waypoint) -> Pose {
    Pose {
        at: w.at,
        heading: w.heading,
        pitch: w.pitch,
        velocity: [0.0; 3],
    }
}

pub(crate) fn pose(route: &[Waypoint], t: f32) -> Pose {
    let mut s = t - hold(route);
    if s < 0.0 {
        return stationary_pose(&route[0]);
    }
    for i in 0..route.len() - 1 {
        let seconds = route[i + 1].seconds;
        if s < seconds {
            return Leg::new(route, i).pose(s / seconds);
        }
        s -= seconds;
    }
    stationary_pose(&route[route.len() - 1])
}

fn area_at(areas: &[Area], t: f32) -> (usize, f32) {
    let mut s = t;
    for (k, a) in areas.iter().enumerate() {
        if s < length(&a.route) || k + 1 == areas.len() {
            return (k, s);
        }
        s -= length(&a.route);
    }
    unreachable!("a flight has an area")
}

fn flight_pose(areas: &[Area], t: f32) -> Pose {
    let (k, s) = area_at(areas, t);
    pose(&areas[k].route, s)
}

fn total(areas: &[Area]) -> f32 {
    areas.iter().map(|a| length(&a.route)).sum()
}

fn mark(areas: &[Area], k: usize) -> Option<f32> {
    let a = areas.get(k / 2)?;
    let end = if k.is_multiple_of(2) {
        hold(&a.route)
    } else {
        length(&a.route)
    };
    Some(total(&areas[..k / 2]) + end)
}

const AFTER: Duration = Duration::from_secs(20);
const AFTER_TICKS: u32 = 300;
const FOV: f32 = 60.0;
const LOG_EVERY: Duration = Duration::from_secs(5);

pub(crate) const SITES: [(&str, usize, &[u8]); 7] = [
    (
        "GetScriptCamDirector",
        DIRECTOR,
        &[0x48, 0x8b, 0x05, 0xb9, 0x76, 0xb1, 0x04, 0xc3],
    ),
    // `push rsi; push rdi; sub rsp, 28h`, then -1 unless the byte at CREATE_ALLOWED is 1, then the body at +0x0f; these bytes cover what CREATE_BODY skips.
    (
        "camScriptDirector::CreateCamera",
        CREATE,
        &[
            0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x80, 0x3d, 0xcb, 0xc4, 0x10, 0x05, 0x01, 0x75,
            0x66, 0x48, 0x89, 0xcf, 0x89, 0xd1, 0xba, 0x88, 0xce, 0x12,
        ],
    ),
    (
        "camScriptDirector::DestroyCamera",
        DESTROY,
        &[
            0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30, 0x48, 0x89, 0xce, 0x89, 0xd1, 0xe8, 0x8f,
            0x77, 0x34, 0xfc, 0x48, 0x85, 0xc0, 0x74, 0x57, 0x48, 0x8d,
        ],
    ),
    (
        "camBaseDirector::StartRendering",
        START,
        &[
            0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x20, 0x85, 0xd2, 0x75, 0x15,
            0xc7, 0x81, 0x58, 0x02, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
        ],
    ),
    ("camBaseDirector::StopRendering", STOP, STOP_BYTES),
    (
        "Streaming_SetFocusPosAndVel",
        FOCUS,
        &[
            0xc7, 0x05, 0xb6, 0x6f, 0x3f, 0x08, 0x02, 0x00, 0x00, 0x00, 0xc5, 0xf8, 0x28, 0x01,
            0xc5, 0xf8, 0x29, 0x05, 0xba, 0x6f, 0x3f, 0x08, 0xc5, 0xf8,
        ],
    ),
    (
        "Streaming_ClearFocus",
        CLEAR_FOCUS,
        &[
            0xc7, 0x05, 0x16, 0x1a, 0x2d, 0x05, 0x00, 0x00, 0x00, 0x00, 0xc3,
        ],
    ),
];
const DIRECTOR: usize = 0x4ee_7630;
const CREATE: usize = 0x5a7_34c0;
const DESTROY: usize = 0x57f_3240;
const START: usize = 0x5b7_edc0;
const STOP: usize = 0x18e_dfa0;
/// The return address of the override's call to STOP, made only when its list of rendering scripts is empty: the one stop held back.
const HELD_FROM: usize = 0x18e_dde6;
const STOP_BYTES: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x85, 0xd2, 0x75, 0x17,
    0xc7, 0x81, 0x58, 0x02, 0x00, 0x00, 0x03, 0x00,
];
pub(super) const FOCUS: usize = 0x275_ff60;
pub(super) const CLEAR_FOCUS: usize = 0x588_5500;
/// The byte CreateCamera wants at 1; its only writer of a 1 (+0x670e67) runs in a task registered under 0x6b55d06a, and the world runs with it 0. The body does not read it.
const CREATE_ALLOWED: usize = 0xab7_f998;
const CREATE_BODY: usize = CREATE + 0x0f;
const FOCUS_STATE: usize = 0xab5_6f20;
const RENDER_STATE: usize = 0x258;
const DEFAULT_SCRIPTED_CAMERA: u32 = 0x0192_86a9;

#[repr(C, align(16))]
pub(super) struct Float4(pub(super) [f32; 4]);

/// # Safety
/// `body` is the code after such a prologue, ending in its epilogue.
#[unsafe(naked)]
unsafe extern "win64" fn past_check(_dir: usize, _metadata: u32, _body: usize) -> i32 {
    core::arch::naked_asm!("push rsi", "push rdi", "sub rsp, 0x28", "jmp r8")
}

static GUARDED: AtomicUsize = AtomicUsize::new(0);
static STOP_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static GUARD_BASE: AtomicUsize = AtomicUsize::new(0);
static HELD_BACK: AtomicU32 = AtomicU32::new(0);

pub(crate) fn disarm() {
    GUARDED.store(0, Ordering::Release);
}

/// # Safety
/// The title at `base` is mapped, SITES matched, and no title thread runs yet.
pub(crate) unsafe fn install_guard(base: usize) -> Result<(), jaxe_loader::detour::DetourError> {
    GUARD_BASE.store(base, Ordering::Relaxed);
    // SAFETY: STOP_BYTES' first 12 are whole instructions, no branch, nothing PC-relative.
    unsafe {
        jaxe_loader::detour::detour(
            base + STOP,
            &STOP_BYTES[..12],
            &[],
            stop_entry as *const () as usize,
            &STOP_ORIGINAL,
        )
    }
}

#[unsafe(naked)]
extern "win64" fn stop_entry() {
    core::arch::naked_asm!("mov r9, [rsp]", "jmp {f}", f = sym stop_guarded)
}

extern "win64" fn stop_guarded(dir: usize, blend_ms: u32, flag: u8, from: usize) {
    if dir != 0 && dir == GUARDED.load(Ordering::Acquire) {
        let from = from.wrapping_sub(GUARD_BASE.load(Ordering::Relaxed));
        if from != HELD_FROM {
            // Not the stop that was read: it goes on, the flight retakes the screen (`retakes=`) and the run does not count.
            tracing::warn!(
                "camera flight: let through a stop of the script camera, blend {blend_ms} ms, called from +{from:#x}"
            );
        } else {
            let n = HELD_BACK.fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 5 {
                tracing::warn!(
                    "camera flight: held back the title's stop of the script camera ({n}), blend {blend_ms} ms, called from +{from:#x}"
                );
            }
            return;
        }
    }
    // SAFETY: the function as it was, stored by the detour before it went in.
    let original: extern "win64" fn(usize, u32, u8) =
        unsafe { std::mem::transmute(STOP_ORIGINAL.load(Ordering::Acquire)) };
    original(dir, blend_ms, flag);
}

struct Title(usize);

impl Title {
    fn director(&self) -> usize {
        // SAFETY: SITES checked this leaf at install.
        let f: extern "win64" fn() -> usize = unsafe { std::mem::transmute(self.0 + DIRECTOR) };
        f()
    }
    fn locked<R>(&self, f: impl FnOnce() -> R) -> R {
        // SAFETY: SITES checked both functions and the lea that names the lock.
        let enter: extern "win64" fn(usize) = unsafe { std::mem::transmute(self.0 + LOCK_ENTER) };
        // SAFETY: as above.
        let leave: extern "win64" fn(usize) = unsafe { std::mem::transmute(self.0 + LOCK_LEAVE) };
        enter(self.0 + SCRIPT_LOCK);
        let r = f();
        leave(self.0 + SCRIPT_LOCK);
        r
    }
    fn create(&self, dir: usize) -> i32 {
        // SAFETY: SITES checked the prologue and the check this skips; the thunk builds the same
        // frame; `dir` is the live director.
        self.locked(|| unsafe { past_check(dir, DEFAULT_SCRIPTED_CAMERA, self.0 + CREATE_BODY) })
    }
    fn destroy(&self, dir: usize, camera: i32) {
        // SAFETY: as above; it does nothing for a handle the director does not own.
        let f: extern "win64" fn(usize, i32) = unsafe { std::mem::transmute(self.0 + DESTROY) };
        self.locked(|| f(dir, camera));
    }
    fn render(&self, dir: usize, on: bool) {
        // SAFETY: as above.
        let f: extern "win64" fn(usize, u32, u8) =
            unsafe { std::mem::transmute(self.0 + if on { START } else { STOP }) };
        f(dir, 0, 1);
    }
    fn read(&self, at: usize) -> u32 {
        // SAFETY: a u32 in the title's `.data` or in the live director.
        unsafe { (at as *const u32).read_volatile() }
    }
    fn streaming_focus(&self) -> u32 {
        self.read(self.0 + FOCUS_STATE)
    }
    fn focus(&self, at: [f32; 3], velocity: [f32; 3]) {
        let (p, v) = (
            Float4([at[0], at[1], at[2], 0.0]),
            Float4([velocity[0], velocity[1], velocity[2], 0.0]),
        );
        // SAFETY: checked at install; both 16-byte aligned, as it reads them.
        let f: extern "win64" fn(*const Float4, *const Float4) =
            unsafe { std::mem::transmute(self.0 + FOCUS) };
        f(&p, &v);
    }
    fn clear_focus(&self) {
        // SAFETY: checked at install.
        let f: extern "win64" fn() = unsafe { std::mem::transmute(self.0 + CLEAR_FOCUS) };
        f();
    }
}

fn camera_call(n: &Natives<'_>, native: Native, camera: i32, rest: &[u64], retc: usize) -> u64 {
    let mut args = vec![u64::from(camera as u32)];
    args.extend_from_slice(rest);
    n.call(native, &mut cells(&args), args.len(), retc).0[0]
}
fn place(n: &Natives<'_>, camera: i32, p: &Pose) {
    let at = vector(p.at);
    camera_call(n, Native::SetCamCoord, camera, &at, 0);
    // Radians (pitch, roll, heading), rotation order 2, a flag 0.
    let rot = vector([p.pitch.to_radians(), 0.0, p.heading.to_radians()]);
    camera_call(n, Native::SetCamRot, camera, &[rot[0], rot[1], 2, 0], 0);
}

const ARRIVE_M: f32 = 5.0;
const TELEPORT_RETRY_TICKS: u32 = 60;
const TELEPORT_MAX_TICKS: u32 = 900;
// A faster load spends the tick cap sooner than the title takes to end the teleport, so the cap also waits this long.
const TELEPORT_MAX_WAIT: Duration = Duration::from_secs(60);
const BENCHMARK_BOOT_LIMIT: Duration = Duration::from_secs(120);
/// The title's intro can start after gameplay is first reported, and its
/// camera then takes the benchmark flight over. Wait for the loading screen to
/// clear and the screen to fade in, steadily, for this long before starting.
const INTRO_SETTLE: Duration = Duration::from_secs(3);
/// The lap goes on past its end for this long, so its last measured frames are followed by some like them.
const LAP_COOLDOWN_S: f64 = 2.0;
const ACCEPT_PULSE: Duration = Duration::from_millis(200);
static BENCHMARK_FRONTEND: OnceLock<Mutex<Option<BenchmarkFrontend>>> = OnceLock::new();

fn boot_limit() -> Duration {
    BENCHMARK_HOOKS.get().map_or(BENCHMARK_BOOT_LIMIT, |hooks| hooks.boot_limit)
}

struct BenchmarkFrontend {
    since: Instant,
    press: FrontendPress,
}

enum FrontendPress {
    Ready,
    HeldUntil(Instant),
    Sent,
}

impl BenchmarkFrontend {
    fn new(since: Instant) -> Self {
        Self {
            since,
            press: FrontendPress::Ready,
        }
    }

    fn accept(&mut self, now: Instant, in_menu: bool, focused: bool) -> bool {
        if now.duration_since(self.since) >= boot_limit() {
            return false;
        }
        if !in_menu {
            self.press = FrontendPress::Ready;
            return false;
        }
        match self.press {
            FrontendPress::Ready if focused => {
                self.press = FrontendPress::HeldUntil(now + ACCEPT_PULSE);
                tracing::info!("benchmark startup: accepting observed frontend state");
                true
            }
            FrontendPress::HeldUntil(until) if focused && now < until => true,
            FrontendPress::HeldUntil(_) => {
                self.press = FrontendPress::Sent;
                false
            }
            FrontendPress::Ready | FrontendPress::Sent => false,
        }
    }
}

pub fn benchmark_menu_accept(focused: bool) -> bool {
    let Some(frontend) = BENCHMARK_FRONTEND.get() else {
        return false;
    };
    let mut frontend = frontend.lock().unwrap_or_else(|e| e.into_inner());
    frontend.as_mut().is_some_and(|frontend| {
        frontend.accept(
            Instant::now(),
            rico::keyboard_events::capture().menu,
            focused,
        )
    })
}

fn stop_benchmark_menu_accept() {
    if let Some(frontend) = BENCHMARK_FRONTEND.get() {
        *frontend.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

struct Teleport {
    to: [f32; 3],
    radians: f32,
    waited: u32,
    asked: u32,
    since: Instant,
}

enum Arrival {
    Under,
    There {
        at: [f32; 3],
        was_active: bool,
        acknowledged: bool,
    },
    Not([f32; 3]),
}

impl Teleport {
    fn start(w: &impl World, to: [f32; 3]) -> Self {
        Self::with_heading(w, to, 0.0)
    }

    fn with_heading(w: &impl World, to: [f32; 3], radians: f32) -> Self {
        w.start_teleport(to, radians);
        Teleport {
            to,
            radians,
            waited: 0,
            asked: 0,
            since: Instant::now(),
        }
    }

    fn capped(&self) -> bool {
        self.waited >= TELEPORT_MAX_TICKS && self.since.elapsed() >= TELEPORT_MAX_WAIT
    }

    fn step(&mut self, w: &impl World, require_ended: bool) -> Arrival {
        self.waited += 1;
        if self.waited < 3 {
            return Arrival::Under;
        }
        let active = w.teleport_active();
        let p = w.coords(w.player());
        let there = at_destination(p, self.to);
        // Under way, the player is at the place for a few ticks and then put back: only an ended teleport, or one at the cap, arrives.
        if active && !self.capped() {
            return Arrival::Under;
        }
        if !there || (active && require_ended) {
            if self.capped() {
                if active {
                    w.stop_teleport();
                }
                return Arrival::Not(p);
            }
            if self.waited - self.asked >= TELEPORT_RETRY_TICKS {
                self.asked = self.waited;
                w.start_teleport(self.to, self.radians);
            }
            return Arrival::Under;
        }
        if active {
            w.stop_teleport();
        }
        let acknowledged = w.teleport_done();
        Arrival::There {
            at: p,
            was_active: active,
            acknowledged,
        }
    }
}

enum Phase {
    Wait { since: Option<Instant>, ticks: u32 },
    BenchmarkStart { since: Instant, ready_since: Option<Instant> },
    Teleport { trip: Teleport, loading_since: Option<Instant> },
    Load {
        since: Instant,
        intro_since: Option<Instant>,
        ready_at: Option<Instant>,
    },
    Fly(Flying),
    Lap(lap::Run),
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FlightLoss {
    PlayerGone,
    CameraRemoved,
    MenuOpened,
}

fn flight_loss(
    ped_exists: bool,
    camera_exists: impl FnOnce() -> bool,
    in_menu: bool,
) -> Option<FlightLoss> {
    if !ped_exists {
        Some(FlightLoss::PlayerGone)
    } else if !camera_exists() {
        Some(FlightLoss::CameraRemoved)
    } else if in_menu {
        Some(FlightLoss::MenuOpened)
    } else {
        None
    }
}

struct Flying {
    camera: i32,
    director: usize,
    player: Ped,
    made: Instant,
    marks: usize,
    area: usize,
    moving: Option<(usize, Teleport)>,
    retakes: u32,
    logged: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchmarkSegment {
    Warmup,
    Measured,
    Cooldown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchmarkRunOutcome {
    Completed,
    /// Map to the contract's `interrupted` reason, alongside any route or camera event.
    Interrupted,
    /// The route finished with fewer than two accepted samples. Report `missing_samples` in v1.
    NoPresentProgress {
        accepted_presents: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchmarkFlightEvent {
    SegmentStarted { segment: BenchmarkSegment },
    SegmentEnded { segment: BenchmarkSegment },
    CameraRetaken,
    RouteAborted,
    RunEnded { outcome: BenchmarkRunOutcome },
}

/// Child-side callbacks installed before title startup. Callbacks must return without panicking.
#[derive(Debug, Clone, Copy)]
pub struct BenchmarkFlightHooks {
    pub boot_limit: Duration,
    /// Launcher's absolute Linux CLOCK_MONOTONIC timestamp in nanoseconds.
    pub origin_ns: u64,
    pub route_hash: fn(String),
    /// Timestamp is in nanoseconds since `origin_ns`. The sink assigns the run-wide sequence.
    pub event: fn(u64, BenchmarkFlightEvent),
    /// Count accepted base presents in the half-open interval since `origin_ns`, including pending sink writes.
    pub accepted_presents: fn(start_ns: u64, end_ns: u64) -> u64,
    /// Stop the other producers and flush their evidence through the terminal flight event before returning.
    pub flush: fn(),
}

static BENCHMARK_HOOKS: OnceLock<BenchmarkFlightHooks> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchmarkSessionEvent {
    RunStarted,
    Flight(BenchmarkFlightEvent),
    MeasureOpened,
    MeasureClosed,
    FocusLost { start_ns: u64 },
    FlightFinished,
    StartupTimedOut,
}

#[derive(Debug, Clone, Copy)]
pub struct BenchmarkSessionHooks {
    pub start_present_sampling: fn(run_id: &str, epoch: u64),
    pub stop_present_sampling: fn(run_id: &str),
    pub event: fn(run_id: &str, at_ns: u64, event: BenchmarkSessionEvent),
}

static SESSION_HOOKS: OnceLock<BenchmarkSessionHooks> = OnceLock::new();
static RUN_INDEX: AtomicU64 = AtomicU64::new(0);

pub fn install_benchmark_session_hooks(
    hooks: BenchmarkSessionHooks,
) -> Result<(), BenchmarkSessionHooks> {
    SESSION_HOOKS.set(hooks)
}

/// Install the benchmark evidence sink for this title process.
pub fn install_benchmark_flight_hooks(
    hooks: BenchmarkFlightHooks,
) -> Result<(), BenchmarkFlightHooks> {
    BENCHMARK_HOOKS.set(hooks)
}

/// Hash the actual parsed bytes with the benchmark contract's route identity domain.
pub fn benchmark_route_hash(bytes: &[u8]) -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(b"jaxe-benchmark-route-v1\0");
    hash.update(crate::flight_check::DENSE_CITY_AREA.as_bytes());
    hash.update(b"\0");
    hash.update(bytes);
    hash.finalize().to_hex().to_string()
}

pub fn builtin_benchmark_route_hash() -> String {
    lap::hash()
}

pub const BENCHMARK_CLOCK: (u32, u32) = (17, 45);
pub const BENCHMARK_WEATHER: &str = "sunny";
pub const BENCHMARK_MAX_WANTED_LEVEL: i32 = 0;
pub const BENCHMARK_INVINCIBLE: bool = true;

static PRESENT_COUNT_READER: OnceLock<fn() -> u64> = OnceLock::new();
static PRESENT_ID_READER: OnceLock<fn() -> Option<u64>> = OnceLock::new();
static BENCHMARK_LOADING: AtomicBool = AtomicBool::new(false);

pub fn benchmark_title_build_id(info: &jaxe_pe::ImageInfo) -> String {
    let codeview = info.codeview.as_ref().map_or_else(
        || "no-codeview".to_owned(),
        jaxe_pe::CodeViewInfo::symbol_key,
    );
    format!(
        "pe-{:08x}-{:08x}-{codeview}",
        info.timestamp, info.size_of_image
    )
}

pub(crate) fn configure_benchmark_probe(sample: fn() -> u64) {
    let _ = PRESENT_COUNT_READER.set(sample);
}

/// Read the most recently assigned run-local base present attempt ID, if one exists.
pub fn install_benchmark_present_id_reader(
    reader: fn() -> Option<u64>,
) -> Result<(), fn() -> Option<u64>> {
    PRESENT_ID_READER.set(reader)
}

fn latest_present_id() -> Option<u64> {
    PRESENT_ID_READER.get().and_then(|reader| reader())
}

fn present_count() -> Option<u64> {
    PRESENT_COUNT_READER.get().map(|reader| reader())
}

pub fn benchmark_curtain_active() -> bool {
    BENCHMARK_LOADING.load(Ordering::Acquire)
}

enum Course {
    Lap,
    Camera { file: String, areas: Vec<Area> },
}

struct BenchmarkRoute {
    course: Course,
    hash: String,
    window: Measurement,
    session_id: String,
    last_run: u64,
}

fn read_benchmark_route() -> Result<BenchmarkRoute, String> {
    let path = settings()
        .benchmark_session
        .as_deref()
        .ok_or("no benchmark session")?;
    let json = std::fs::read(path).map_err(|why| format!("reading benchmark session: {why}"))?;
    let session: SessionView =
        serde_json::from_slice(&json).map_err(|why| format!("invalid benchmark session: {why}"))?;
    benchmark_route(session)
}

fn benchmark_route(session: SessionView) -> Result<BenchmarkRoute, String> {
    if session.session_id.trim().is_empty() {
        return Err("the benchmark session has no ID".into());
    }
    let (course, hash, window) = if !session.route_path.as_os_str().is_empty() {
        let file = session.route_path.display().to_string();
        let source = std::fs::read_to_string(&session.route_path)
            .map_err(|why| format!("reading benchmark route {file}: {why}"))?;
        let hash = benchmark_route_hash(source.as_bytes());
        let areas = parse_route(&source)?;
        let [area] = areas.as_slice() else {
            return Err("a benchmark needs one continuous route".into());
        };
        if benchmark_start(area).is_none() {
            return Err("the benchmark player spawn must start beneath the warmup camera".into());
        }
        let window = measurement(&area.route)?;
        if !window.has_markers
            || window.start <= 0.0
            || hold(&area.route) != 0.0
            || Duration::try_from_secs_f32(length(&area.route)).is_err()
        {
            return Err("a benchmark needs a moving warmup and both measurement markers".into());
        }
        (Course::Camera { file, areas }, hash, window)
    } else {
        (
            Course::Lap,
            builtin_benchmark_route_hash(),
            Measurement {
                start: lap::MEASURED_FROM_S,
                end: lap::seconds(),
                has_markers: true,
            },
        )
    };
    let id_prefix = format!("{}-", session.session_id);
    let last_run = session
        .runs
        .iter()
        .filter_map(|run| run.run_id.strip_prefix(&id_prefix)?.parse().ok())
        .max()
        .unwrap_or(0);
    Ok(BenchmarkRoute {
        course,
        hash,
        window,
        session_id: session.session_id,
        last_run,
    })
}

impl BenchmarkFlightHooks {
    fn now(self) -> u64 {
        let absolute_ns = jaxe_linux::clock::monotonic().as_nanos() as u64;
        absolute_ns.saturating_sub(self.origin_ns)
    }

    fn emit(self, event: BenchmarkFlightEvent) {
        (self.event)(self.now(), event);
    }
}

#[derive(Clone, Copy)]
enum BenchmarkPhase {
    Warmup,
    Measured {
        start_ns: u64,
    },
    Cooldown {
        measured_start_ns: u64,
        start_ns: u64,
    },
}

struct Benchmark {
    hooks: BenchmarkFlightHooks,
    phase: BenchmarkPhase,
    measured: f32,
    cooldown: f32,
    landed: bool,
    run_id: String,
    started: bool,
    unfocused_since_ns: Option<u64>,
}

impl Benchmark {
    fn new(route: &BenchmarkRoute, hooks: BenchmarkFlightHooks) -> Self {
        let index = RUN_INDEX
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |index| {
                index.max(route.last_run).checked_add(1)
            })
            .expect("benchmark run index exhausted")
            .max(route.last_run)
            + 1;
        (hooks.route_hash)(route.hash.clone());
        Self {
            hooks,
            phase: BenchmarkPhase::Warmup,
            measured: route.window.start as f32,
            cooldown: route.window.end as f32,
            landed: false,
            run_id: format!("{}-{index}", route.session_id),
            started: false,
            unfocused_since_ns: None,
        }
    }

    fn start_run(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        let epoch = self.hooks.now();
        if let Some(session) = SESSION_HOOKS.get() {
            (session.start_present_sampling)(&self.run_id, epoch);
        }
        self.record(epoch, BenchmarkSessionEvent::RunStarted);
    }

    fn record(&self, at_ns: u64, event: BenchmarkSessionEvent) {
        if let Some(session) = SESSION_HOOKS.get() {
            (session.event)(&self.run_id, at_ns, event);
        }
    }

    fn emit(&self, at_ns: u64, event: BenchmarkFlightEvent) {
        (self.hooks.event)(at_ns, event);
        self.record(at_ns, BenchmarkSessionEvent::Flight(event));
    }

    fn observe_focus(&mut self, now: u64, focused: bool) {
        if focused {
            self.end_focus_loss(now);
        } else {
            self.unfocused_since_ns.get_or_insert(now);
        }
    }

    fn end_focus_loss(&mut self, now: u64) {
        if let Some(start_ns) = self.unfocused_since_ns.take() {
            self.record(now, BenchmarkSessionEvent::FocusLost { start_ns });
        }
    }

    fn set_curtain(&self, shown: bool, reason: &str, reveal: Option<(u32, Pose)>) {
        update_curtain(&BENCHMARK_LOADING, shown, || {
            let at_ns = self.hooks.now();
            let present_id = latest_present_id();
            let present_count = present_count();
            tracing::info!(
                event = "benchmark_curtain",
                run_id = %self.run_id,
                at_ns,
                present_id,
                present_count,
                shown,
                reason,
                "benchmark loading curtain changed"
            );
            if let Some((frame, pose)) = reveal {
                tracing::info!(
                    event = "benchmark_first_flight_pose",
                    run_id = %self.run_id,
                    at_ns,
                    present_id,
                    present_count,
                    frame,
                    camera_xyz = ?pose.at,
                    heading_deg = pose.heading,
                    pitch_deg = pose.pitch,
                    velocity_mps = ?pose.velocity,
                    speed_mps = speed(pose.velocity),
                    "benchmark first flight pose at curtain-off"
                );
            }
        });
    }

    fn advance(&mut self, time: f32, now: u64, loading: bool, focused: bool) -> Option<f32> {
        self.observe_focus(now, focused);
        if loading {
            return None;
        }
        let (at, from, to, phase) = match self.phase {
            BenchmarkPhase::Warmup if time >= self.measured => (
                self.measured,
                BenchmarkSegment::Warmup,
                BenchmarkSegment::Measured,
                BenchmarkPhase::Measured { start_ns: now },
            ),
            BenchmarkPhase::Measured { start_ns } if time >= self.cooldown => (
                self.cooldown,
                BenchmarkSegment::Measured,
                BenchmarkSegment::Cooldown,
                BenchmarkPhase::Cooldown {
                    measured_start_ns: start_ns,
                    start_ns: now,
                },
            ),
            _ => return None,
        };
        tracing::info!(
            event = "benchmark_measurement_boundary",
            run_id = %self.run_id,
            at_ns = now,
            present_id = latest_present_id(),
            present_count = present_count(),
            opened = to == BenchmarkSegment::Measured,
            route_seconds = at,
            "benchmark measured window changed"
        );
        self.emit(now, BenchmarkFlightEvent::SegmentEnded { segment: from });
        self.record(
            now,
            match to {
                BenchmarkSegment::Measured => BenchmarkSessionEvent::MeasureOpened,
                BenchmarkSegment::Cooldown => BenchmarkSessionEvent::MeasureClosed,
                BenchmarkSegment::Warmup => unreachable!("warmup is the initial segment"),
            },
        );
        self.emit(now, BenchmarkFlightEvent::SegmentStarted { segment: to });
        self.phase = phase;
        Some(at)
    }
}

fn update_curtain(curtain: &AtomicBool, shown: bool, record: impl FnOnce()) {
    if curtain.swap(shown, Ordering::AcqRel) != shown {
        record();
    }
}

fn speed([x, y, z]: [f32; 3]) -> f32 {
    x.hypot(y).hypot(z)
}

fn benchmark_start(area: &Area) -> Option<([f32; 3], Pose)> {
    let player = area.player?;
    let camera = pose(&area.route, 0.0);
    (player[..2] == camera.at[..2]).then_some((player, camera))
}

fn at_destination(p: [f32; 3], to: [f32; 3]) -> bool {
    (p[0] - to[0]).hypot(p[1] - to[1]) <= ARRIVE_M
}

#[derive(Debug, PartialEq)]
enum Warmup {
    Loading,
    Displaced,
    Ready([f32; 3]),
}

fn warmup_streaming(
    ped_exists: bool,
    in_menu: bool,
    elapsed: Duration,
    destination: [f32; 3],
    loaded_position: impl FnOnce() -> Option<[f32; 3]>,
) -> Result<Warmup, &'static str> {
    if in_menu || !ped_exists {
        return Err("the player left gameplay while loading the warmup");
    }
    if elapsed >= boot_limit() {
        return Err("warmup streaming timed out");
    }
    // The title can restore the save position after acknowledging the teleport.
    Ok(match loaded_position() {
        None => Warmup::Loading,
        Some(p) if at_destination(p, destination) => Warmup::Ready(p),
        Some(_) => Warmup::Displaced,
    })
}

enum BenchmarkEnd {
    Interrupted,
    Finished { start_ns: u64, end_ns: u64 },
}

pub(crate) struct BenchmarkExit {
    hooks: BenchmarkFlightHooks,
    end: BenchmarkEnd,
    run_id: String,
}

impl BenchmarkExit {
    pub(crate) fn request(self) {
        let hooks = self.hooks;
        self.dispatch(
            hooks.accepted_presents,
            |event| hooks.emit(event),
            hooks.flush,
            || {
                jaxe_win32::psm::end_title("Benchmark flight ended");
            },
        );
    }

    fn dispatch(
        self,
        accepted_presents: impl FnOnce(u64, u64) -> u64,
        emit: impl FnOnce(BenchmarkFlightEvent),
        flush: impl FnOnce(),
        shutdown: impl FnOnce(),
    ) {
        let outcome = match self.end {
            BenchmarkEnd::Interrupted => BenchmarkRunOutcome::Interrupted,
            BenchmarkEnd::Finished { start_ns, end_ns } => {
                match accepted_presents(start_ns, end_ns) {
                    accepted_presents @ 0..=1 => {
                        BenchmarkRunOutcome::NoPresentProgress { accepted_presents }
                    }
                    _ => BenchmarkRunOutcome::Completed,
                }
            }
        };
        let event = BenchmarkFlightEvent::RunEnded { outcome };
        emit(event);
        if let Some(session) = SESSION_HOOKS.get().filter(|_| !self.run_id.is_empty()) {
            (session.event)(
                &self.run_id,
                self.hooks.now(),
                BenchmarkSessionEvent::Flight(event),
            );
            (session.stop_present_sampling)(&self.run_id);
        }
        flush();
        shutdown();
    }
}

pub(crate) struct Flight {
    course: Course,
    phase: Phase,
    benchmark: Option<Benchmark>,
}

fn benchmark_gameplay_ready(ped_exists: bool, n: &Natives<'_>) -> bool {
    ped_exists && collision_loaded(n, n.player())
}

// During initial loading the title can briefly report collision around a temporary
// player, then return to the frontend.
fn ready_for_warmup(since: &mut Option<Instant>, ready: bool, now: Instant) -> bool {
    if !ready {
        *since = None;
        return false;
    }
    now.duration_since(*since.get_or_insert(now)) >= Duration::from_secs(5)
}

fn collision_loaded(n: &Natives<'_>, ped: crate::route::Ped) -> bool {
    n.call(
        Native::HasCollisionLoadedAroundEntity,
        &mut cells(&ped),
        2,
        1,
    )
    .0[0]
        & 0xff
        != 0
}

fn native_flag(n: &Natives<'_>, native: Native) -> bool {
    n.call(native, &mut cells(&[]), 0, 1).0[0] & 0xff != 0
}

pub(super) fn screen_faded_in(n: &Natives<'_>) -> bool {
    native_flag(n, Native::IsScreenFadedIn)
}

pub(super) fn loading_screen(n: &Natives<'_>) -> bool {
    native_flag(n, Native::GetIsLoadingScreenActive)
}

pub(super) fn load_scene_active(n: &Natives<'_>) -> bool {
    native_flag(n, Native::IsLoadSceneActive)
}

/// The intro settle timer: reset whenever any of the title's intro conditions
/// is false, otherwise report whether they have held for `INTRO_SETTLE`.
fn intro_settle(
    since: Option<Instant>,
    loading: bool,
    faded_in: bool,
    load_scene: bool,
    now: Instant,
) -> (Option<Instant>, bool) {
    if loading || !faded_in || load_scene {
        return (None, false);
    }
    let since = since.unwrap_or(now);
    (Some(since), now.duration_since(since) >= INTRO_SETTLE)
}

fn label(areas: &[Area], k: usize) -> String {
    format!(
        "area {}/{} {}",
        k + 1,
        areas.len(),
        areas[k].name.as_deref().unwrap_or("the route")
    )
}

static FLIGHT: Mutex<Option<Flight>> = Mutex::new(None);

pub(crate) fn asked() -> Option<Flight> {
    let script = settings().script.as_ref()?;
    let crate::route::Route::Flight(text) = &script.route else {
        return None;
    };
    if script.benchmark_flight {
        return match (read_benchmark_route(), BENCHMARK_HOOKS.get()) {
            (Ok(route), Some(&hooks)) => Some(Flight::benchmark(route, hooks)),
            (Err(why), _) => {
                tracing::error!(%why, "benchmark startup is unavailable");
                None
            }
            (_, None) => {
                tracing::error!("benchmark startup has no evidence sink");
                None
            }
        };
    }
    let file = text.to_string();
    match text.read().and_then(|t| parse_route(&t)) {
        Ok(areas) => Some(Flight {
            course: Course::Camera { file, areas },
            phase: Phase::Wait {
                since: None,
                ticks: 0,
            },
            benchmark: None,
        }),
        Err(why) => {
            tracing::error!("camera flight: off: {file}: {why}");
            crate::route::lost(format_args!("{file}: {why}"));
            None
        }
    }
}

pub(crate) fn abort_setup() {
    if let Some(&hooks) = BENCHMARK_HOOKS.get() {
        hooks.emit(BenchmarkFlightEvent::RouteAborted);
        BenchmarkExit {
            hooks,
            end: BenchmarkEnd::Interrupted,
            run_id: String::new(),
        }
        .request();
    } else {
        jaxe_win32::psm::end_title("Benchmark flight setup failed");
    }
}

pub(crate) fn start(flight: Flight) {
    crate::script_hook::process_ms();
    match &flight.course {
        Course::Lap => tracing::info!("benchmark lap: {:.0} s", lap::seconds()),
        Course::Camera { file, areas } => {
            tracing::info!(
                "camera flight: {} areas from {file}, {} s in all",
                areas.len(),
                total(areas)
            );
        }
    }
    let mut slot = FLIGHT.lock().unwrap_or_else(|e| e.into_inner());
    if let Phase::BenchmarkStart { since, .. } = flight.phase {
        // The input poll sees the frontend before the script hook can tick.
        BENCHMARK_FRONTEND.get_or_init(|| Mutex::new(Some(BenchmarkFrontend::new(since))));
    }
    *slot = Some(flight);
}

pub(crate) fn tick(
    frame: u32,
    ped_exists: bool,
    n: &Natives<'_>,
    tick_world: bool,
) -> (bool, Option<BenchmarkExit>) {
    let Ok(mut flight) = FLIGHT.try_lock() else {
        return (true, None);
    };
    match flight.as_mut() {
        Some(flight) if !matches!(flight.phase, Phase::Done) => {
            (true, tick_world.then(|| flight.tick(frame, ped_exists, n)).flatten())
        }
        _ => (false, None),
    }
}

impl Flight {
    fn benchmark(route: BenchmarkRoute, hooks: BenchmarkFlightHooks) -> Self {
        let benchmark = Benchmark::new(&route, hooks);
        Flight {
            course: route.course,
            phase: Phase::BenchmarkStart {
                since: Instant::now(),
                ready_since: None,
            },
            benchmark: Some(benchmark),
        }
    }

    fn finish(&mut self, end: BenchmarkEnd) -> Option<BenchmarkExit> {
        self.phase = Phase::Done;
        if let Some(benchmark) = &mut self.benchmark {
            benchmark.end_focus_loss(benchmark.hooks.now());
            benchmark.set_curtain(false, "flight_ended", None);
        }
        stop_benchmark_menu_accept();
        self.benchmark.take().map(|b| BenchmarkExit {
            hooks: b.hooks,
            end,
            run_id: b.run_id,
        })
    }

    fn abort(&mut self) -> Option<BenchmarkExit> {
        if let Some(b) = &self.benchmark {
            b.emit(b.hooks.now(), BenchmarkFlightEvent::RouteAborted);
        }
        self.finish(BenchmarkEnd::Interrupted)
    }

    /// Ends a run at the end of its cooldown.
    fn complete(&mut self) -> Option<BenchmarkExit> {
        let b = self.benchmark.as_ref()?;
        let BenchmarkPhase::Cooldown { measured_start_ns, start_ns } = b.phase else {
            return self.abort();
        };
        let now = b.hooks.now();
        b.emit(now, BenchmarkFlightEvent::SegmentEnded { segment: BenchmarkSegment::Cooldown });
        b.record(now, BenchmarkSessionEvent::FlightFinished);
        self.finish(BenchmarkEnd::Finished { start_ns: measured_start_ns, end_ns: start_ns })
    }

    fn tick(&mut self, frame: u32, ped_exists: bool, n: &Natives<'_>) -> Option<BenchmarkExit> {
        let title = Title(n.title_base());
        let in_menu =
            self.benchmark.is_some() && rico::keyboard_events::capture().menu;
        match &mut self.phase {
            Phase::Done => {}
            Phase::BenchmarkStart { since, ready_since } => {
                if let Some(benchmark) = &mut self.benchmark {
                    benchmark.start_run();
                }
                let focused = jaxe_win32::window::focused();
                let gameplay = focused && benchmark_gameplay_ready(ped_exists, n);
                let ready = !in_menu && gameplay;
                if ready && ready_since.is_none() {
                    stop_benchmark_menu_accept();
                }
                if ready_for_warmup(ready_since, ready, Instant::now()) {
                    // For good: the run ends the title.
                    static CONTROL: OnceLock<BenchmarkControl> = OnceLock::new();
                    CONTROL.get_or_init(BenchmarkControl::take);
                    if matches!(self.course, Course::Lap) {
                        self.phase = Phase::Lap(lap::Run::new());
                        return None;
                    }
                    if let Some(benchmark) = &self.benchmark {
                        benchmark.set_curtain(true, "prepare_warmup", None);
                    }
                    self.teleport_to_start(frame, n, None);
                } else if since.elapsed() >= boot_limit() {
                    tracing::error!(
                        "benchmark startup: timed out waiting for gameplay or a new frontend state"
                    );
                    if let Some(benchmark) = &self.benchmark {
                        benchmark.record(
                            benchmark.hooks.now(),
                            BenchmarkSessionEvent::StartupTimedOut,
                        );
                    }
                    return self.abort();
                }
            }
            Phase::Wait { since, ticks } => {
                if !ped_exists || in_menu {
                    (*since, *ticks) = (None, 0);
                    return None;
                }
                let up = *since.get_or_insert_with(Instant::now);
                *ticks += 1;
                if up.elapsed() < AFTER || *ticks < AFTER_TICKS {
                    return None;
                }
                let Course::Camera { areas, .. } = &self.course else { unreachable!() };
                let to = areas[0]
                    .player
                    .expect("the first area has a player place");
                tracing::info!(
                    "camera flight: the player sent to x={} y={} z={}, {}",
                    to[0],
                    to[1],
                    to[2],
                    stamp(frame)
                );
                self.phase = Phase::Teleport {
                    trip: Teleport::start(n, to),
                    loading_since: None,
                };
            }
            Phase::Teleport {
                trip: tp,
                loading_since,
            } => {
                let expired = loading_since.is_some_and(|since| since.elapsed() >= boot_limit());
                let loading = self.benchmark.is_some();
                if loading && (in_menu || !ped_exists || expired) {
                    if expired {
                        tracing::error!("benchmark warmup collision streaming timed out during teleport retry");
                    }
                    if n.teleport_active() {
                        n.stop_teleport();
                    }
                    return self.abort();
                }
                let waited = tp.waited + 1;
                match tp.step(n, loading) {
                    Arrival::Under => {}
                    Arrival::Not(p) => {
                        tracing::error!(
                            "camera flight: off: the player is not at its place after {waited} ticks (at x={} y={}), {}",
                            p[0],
                            p[1],
                            stamp(frame)
                        );
                        return self.abort();
                    }
                    Arrival::There {
                        at: p,
                        was_active,
                        acknowledged,
                    } => {
                        tracing::info!(
                            "camera flight: the player arrived after {waited} ticks at x={:.1} y={:.1} z={:.1}, {}",
                            p[0],
                            p[1],
                            p[2],
                            stamp(frame)
                        );
                        if let Some(benchmark) = &self.benchmark {
                            tracing::info!(
                                event = "benchmark_teleport_completed",
                                run_id = %benchmark.run_id,
                                at_ns = benchmark.hooks.now(),
                                frame,
                                destination_xyz = ?tp.to,
                                player_xyz = ?p,
                                waited_ticks = waited,
                                teleport_was_active = was_active,
                                teleport_update_acknowledged = acknowledged,
                                "benchmark player arrived at the warmup start"
                            );
                        }
                        if loading {
                            n.request_collision(tp.to);
                            self.phase = Phase::Load {
                                since: loading_since.unwrap_or_else(Instant::now),
                                intro_since: None,
                                ready_at: None,
                            };
                        } else {
                            return self.begin_flight(frame, n, &title);
                        }
                    }
                }
            }
            Phase::Load {
                since,
                intro_since,
                ready_at,
            } => {
                let Course::Camera { areas, .. } = &self.course else { unreachable!() };
                let to = areas[0].player.expect("the first area has a player place");
                if ready_at.is_some_and(|at| at.elapsed() >= boot_limit()) {
                    tracing::error!(
                        "benchmark startup: the title's intro did not settle"
                    );
                    if let Some(b) = &self.benchmark {
                        b.record(b.hooks.now(), BenchmarkSessionEvent::StartupTimedOut);
                    }
                    return self.abort();
                }
                // Once collision is ready, the intro has its own budget:
                // passing zero keeps the collision timeout out of the wait.
                let elapsed = if ready_at.is_some() {
                    Duration::ZERO
                } else {
                    since.elapsed()
                };
                match warmup_streaming(ped_exists, in_menu, elapsed, to, || {
                    if title.streaming_focus() != 0 {
                        return None;
                    }
                    let ped = n.player();
                    collision_loaded(n, ped).then(|| n.coords(ped))
                }) {
                    Ok(Warmup::Loading) => {
                        *intro_since = None;
                    }
                    Ok(Warmup::Displaced) => {
                        *intro_since = None;
                        let started = *since;
                        tracing::warn!("benchmark player moved during streaming, retrying the warmup teleport");
                        self.teleport_to_start(frame, n, Some(started));
                    }
                    Ok(Warmup::Ready(position)) => {
                        let now = Instant::now();
                        // The intro budget starts when collision first reports
                        // ready: slow streaming must not eat into it.
                        ready_at.get_or_insert(now);
                        // The title's intro can begin after gameplay is first
                        // reported; its camera then takes the flight over.
                        // Wait for the loading screen to clear and the screen
                        // to fade in, steadily, before starting.
                        let loading = loading_screen(n);
                        let faded_in = screen_faded_in(n);
                        let load_scene = load_scene_active(n);
                        let (intro_from, settled) = intro_settle(
                            *intro_since,
                            loading,
                            faded_in,
                            load_scene,
                            now,
                        );
                        *intro_since = intro_from;
                        if !settled {
                            return None;
                        }
                        let benchmark = self.benchmark.as_ref().expect("benchmark streaming phase");
                        tracing::info!(
                            event = "benchmark_streaming_ready",
                            run_id = %benchmark.run_id,
                            at_ns = benchmark.hooks.now(),
                            frame,
                            player_xyz = ?position,
                            readiness_signal = "HAS_COLLISION_LOADED_AROUND_ENTITY",
                            collision_loaded = true,
                            loading_screen = loading,
                            screen_faded_in = faded_in,
                            load_scene_active = load_scene,
                            intro_settled = settled,
                            "benchmark warmup collision is ready"
                        );
                        return self.begin_flight(frame, n, &title);
                    }
                    Err(why) => {
                        tracing::error!(%why, "benchmark warmup streaming failed");
                        return self.abort();
                    }
                }
            }
            Phase::Lap(run) => match run.tick(n, ped_exists && !in_menu) {
                Ok(lap::Step::Preparing) => {}
                Ok(lap::Step::Started) => {
                    let b = self.benchmark.as_ref().expect("the lap is a benchmark");
                    b.emit(
                        b.hooks.now(),
                        BenchmarkFlightEvent::SegmentStarted { segment: BenchmarkSegment::Warmup },
                    );
                }
                Ok(lap::Step::Lap(time)) => {
                    let b = self.benchmark.as_mut().expect("the lap is a benchmark");
                    let now = b.hooks.now();
                    if b.advance(time as f32, now, false, jaxe_win32::window::focused()).is_some() {
                        super::stretch_end();
                        super::marker();
                    }
                    super::advance((time * 1000.0 / lap::seconds()) as u32);
                    if time >= lap::seconds() + LAP_COOLDOWN_S {
                        run.release();
                        return self.complete();
                    }
                }
                Err(why) => {
                    run.release();
                    tracing::error!("benchmark lap: stopped: {why}, {}", stamp(frame));
                    return self.abort();
                }
            },
            Phase::Fly(f) => {
                let Course::Camera { areas, .. } = &self.course else {
                    unreachable!()
                };
                let loading = self.benchmark.is_some() && benchmark_curtain_active();
                let mut t = if loading {
                    0.0
                } else {
                    f.made.elapsed().as_secs_f32()
                };
                if let Some(loss) = flight_loss(
                    ped_exists,
                    || camera_call(n, Native::DoesCamExist, f.camera, &[], 1) as u32 != 0,
                    in_menu,
                ) {
                    end(f, n, &title, ped_exists);
                    let why = match loss {
                        FlightLoss::PlayerGone => "the player's ped went away",
                        FlightLoss::CameraRemoved => {
                            if let Some(b) = &self.benchmark {
                                b.emit(b.hooks.now(), BenchmarkFlightEvent::CameraRetaken);
                            }
                            "the title removed the camera"
                        }
                        FlightLoss::MenuOpened => "the title opened its menu",
                    };
                    tracing::error!(
                        in_menu,
                        "camera flight: lost: {why} {t:.1} s in, {}",
                        stamp(frame)
                    );
                    crate::route::lost(format_args!("{why} {t:.1} s in"));
                    return self.abort();
                }
                if let Some(b) = &mut self.benchmark {
                    if title.read(f.director + RENDER_STATE) > 1 {
                        end(f, n, &title, true);
                        b.emit(b.hooks.now(), BenchmarkFlightEvent::CameraRetaken);
                        tracing::error!(
                            "camera flight: lost: the title stopped rendering the script camera, {}",
                            stamp(frame)
                        );
                        return self.abort();
                    }
                    if let Some(at) = b.advance(
                        t,
                        b.hooks.now(),
                        loading,
                        jaxe_win32::window::focused(),
                    ) {
                        f.made = Instant::now().checked_sub(Duration::from_secs_f32(at)).unwrap();
                        t = at;
                    }
                }
                while let Some(at) = mark(areas, f.marks)
                    && t >= at
                {
                    let (k, starts) = (f.marks / 2, f.marks % 2 == 0);
                    if starts || areas[k].name.is_some() {
                        super::stretch_end();
                    }
                    if f.marks == 0 {
                        tracing::info!("camera flight: start, {}", stamp(frame));
                    }
                    if areas[k].name.is_some() {
                        let at = n.coords(f.player);
                        if starts && f.moving.as_ref().is_some_and(|m| m.0 == k) {
                            tracing::warn!(
                                "camera flight: {}: the player is not at its place at the start (at x={:.1} y={:.1}), {}",
                                label(areas, k),
                                at[0],
                                at[1],
                                stamp(frame)
                            );
                        }
                        tracing::info!(
                            "camera flight: {}: {}, the player at x={:.1} y={:.1} z={:.1}, {}",
                            label(areas, k),
                            if starts { "start" } else { "done" },
                            at[0],
                            at[1],
                            at[2],
                            stamp(frame)
                        );
                    }
                    f.marks += 1;
                }
                let k = area_at(areas, t).0;
                if k != f.area {
                    f.area = k;
                    if let Some(to) = areas[k].player {
                        if let Some((j, _)) = f.moving.take() {
                            if n.teleport_active() {
                                n.stop_teleport();
                            }
                            tracing::warn!(
                                "camera flight: {}: the player's teleport was not done at the cut, {}",
                                label(areas, j),
                                stamp(frame)
                            );
                        }
                        n.freeze(f.player, false);
                        f.moving = Some((k, Teleport::start(n, to)));
                        tracing::info!(
                            "camera flight: {}: the player sent to x={} y={} z={}, {}",
                            label(areas, k),
                            to[0],
                            to[1],
                            to[2],
                            stamp(frame)
                        );
                    }
                }
                if let Some((k, tp)) = &mut f.moving {
                    let (k, waited) = (*k, tp.waited + 1);
                    match tp.step(n, false) {
                        Arrival::Under => {}
                        Arrival::There { at: p, .. } => {
                            n.freeze(f.player, true);
                            f.moving = None;
                            tracing::info!(
                                "camera flight: {}: the player arrived after {waited} ticks at x={:.1} y={:.1} z={:.1}, {}",
                                label(areas, k),
                                p[0],
                                p[1],
                                p[2],
                                stamp(frame)
                            );
                        }
                        Arrival::Not(p) => {
                            n.freeze(f.player, true);
                            f.moving = None;
                            tracing::warn!(
                                "camera flight: {}: the player is not at its place after {waited} ticks (at x={:.1} y={:.1}), {}",
                                label(areas, k),
                                p[0],
                                p[1],
                                stamp(frame)
                            );
                        }
                    }
                }
                if t >= total(areas) {
                    if let Some(b) = &mut self.benchmark
                        && matches!(b.phase, BenchmarkPhase::Cooldown { .. })
                    {
                        if !b.landed {
                            let route = &areas[0].route;
                            let last = stationary_pose(
                                route.last().expect("a parsed route has waypoints"),
                            );
                            place(n, f.camera, &last);
                            title.focus(last.at, last.velocity);
                            b.landed = true;
                            return None;
                        }
                        end(f, n, &title, true);
                        tracing::info!("camera flight: done, {}", stamp(frame));
                        return self.complete();
                    }
                    end(f, n, &title, true);
                    if areas.last().is_some_and(|a| a.name.is_none()) {
                        super::stretch_end();
                    }
                    tracing::info!(
                        "camera flight: done, retakes={}, held_back={}, {}",
                        f.retakes,
                        HELD_BACK.load(Ordering::Relaxed),
                        stamp(frame)
                    );
                    crate::route::ended(crate::route::End::Done);
                    return self.finish(BenchmarkEnd::Interrupted);
                }
                let p = flight_pose(areas, t);
                if self.benchmark.is_none() && super::VIEW.get().is_some()
                    && super::advance((t * 1000.0 / total(areas)) as u32)
                    && let Err(reason) = super::observe(n, super::Scene::Flight, Some(p.at))
                {
                    super::lost(reason);
                    return self.abort();
                }
                place(n, f.camera, &p);
                title.focus(p.at, p.velocity);
                let state = title.read(f.director + RENDER_STATE);
                if state > 1 {
                    title.render(f.director, true);
                    f.retakes += 1;
                    if f.retakes <= 5 {
                        tracing::warn!(
                            "camera flight: the title stopped rendering it (state {state}) past the guard; taken back ({}), {}",
                            f.retakes,
                            stamp(frame)
                        );
                    }
                }
                if f.logged.elapsed() >= LOG_EVERY {
                    f.logged = Instant::now();
                    tracing::info!(
                        "camera flight: t={t:.1} x={:.1} y={:.1} z={:.1} heading={:.1} pitch={:.1}, {}",
                        p.at[0],
                        p.at[1],
                        p.at[2],
                        p.heading,
                        p.pitch,
                        stamp(frame)
                    );
                }
                if loading && let Some(benchmark) = &self.benchmark {
                    f.made = Instant::now();
                    benchmark.set_curtain(false, "warmup_ready", Some((frame, p)));
                }
            }
        }
        None
    }

    fn teleport_to_start(&mut self, frame: u32, n: &Natives<'_>, loading_since: Option<Instant>) {
        let Course::Camera { areas, .. } = &self.course else { unreachable!() };
        let (to, pose) = benchmark_start(&areas[0]).expect("a certified warmup start");
        let heading = pose.heading.to_radians();
        tracing::info!(event = "benchmark_teleport_requested", frame, destination_xyz = ?to,
            heading_rad = heading, "benchmark requested teleport to the warmup start");
        self.phase = Phase::Teleport {
            trip: Teleport::with_heading(n, to, heading),
            loading_since,
        };
    }

    fn begin_flight(
        &mut self,
        frame: u32,
        n: &Natives<'_>,
        title: &Title,
    ) -> Option<BenchmarkExit> {
        match self.begin(frame, n, title) {
            Ok(flying) => {
                super::marker();
                self.phase = Phase::Fly(flying);
                if let Some(b) = &self.benchmark {
                    b.emit(
                        b.hooks.now(),
                        BenchmarkFlightEvent::SegmentStarted {
                            segment: BenchmarkSegment::Warmup,
                        },
                    );
                }
                None
            }
            Err(why) => {
                tracing::error!("camera flight: off: {why}, {}", stamp(frame));
                self.abort()
            }
        }
    }

    fn begin(&mut self, frame: u32, n: &Natives<'_>, title: &Title) -> Result<Flying, String> {
        let Course::Camera { areas, .. } = &self.course else {
            unreachable!()
        };
        let director = title.director();
        if director < 0x10000 {
            return Err(format!("no script camera director ({director:#x})"));
        }
        let allowed = title.read(title.0 + CREATE_ALLOWED) & 0xff;
        let camera = title.create(director);
        if camera < 0 {
            return Err(format!(
                "the title made no script camera (create flag {allowed}, entered past it)"
            ));
        }
        let focus_was = title.streaming_focus();
        let p = flight_pose(areas, 0.0);
        camera_call(n, Native::SetCamFov, camera, &[u64::from(FOV.to_bits())], 0);
        place(n, camera, &p);
        camera_call(n, Native::SetCamActive, camera, &[1], 0);
        HELD_BACK.store(0, Ordering::Relaxed);
        GUARDED.store(director, Ordering::Release);
        title.render(director, true);
        title.focus(p.at, p.velocity);
        let player = n.player();
        n.set_clock(BENCHMARK_CLOCK.0, BENCHMARK_CLOCK.1);
        n.set_weather(crate::route::downtown::joaat(BENCHMARK_WEATHER.as_bytes()));
        n.max_wanted_level(BENCHMARK_MAX_WANTED_LEVEL);
        n.invincible(player, BENCHMARK_INVINCIBLE);
        if let Some(benchmark) = &self.benchmark {
            tracing::info!(
                event = "benchmark_launch_conditions",
                run_id = %benchmark.run_id,
                at_ns = benchmark.hooks.now(),
                clock = %format_args!("{:02}:{:02}:00", BENCHMARK_CLOCK.0, BENCHMARK_CLOCK.1),
                weather = BENCHMARK_WEATHER,
                max_wanted_level = BENCHMARK_MAX_WANTED_LEVEL,
                invincible = BENCHMARK_INVINCIBLE,
                "benchmark applied fixed launch conditions"
            );
        }
        n.freeze(player, true);
        tracing::info!(
            "camera flight: camera {camera} at {} (create flag {allowed}, focus mode was {focus_was}), the player frozen; {}",
            areas[0]
                .name
                .as_deref()
                .unwrap_or(&areas[0].route[0].name),
            stamp(frame)
        );
        let now = Instant::now();
        Ok(Flying {
            camera,
            director,
            player,
            made: now,
            marks: 0,
            area: 0,
            moving: None,
            retakes: 0,
            logged: now,
        })
    }
}

fn end(f: &Flying, n: &Natives<'_>, title: &Title, player: bool) {
    disarm();
    title.render(f.director, false);
    title.destroy(f.director, f.camera);
    title.clear_focus();
    if player {
        if f.moving.is_some() && n.teleport_active() {
            n.stop_teleport();
        }
        n.freeze(f.player, false);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn input_poll_accepts_once_per_focused_frontend_entry() {
        let start = Instant::now();
        let mut frontend = BenchmarkFrontend::new(start);
        let ms = Duration::from_millis;
        let released = ms(30) + ACCEPT_PULSE;
        let cases = [
            ("boot", ms(10), false, true, false),
            ("unfocused prompt", ms(20), true, false, false),
            ("prompt gains focus", ms(30), true, true, true),
            ("keypress still held", ms(40), true, true, true),
            ("keypress released", released, true, true, false),
            ("same prompt", released + ms(10), true, true, false),
            ("left prompt", released + ms(20), false, true, false),
            ("new prompt", released + ms(30), true, true, true),
            ("prompt loses focus", released + ms(40), true, false, false),
            (
                "same prompt regains focus",
                released + ms(50),
                true,
                true,
                false,
            ),
            ("left second prompt", released + ms(60), false, true, false),
            ("third prompt", released + ms(70), true, true, true),
            (
                "prompt leaves during press",
                released + ms(80),
                false,
                true,
                false,
            ),
            ("startup expired", BENCHMARK_BOOT_LIMIT, true, true, false),
        ];
        for (case, elapsed, in_menu, focused, accept) in cases {
            assert_eq!(
                frontend.accept(start + elapsed, in_menu, focused),
                accept,
                "{case}"
            );
        }
    }

    #[test]
    fn first_sample_uses_the_moving_warmup_tangent() {
        let route = parse_route("player 0 0 0\na 1 2 3 0 0 0\nb 5 8 11 0 0 2").unwrap();
        let first = flight_pose(&route, 0.0);
        assert_eq!(first.at, [1.0, 2.0, 3.0]);
        assert_eq!(first.velocity, [2.0, 3.0, 4.0]);
        assert_eq!(speed(first.velocity), 2.0_f32.hypot(3.0).hypot(4.0));
    }

    #[test]
    fn teleport_uses_the_player_spawn_beneath_the_warmup_camera() {
        let mut areas = parse_route("player 1 2 0\na 1 2 3 0 0 0\nb 5 8 11 0 0 2").unwrap();
        let (destination, camera) = benchmark_start(&areas[0]).unwrap();
        assert_eq!(destination, [1.0, 2.0, 0.0]);
        assert_eq!(camera.at, [1.0, 2.0, 3.0]);
        areas[0].player = Some([5.0, 2.0, 0.0]);
        assert!(benchmark_start(&areas[0]).is_none());
    }

    #[test]
    fn curtain_records_only_changes_and_keeps_measurement_closed() {
        let curtain = AtomicBool::new(false);
        let mut edges = Vec::new();
        for shown in [false, true, true, false, false] {
            update_curtain(&curtain, shown, || {
                edges.push(curtain.load(Ordering::Acquire))
            });
        }
        assert_eq!(edges, [true, false]);

        let mut benchmark = benchmark_flight().benchmark.unwrap();
        let mut recorded = Vec::new();
        for now in [10, 20, 30] {
            recorded.push(benchmark.advance(99.0, now, true, true));
        }
        assert_eq!(recorded, [None; 3]);
        assert!(matches!(benchmark.phase, BenchmarkPhase::Warmup));
    }

    #[test]
    fn warmup_requires_collision_readiness_while_gameplay_is_available() {
        let now = Duration::ZERO;
        let to = [275.57, 211.60, 2.36];
        let saved = [-2352.71, -5522.37, 7.05];
        let landed = [275.6, 211.6, 3.4];
        assert_eq!(warmup_streaming(true, false, now, to, || None), Ok(Warmup::Loading));
        assert_eq!(warmup_streaming(true, false, now, to, || Some(saved)), Ok(Warmup::Displaced));
        assert_eq!(warmup_streaming(true, false, now, to, || Some(landed)), Ok(Warmup::Ready(landed)));
        assert!(warmup_streaming(false, false, now, to, || unreachable!()).is_err());
        assert!(warmup_streaming(true, true, now, to, || unreachable!()).is_err());
        assert!(warmup_streaming(true, false, BENCHMARK_BOOT_LIMIT, to, || unreachable!()).is_err());
    }

    #[test]
    fn the_intro_settle_restarts_when_any_condition_drops() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        // (timer, loading, faded_in, load_scene, now, expected timer, settled)
        let cases = [
            (None, false, true, false, 0, Some(0), false),
            (Some(0), false, true, false, 2_999, Some(0), false),
            (Some(0), false, true, false, 3_000, Some(0), true),
            (Some(0), true, true, false, 2_000, None, false),
            (Some(0), false, false, false, 2_000, None, false),
            (Some(0), false, true, true, 2_000, None, false),
            // A condition clearing after the window still restarts it.
            (Some(0), true, true, false, 5_000, None, false),
            // Ready -> not ready -> ready restarts the window.
            (None, false, true, false, 1_000, Some(1_000), false),
            (Some(1_000), false, true, false, 3_999, Some(1_000), false),
            (Some(1_000), false, true, false, 4_000, Some(1_000), true),
        ];
        for (i, (timer, loading, faded_in, load_scene, now, want_timer, want_settled)) in
            cases.into_iter().enumerate()
        {
            let got = intro_settle(
                timer.map(at),
                loading,
                faded_in,
                load_scene,
                at(now),
            );
            assert_eq!(
                got,
                (want_timer.map(at), want_settled),
                "case {i}: timer {timer:?}, loading {loading}, faded_in {faded_in}, load_scene {load_scene} at {now} ms"
            );
        }
    }

    #[test]
    fn benchmark_start_ignores_transient_gameplay_during_loading() {
        let start = Instant::now();
        let mut since = None;
        let mut ready = |secs, state| ready_for_warmup(&mut since, state, start + Duration::from_secs(secs));
        assert!(!ready(0, true));
        assert!(!ready(3, false));
        assert!(!ready(6, true));
        assert!(ready(11, true));
    }

    #[test]
    fn benchmark_teleport_waits_for_the_engine_even_at_the_destination() {
        struct AtDestination {
            active: std::cell::Cell<bool>,
            done: std::cell::Cell<u32>,
        }

        impl World for AtDestination {
            fn player(&self) -> crate::route::Ped {
                [1, 2]
            }
            fn coords(&self, _: crate::route::Ped) -> [f32; 3] {
                [1.0, 2.0, 0.0]
            }
            fn freeze(&self, _: crate::route::Ped, _: bool) {
                unreachable!()
            }
            fn request_collision(&self, _: [f32; 3]) {
                unreachable!()
            }
            fn max_wanted_level(&self, _: i32) {
                unreachable!()
            }
            fn invincible(&self, _: crate::route::Ped, _: bool) {
                unreachable!()
            }
            fn teleport_active(&self) -> bool {
                self.active.get()
            }
            fn teleport_done(&self) -> bool {
                self.done.set(self.done.get() + 1);
                true
            }
            fn stop_teleport(&self) {
                self.active.set(false);
            }
        }

        let world = AtDestination {
            active: true.into(),
            done: 0.into(),
        };
        let mut teleport = Teleport::start(&world, [1.0, 2.0, 0.0]);
        teleport.waited = 2;
        assert!(matches!(teleport.step(&world, true), Arrival::Under));
        assert_eq!(world.done.get(), 0);
        world.active.set(false);
        assert!(matches!(
            teleport.step(&world, true),
            Arrival::There {
                at: [1.0, 2.0, 0.0],
                was_active: false,
                acknowledged: true
            }
        ));
        world.active.set(true);
        teleport.waited = TELEPORT_MAX_TICKS - 1;
        assert!(matches!(teleport.step(&world, true), Arrival::Under));
        teleport.since = Instant::now().checked_sub(TELEPORT_MAX_WAIT).unwrap();
        assert!(matches!(teleport.step(&world, true), Arrival::Not(_)));
        assert_eq!(world.done.get(), 1);
    }

    #[test]
    fn a_session_without_a_route_runs_the_lap() {
        let route = "player 0 0 0\na 0 0 0 0 0 0\nmeasured 100 0 0 0 0 3\ncooldown 500 0 0 0 0 12\nb 600 0 0 0 0 3";
        let dir = tempfile::tempdir().unwrap();
        let route_path = dir.path().join("route.txt");
        std::fs::write(&route_path, route).unwrap();
        let session = |route_path| SessionView { session_id: "fixture".into(), route_path, runs: Vec::new() };

        let camera = benchmark_route(session(route_path)).unwrap();
        assert!(matches!(camera.course, Course::Camera { .. }));
        assert_eq!(camera.hash, benchmark_route_hash(route.as_bytes()));

        let lap = benchmark_route(session(Default::default())).unwrap();
        assert!(matches!(lap.course, Course::Lap));
        assert_eq!(lap.hash, builtin_benchmark_route_hash());
        assert_eq!((lap.window.start, lap.window.end.round()), (5.0, 235.0));
    }

    #[test]
    fn marker_crossings_open_and_close_the_measured_window_once_while_unfocused() {
        static EVENTS: Mutex<Vec<(u64, BenchmarkFlightEvent)>> = Mutex::new(Vec::new());
        let mut benchmark = benchmark_flight().benchmark.unwrap();
        benchmark.hooks.event = |at, event| EVENTS.lock().unwrap().push((at, event));
        assert_eq!(benchmark.advance(0.9, 10, false, false), None);
        assert_eq!(benchmark.advance(1.0, 20, false, false), Some(1.0));
        assert_eq!(benchmark.advance(1.0, 25, false, false), None);
        assert_eq!(benchmark.advance(2.1, 30, false, false), Some(2.0));
        assert_eq!(benchmark.unfocused_since_ns, Some(10));
        assert_eq!(benchmark.advance(9.0, 40, false, true), None);
        assert_eq!(benchmark.unfocused_since_ns, None);
        assert!(matches!(
            benchmark.phase,
            BenchmarkPhase::Cooldown {
                measured_start_ns: 20,
                start_ns: 30,
            }
        ));
        assert_eq!(
            *EVENTS.lock().unwrap(),
            [
                (
                    20,
                    BenchmarkFlightEvent::SegmentEnded {
                        segment: BenchmarkSegment::Warmup
                    }
                ),
                (
                    20,
                    BenchmarkFlightEvent::SegmentStarted {
                        segment: BenchmarkSegment::Measured
                    }
                ),
                (
                    30,
                    BenchmarkFlightEvent::SegmentEnded {
                        segment: BenchmarkSegment::Measured
                    }
                ),
                (
                    30,
                    BenchmarkFlightEvent::SegmentStarted {
                        segment: BenchmarkSegment::Cooldown
                    }
                ),
            ]
        );
    }

    fn benchmark_flight() -> Flight {
        Flight {
            course: Course::Camera {
                file: String::new(),
                areas: Vec::new(),
            },
            phase: Phase::Wait {
                since: None,
                ticks: 0,
            },
            benchmark: Some(Benchmark {
                hooks: BenchmarkFlightHooks {
                    boot_limit: BENCHMARK_BOOT_LIMIT,
                    origin_ns: 0,
                    route_hash: |_| unreachable!(),
                    event: |_, event| assert_eq!(event, BenchmarkFlightEvent::RouteAborted),
                    accepted_presents: |_, _| unreachable!(),
                    flush: || unreachable!(),
                },
                phase: BenchmarkPhase::Warmup,
                measured: 1.0,
                cooldown: 2.0,
                landed: false,
                run_id: "fixture-1".into(),
                started: false,
                unfocused_since_ns: None,
            }),
        }
    }

    #[test]
    fn the_route_ends_when_the_player_or_camera_disappears_or_the_menu_opens() {
        for (ped, camera, in_menu, want) in [
            (true, true, false, None),
            (false, true, false, Some(FlightLoss::PlayerGone)),
            (true, false, false, Some(FlightLoss::CameraRemoved)),
            (true, true, true, Some(FlightLoss::MenuOpened)),
        ] {
            assert_eq!(flight_loss(ped, || camera, in_menu), want);
        }
    }

    #[test]
    fn a_run_ends_the_title_once_its_evidence_is_flushed() {
        for (samples, expected) in [
            (None, BenchmarkRunOutcome::Interrupted),
            (
                Some(0),
                BenchmarkRunOutcome::NoPresentProgress {
                    accepted_presents: 0,
                },
            ),
            (
                Some(1),
                BenchmarkRunOutcome::NoPresentProgress {
                    accepted_presents: 1,
                },
            ),
            (Some(2), BenchmarkRunOutcome::Completed),
        ] {
            let mut flight = benchmark_flight();
            let calls = RefCell::new(Vec::new());
            let exit = match samples {
                None => flight.abort(),
                Some(_) => flight.finish(BenchmarkEnd::Finished {
                    start_ns: 15,
                    end_ns: 30,
                }),
            }
            .expect("the benchmark must publish its terminal event");
            exit.dispatch(
                |start_ns, end_ns| {
                    assert_eq!((start_ns, end_ns), (15, 30));
                    samples.expect("an aborted flight cannot look for measured presents")
                },
                |event| calls.borrow_mut().push(format!("{event:?}")),
                || calls.borrow_mut().push("flush".into()),
                || calls.borrow_mut().push("end".into()),
            );
            assert!(matches!(flight.phase, Phase::Done));
            assert!(
                flight.abort().is_none(),
                "later ticks must not request another exit"
            );
            assert_eq!(
                calls.into_inner(),
                [format!("{:?}", BenchmarkFlightEvent::RunEnded { outcome: expected }), "flush".into(), "end".into()]
            );
        }
    }
}
