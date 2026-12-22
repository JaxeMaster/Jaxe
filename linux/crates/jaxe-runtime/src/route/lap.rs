//! The benchmark lap, the one the Windows build runs: at noon a camera of its own flies once round a loop of streets
//! at 20 m/s of real time, 6 m up, and the title streams and fills what is around it. The player stays where the save
//! has them, so nothing on the way can stop the lap.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use jaxe_mod::input::Pad;
use jaxe_probe::Mutex;

use super::flight::{CLEAR_FOCUS, FOCUS, Float4, load_scene_active, loading_screen, screen_faded_in};
use crate::script_hook::{Natives, rendered_camera};
use jaxe_loader::{detour, title_read};
use jaxe_mod::title::PLAYER_PED;

type Point = [f32; 3];

/// It ends where it starts.
const ROUTE: [Point; 7] = [
    [-690.2, 170.8, 3.7],
    [-709.2, 514.6, 4.1],
    [-747.0, 1199.0, 4.0],
    [-150.0, 1200.0, 4.0],
    [-150.0, -600.0, 4.0],
    [-650.0, -600.0, 4.0],
    [-690.2, 170.8, 3.7],
];
const SPEED_MPS: f64 = 20.0;
const LAP_UP_M: f32 = 6.0;
const PITCH_DEG: f32 = -8.0;
const FOV_DEG: f32 = 60.0;
/// The camera turns from this far before a corner to this far after it.
const TURN_M: f64 = 12.0;
/// Into the lap: nothing is measured before.
pub(super) const MEASURED_FROM_S: f64 = 5.0;

const WAIT_LIMIT: Duration = Duration::from_secs(120);
const STEADY: Duration = Duration::from_secs(8);
const SETTLE: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(100);
const LOG_EVERY: Duration = Duration::from_secs(30);

/// The player this far from where the lap found them is a death or a respawn.
const DEATH_M: f32 = 50.0;
/// The drawn camera may be this many frames behind.
const POSES: usize = 24;

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// During the lap the title reads a pad at rest in place of the player's own.
pub fn driver_pad() -> Option<Pad> {
    ACTIVE.load(Ordering::Acquire).then(Pad::default)
}

/// The vertical field of view of the last frame the title gave its upscaler, in degrees; 0 before one.
static DRAWN_FOV: AtomicU32 = AtomicU32::new(0);

pub fn drew(fov_radians: f32) {
    DRAWN_FOV.store(fov_radians.to_degrees().to_bits(), Ordering::Relaxed);
}

/// As the Windows build's lap log has it, so that results from both can be told to be of one route.
pub(super) fn hash() -> String {
    let points = &ROUTE[..ROUTE.len() - 1];
    let text: Vec<String> = points.iter().map(|[x, y, z]| format!("{x} {y} {z}")).collect();
    blake3::hash(format!("camera-v2|{}|{LAP_UP_M}", text.join(" ")).as_bytes()).to_hex().to_string()
}

fn distance(a: Point, b: Point) -> f32 {
    (b[0] - a[0]).hypot(b[1] - a[1]).hypot(b[2] - a[2])
}

fn dot(a: Point, b: Point) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn leg([a, b]: [Point; 2]) -> f64 {
    (0..3).map(|i| (f64::from(b[i]) - f64::from(a[i])).powi(2)).sum::<f64>().sqrt()
}

fn length() -> f64 {
    ROUTE.array_windows().copied().map(leg).sum()
}

pub(super) fn seconds() -> f64 {
    length() / SPEED_MPS
}

/// Where the route is after `d` metres, and the way it goes there: radians, 0 along +y, positive to the left.
fn along(mut d: f64) -> (Point, f32) {
    let last = ROUTE.len() - 2;
    for (i, &[a, b]) in ROUTE.array_windows().enumerate() {
        let long = leg([a, b]);
        if d < long || i == last {
            let t = (d / long).clamp(0.0, 1.0);
            let at = std::array::from_fn(|k| (f64::from(a[k]) + (f64::from(b[k]) - f64::from(a[k])) * t) as f32);
            return (at, (a[0] - b[0]).atan2(b[1] - a[1]));
        }
        d -= long;
    }
    unreachable!("the route has a last leg")
}

#[derive(Clone, Copy)]
struct Pose {
    at: Point,
    right: Point,
    forward: Point,
    up: Point,
}

impl Pose {
    /// Whether a camera at `eye`, looking `forward`, shows this pose.
    fn accepts(&self, eye: Point, forward: Point, fov: f32) -> bool {
        distance(self.at, eye) < 0.25
            && (dot(forward, forward) - 1.0).abs() < 0.001
            && dot(self.forward, forward) > 2f32.to_radians().cos()
            && (fov - FOV_DEG).abs() < 0.5
    }
}

fn pose(d: f64) -> Pose {
    let round = |d: f64| along(d.rem_euclid(length()));
    let ([x, y, z], straight) = round(d);
    let ((a, _), (b, _)) = (round(d - TURN_M), round(d + TURN_M));
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let heading = if dx.hypot(dy) > 0.01 { (-dx).atan2(dy) } else { straight };
    let ((s, c), (dip, level)) = (heading.sin_cos(), PITCH_DEG.to_radians().sin_cos());
    Pose {
        at: [x, y, z + LAP_UP_M],
        right: [c, s, 0.0],
        forward: [-s * level, c * level, dip],
        up: [s * dip, -c * dip, level],
    }
}

// The title 1.0.2.1 only, as every address in `script_hook.rs`.

/// The main loop's call of the frame update.
const FRAME_CALL: usize = 0x53e_c03b;
const FRAME_CALL_BYTES: [u8; 5] = [0xe8, 0xe0, 0x65, 0x42, 0xfb];
const FRAME_UPDATE: usize = 0x81_2620;
/// Builds a viewport from the camera frame in its first argument: a `Matrix`, and the field of view at `FRAME_FOV`.
const VIEWPORT: usize = 0x4a2_47e0;
const VIEWPORT_HEAD: [u8; 5] = [0x41, 0x56, 0x56, 0x57, 0x53];
const FRAME_FOV: usize = 0x50;
/// The camera frame the title's own code asks about, how far the camera moved in the frame, and its speed.
const CAMERA: usize = 0xa02_cf40;
const CAMERA_MOVED: usize = 0x98c_1460;
const CAMERA_SPEED: usize = 0x9e5_8200;
/// Where people and traffic are made: a place, a speed and a priority. A lower priority than the last is ignored.
const POPULATION: usize = 0x275_ff90;
const CLEAR_POPULATION: usize = 0x275_ffc0;
const POPULATION_PRIORITY: i32 = 3;
const FASTEST_MPS: f32 = 250.0;
/// Hours, minutes and seconds, an `i32` each, and the milliseconds that a minute takes: 0 stops the clock.
const CLOCK: usize = 0xab5_cdd0;
const CLOCK_INTERVAL: usize = 0x7f0_28e4;
/// An entity's right, forward and up vectors, 16 bytes each, and its position (`pack`).
const ENTITY_MATRIX: usize = 0x40;
const CELL_M: f64 = 32.0;

pub(crate) const SITES: [(&str, usize, &[u8]); 3] = [
    (
        "Viewport_Build",
        VIEWPORT,
        &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x48, 0xc5, 0xf8, 0x29, 0x74, 0x24, 0x30, 0x4c],
    ),
    ("Population_SetFocus", POPULATION, &[0x44, 0x39, 0x05, 0xd9, 0x6f, 0x3f, 0x08, 0x7f, 0x1f]),
    ("Population_ClearFocus", CLEAR_POPULATION, &[0x39, 0x0d, 0xaa, 0x6f, 0x3f, 0x08, 0x75, 0x0a]),
];

/// x and y as whole cells of 32 m, an `i16` each, and what is left; z as it is.
fn pack([x, y, z]: Point) -> [u8; 16] {
    let split = |w: f32| {
        let cell = (f64::from(w) / CELL_M).trunc();
        ((f64::from(w) - CELL_M * cell) as f32, cell as i16)
    };
    let ((x, cell_x), (y, cell_y)) = (split(x), split(y));
    let mut packed = [0; 16];
    packed[..4].copy_from_slice(&x.to_le_bytes());
    packed[4..8].copy_from_slice(&y.to_le_bytes());
    packed[8..12].copy_from_slice(&z.to_le_bytes());
    packed[12..14].copy_from_slice(&cell_x.to_le_bytes());
    packed[14..].copy_from_slice(&cell_y.to_le_bytes());
    packed
}

/// Three vectors of 16 bytes and a position (`pack`): how an entity and a camera frame both start.
#[derive(Clone, Copy)]
#[repr(C, align(16))]
struct Matrix([u8; 0x40]);

impl Matrix {
    fn of(pose: &Pose) -> Self {
        let mut bytes = [0; 0x40];
        for (row, vector) in [pose.right, pose.forward, pose.up].iter().enumerate() {
            for (i, value) in vector.iter().enumerate() {
                bytes[0x10 * row + 4 * i..][..4].copy_from_slice(&value.to_le_bytes());
            }
        }
        bytes[0x30..].copy_from_slice(&pack(pose.at));
        Self(bytes)
    }

    fn vector(&self, row: usize) -> Point {
        std::array::from_fn(|i| {
            let at = 0x10 * row + 4 * i;
            f32::from_le_bytes(self.0[at..at + 4].try_into().expect("four bytes"))
        })
    }

    fn position(&self) -> Point {
        let [x, y, z] = self.vector(3);
        let whole = |at: usize| CELL_M * f64::from(i16::from_le_bytes([self.0[at], self.0[at + 1]]));
        [(f64::from(x) + whole(0x3c)) as f32, (f64::from(y) + whole(0x3e)) as f32, z]
    }

    /// Three unit vectors at right angles and a place in the world: the bytes are an entity's.
    fn plausible(&self) -> bool {
        let rows = [0, 1, 2].map(|row| self.vector(row));
        let [x, y, z] = self.position();
        rows.iter().all(|&row| (dot(row, row).sqrt() - 1.0).abs() <= 0.1)
            && [(0, 1), (0, 2), (1, 2)].iter().all(|&(a, b)| dot(rows[a], rows[b]).abs() <= 0.1)
            && x.abs() <= 20_000.0
            && y.abs() <= 20_000.0
            && z.abs() <= 3_000.0
    }
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static UPDATE_AT: AtomicUsize = AtomicUsize::new(0);
static VIEWPORT_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The player's entity and its matrix.
fn player() -> Result<(usize, Matrix), String> {
    let mut bytes = [0; 8];
    let entity = title_read::read((BASE.load(Ordering::Relaxed) + PLAYER_PED) as u64, &mut bytes)
        .then(|| usize::from_le_bytes(bytes))
        .filter(|&entity| entity != 0 && entity.is_multiple_of(8))
        .ok_or("there is no player")?;
    let mut matrix = Matrix([0; 0x40]);
    if !title_read::read((entity + ENTITY_MATRIX) as u64, &mut matrix.0) || !matrix.plausible() {
        return Err(format!("the player at {entity:#x} is not as the title 1.0.2.1 has it"));
    }
    Ok((entity, matrix))
}

/// Noon, and it stays noon.
fn stop_clock() {
    let base = BASE.load(Ordering::Relaxed);
    let mut noon = [0; 12];
    noon[0] = 12;
    if !title_read::write(base + CLOCK, &noon) || !title_read::write(base + CLOCK_INTERVAL, &[0; 4]) {
        tracing::warn!("benchmark lap: the clock could not be set");
    }
}

fn float4([x, y, z]: Point) -> Float4 {
    Float4([x, y, z, 0.0])
}

/// What the title gets for one frame in place of its own camera.
#[derive(Clone, Copy)]
struct Shot {
    matrix: Matrix,
    at: Point,
    /// Since the frame before, in metres and in metres a second.
    moved: Point,
    speed: Point,
}

impl Shot {
    /// The rest of the camera frame (the lens, the clip planes) stays the title's.
    ///
    /// # Safety
    /// `frame` is a writable camera frame of the title, 16-byte aligned.
    unsafe fn write(&self, frame: usize) {
        // SAFETY: the caller's promise.
        unsafe {
            (frame as *mut Matrix).write_volatile(self.matrix);
            ((frame + FRAME_FOV) as *mut f32).write_volatile(FOV_DEG);
        }
    }

    /// Draws from here, and has the title stream and fill the world around it.
    ///
    /// # Safety
    /// As [`Shot::write`], and the title at `base` is the one [`install`] was given.
    unsafe fn take(&self, base: usize, frame: usize) {
        // SAFETY: the caller's promise; SITES and flight's own list checked the functions, which only store what
        // they are given, and the globals lie in the title's `.data`.
        unsafe {
            self.write(frame);
            self.write(base + CAMERA);
            ((base + CAMERA_MOVED) as *mut Float4).write_volatile(float4(self.moved));
            ((base + CAMERA_SPEED) as *mut Float4).write_volatile(float4(self.speed));
            let focus: extern "win64" fn(*const Float4, *const Float4) = std::mem::transmute(base + FOCUS);
            let populate: extern "win64" fn(*const Float4, *const Float4, i32) =
                std::mem::transmute(base + POPULATION);
            let (at, speed) = (float4(self.at), float4(self.speed));
            focus(&at, &speed);
            populate(&at, &speed, POPULATION_PRIORITY);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Order {
    None,
    /// The camera stands at the start.
    Hold,
    Lap,
}

/// What the script tick asks of the title's frame boundary, and what came of it.
struct Shared {
    order: Order,
    /// The player's entity and place when the camera left them.
    player: Option<(usize, Point)>,
    began: Option<Instant>,
    aimed: Option<Instant>,
    shot: Option<Shot>,
    /// The last poses, the newest at the end.
    poses: VecDeque<Pose>,
    frames: u64,
    drawn: u64,
    most_moved: f32,
    failed: Option<String>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared::new());

fn shared() -> jaxe_probe::MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    const fn new() -> Self {
        Self {
            order: Order::None,
            player: None,
            began: None,
            aimed: None,
            shot: None,
            poses: VecDeque::new(),
            frames: 0,
            drawn: 0,
            most_moved: 0.0,
            failed: None,
        }
    }

    fn step(&mut self, now: Instant) -> Result<(), String> {
        if self.order == Order::None {
            return Ok(());
        }
        let (entity, matrix) = player()?;
        let at = matrix.position();
        let (was, from) = *self.player.get_or_insert_with(|| {
            stop_clock();
            (entity, at)
        });
        if entity != was {
            return Err("the title replaced the player: a death or a load".into());
        }
        let moved = distance(at, from);
        self.most_moved = self.most_moved.max(moved);
        if moved > DEATH_M {
            return Err(format!("the player is {moved:.0} m from where they were: a death or a respawn"));
        }
        let mut d = 0.0;
        if self.order == Order::Lap {
            self.frames += 1;
            let began = *self.began.get_or_insert(now);
            d = (SPEED_MPS * now.duration_since(began).as_secs_f64()).min(length());
        }
        self.aim(pose(d), now);
        Ok(())
    }

    fn aim(&mut self, pose: Pose, now: Instant) {
        let moved = self.poses.back().map_or([0.0; 3], |last| std::array::from_fn(|i| pose.at[i] - last.at[i]));
        let elapsed = self.aimed.map_or(0.0, |then| now.duration_since(then).as_secs_f32()).max(0.0001);
        self.shot = Some(Shot {
            matrix: Matrix::of(&pose),
            at: pose.at,
            moved,
            speed: moved.map(|m| (m / elapsed).clamp(-FASTEST_MPS, FASTEST_MPS)),
        });
        self.aimed = Some(now);
        if self.poses.len() == POSES {
            self.poses.pop_front();
        }
        self.poses.push_back(pose);
    }

    fn accepts(&self, eye: Point, forward: Point, fov: f32) -> bool {
        self.drawn > 0 && self.poses.iter().any(|pose| pose.accepts(eye, forward, fov))
    }
}

/// Runs on the title's main thread before each frame update.
extern "win64" fn boundary() {
    let mut shared = shared();
    if let Err(why) = shared.step(Instant::now()) {
        shared.order = Order::None;
        shared.failed = Some(why);
    }
}

/// In place of the frame update: `boundary`, then the update with the registers it was called with.
#[unsafe(naked)]
unsafe extern "win64" fn boundary_entry() {
    core::arch::naked_asm!(
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "sub rsp, 0x28",
        "call {boundary}",
        "add rsp, 0x28",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "jmp qword ptr [rip + {update}]",
        boundary = sym boundary,
        update = sym UPDATE_AT,
    )
}

/// In place of the viewport's build, which takes the camera frame, two objects and nothing else.
extern "win64" fn viewport(frame: usize, b: usize, c: usize, d: usize) -> usize {
    {
        // Held over the calls: the lap's end must not come between them.
        let mut shared = shared();
        if let Some(shot) = shared.shot
            && frame != 0
            && frame.is_multiple_of(16)
        {
            // SAFETY: the title is about to build a viewport from this frame.
            unsafe { shot.take(BASE.load(Ordering::Relaxed), frame) };
            shared.drawn += 1;
        }
    }
    // SAFETY: the function as it was, stored by the detour before it went in.
    let original: extern "win64" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(VIEWPORT_ORIGINAL.load(Ordering::Acquire)) };
    original(frame, b, c, d)
}

/// # Safety
/// The title 1.0.2.1 is mapped at `base`, SITES matched, and no title thread runs yet.
pub(crate) unsafe fn install(base: usize) -> Result<(), detour::DetourError> {
    BASE.store(base, Ordering::Relaxed);
    UPDATE_AT.store(base + FRAME_UPDATE, Ordering::Relaxed);
    // SAFETY: the caller's promise; `boundary_entry` keeps the call's arguments and stack for the update, and the
    // viewport's first five bytes are four pushes.
    unsafe {
        detour::call_site(base + FRAME_CALL, &FRAME_CALL_BYTES, boundary_entry as *const () as usize)?;
        detour::detour(
            base + VIEWPORT,
            &VIEWPORT_HEAD,
            &[],
            viewport as *const () as usize,
            &VIEWPORT_ORIGINAL,
        )
    }
}

/// Whether what was drawn is the lap: every look finds one of the camera's last poses, and it moves.
#[derive(Default, Debug)]
struct ViewCheck {
    looks: u32,
    near: u32,
    wrong: u32,
    anchor: Option<(Point, Point)>,
    stalled: bool,
}

impl ViewCheck {
    fn observe(&mut self, at: Point, eye: Option<Point>, accepted: bool) {
        self.looks += 1;
        let Some(eye) = eye else { return };
        self.wrong += u32::from(!accepted);
        if distance(eye, at) <= 50.0 {
            self.near += 1;
        }
        let (from, was) = *self.anchor.get_or_insert((at, eye));
        if distance(at, from) >= 25.0 {
            self.stalled |= distance(eye, was) < 1.0;
            self.anchor = Some((at, eye));
        }
    }

    fn valid(&self) -> bool {
        self.wrong == 0 && self.looks >= 10 && self.near * 10 >= self.looks * 9 && !self.stalled
    }
}

enum Stage {
    /// Until gameplay has been on screen for a while, with nothing loading.
    Wait,
    /// The surroundings of the start stream in.
    Settle,
    Lap,
}

pub(super) enum Step {
    Preparing,
    Started,
    /// Seconds into the lap.
    Lap(f64),
}

pub(super) struct Run {
    began: Instant,
    stage: Stage,
    since: Instant,
    started: bool,
    looked: Instant,
    told: Instant,
    view: ViewCheck,
}

impl Run {
    pub(super) fn new() -> Self {
        let now = Instant::now();
        ACTIVE.store(true, Ordering::Release);
        Self {
            began: now,
            stage: Stage::Wait,
            since: now,
            started: false,
            looked: now,
            told: now,
            view: ViewCheck::default(),
        }
    }

    fn enter(&mut self, stage: Stage, order: Order, now: Instant) {
        self.stage = stage;
        self.since = now;
        shared().order = order;
    }

    pub(super) fn tick(&mut self, n: &Natives<'_>, playing: bool) -> Result<Step, String> {
        let now = Instant::now();
        let waited = now - self.since;
        if let Some(why) = shared().failed.take() {
            return Err(why);
        }
        if !playing && !matches!(self.stage, Stage::Wait) {
            return Err("the player left gameplay".into());
        }
        match self.stage {
            Stage::Wait => {
                if now - self.began >= WAIT_LIMIT {
                    return Err("the title did not settle in gameplay".into());
                }
                if !playing || loading_screen(n) || !screen_faded_in(n) || load_scene_active(n) {
                    self.since = now;
                } else if waited >= STEADY {
                    tracing::info!("benchmark lap: the camera is at the start, settling for {} s", SETTLE.as_secs());
                    self.enter(Stage::Settle, Order::Hold, now);
                }
            }
            Stage::Settle if waited >= SETTLE => self.enter(Stage::Lap, Order::Lap, now),
            Stage::Settle => {}
            Stage::Lap => {
                let Some(began) = shared().began else { return Ok(Step::Preparing) };
                let time = now.saturating_duration_since(began).as_secs_f64();
                if !std::mem::replace(&mut self.started, true) {
                    self.told = now;
                    tracing::info!("benchmark lap: started, {:.1} m at {SPEED_MPS} m/s", length());
                    return Ok(Step::Started);
                }
                if time >= seconds() {
                    if !self.view.valid() {
                        return Err(format!("the screen did not show the lap: {:?}", self.view));
                    }
                } else if now - self.looked >= LOOK_EVERY {
                    self.looked = now;
                    self.look(n, time);
                }
                if now - self.told >= LOG_EVERY {
                    self.told = now;
                    self.log(&format!("{time:.1} s"));
                }
                return Ok(Step::Lap(time));
            }
        }
        Ok(Step::Preparing)
    }

    fn look(&mut self, n: &Natives<'_>, time: f64) {
        let camera = rendered_camera(n).map(|[eye, _, _, forward]| (eye, forward));
        let fov = f32::from_bits(DRAWN_FOV.load(Ordering::Relaxed));
        let accepted = camera.is_some_and(|(eye, forward)| shared().accepts(eye, forward, fov));
        self.view.observe(pose(SPEED_MPS * time).at, camera.map(|(eye, _)| eye), accepted);
        if !accepted && self.view.wrong <= 3 {
            tracing::warn!("benchmark lap: at {time:.1} s another camera was drawn: {camera:?}, {fov:.1} degrees");
        }
    }

    fn log(&self, when: &str) {
        let shared = shared();
        tracing::info!(
            "benchmark lap: {when}, {} frames, {} viewports drawn from the lap's camera, the player moved at most {:.2} m, {:?}",
            shared.frames,
            shared.drawn,
            shared.most_moved,
            self.view,
        );
    }

    /// Gives the camera and the streaming back. On the title's main thread.
    pub(super) fn release(&self) {
        self.log("over");
        let was = std::mem::replace(&mut *shared(), Shared::new());
        ACTIVE.store(false, Ordering::Release);
        if was.drawn == 0 {
            return;
        }
        let base = BASE.load(Ordering::Relaxed);
        // SAFETY: SITES and flight's own list checked both functions; the globals lie in the title's `.data`.
        unsafe {
            let clear: extern "win64" fn(i32) = std::mem::transmute(base + CLEAR_POPULATION);
            let resume: extern "win64" fn() = std::mem::transmute(base + CLEAR_FOCUS);
            clear(POPULATION_PRIORITY);
            resume();
            ((base + CAMERA_MOVED) as *mut Float4).write_volatile(Float4([0.0; 4]));
            ((base + CAMERA_SPEED) as *mut Float4).write_volatile(Float4([0.0; 4]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// blake3 of what the Windows build hashes: `camera-v2|<points>|<metres up>`.
    #[test]
    fn the_route_is_the_windows_builds() {
        assert_eq!(hash(), "078f41266a08121ba6070ddeaf4587ff88bdd658c44db7959436ff2f63ac9e18");
        assert_eq!(ROUTE.first(), ROUTE.last());
        assert!((length() - 4698.6).abs() < 0.05);
        assert!((seconds() - 234.93).abs() < 0.01);
    }

    #[test]
    fn the_lap_goes_from_point_to_point_and_stops_at_its_end() {
        let (at, heading) = along(0.0);
        assert_eq!(at, ROUTE[0]);
        assert!((heading.to_degrees() - 3.16).abs() < 0.01);

        // From the Windows build's lap log: 1801.8 m and 2402.4 m along.
        for (d, want) in [(1801.8, [-150.0, 1025.0, 4.0]), (2402.4, [-150.0, 424.4, 4.0])] {
            let (at, heading) = along(d);
            assert!(distance(at, want) < 0.2, "{d} m: {at:?}");
            assert!((heading.abs().to_degrees() - 180.0).abs() < 0.01, "south at {d} m: {heading}");
        }
        for past in [length(), length() + 500.0] {
            assert!(distance(along(past).0, ROUTE[0]) < 0.001);
        }
    }

    #[test]
    fn the_camera_looks_along_the_road_and_turns_through_every_corner() {
        let south = pose(2200.0);
        assert!(south.forward[1] < -0.98 && (south.forward[2] - PITCH_DEG.to_radians().sin()).abs() < 1e-6);
        assert!((south.at[2] - 10.0).abs() < 1e-4, "6 m above the road: {:?}", south.at);

        let mut corner = 0.0;
        for points in ROUTE.array_windows() {
            let (before, after) = (pose(corner - 0.01), pose(corner + 0.01));
            assert!(dot(before.forward, after.forward) > 0.99999, "a jump at {corner} m");
            assert!(after.accepts(pose(corner + 0.01 + length()).at, after.forward, FOV_DEG), "another lap");
            corner += leg(*points);
        }
        for d in 0..4698 {
            let pose = pose(f64::from(d));
            assert!(Matrix::of(&pose).plausible());
            for (a, b) in [(pose.right, pose.forward), (pose.forward, pose.up), (pose.up, pose.right)] {
                assert!(dot(a, b).abs() < 1e-6 && (dot(a, a) - 1.0).abs() < 1e-6, "at {d} m");
            }
        }
    }

    #[test]
    fn positions_go_through_the_titles_cells_unchanged() {
        for at in [ROUTE[0], [-31.9, 31.9, -2.5], [0.0, -0.1, 0.0], [4096.0, -8191.5, 140.25]] {
            let mut matrix = Matrix([0; 0x40]);
            matrix.0[0x30..].copy_from_slice(&pack(at));
            assert!(distance(matrix.position(), at) < 0.001, "{at:?}: {:?}", matrix.position());
        }
        // Cells count from zero both ways, so what is left has the sign of the whole.
        let packed = pack([-690.2, 170.8, 5.2]);
        assert_eq!(i16::from_le_bytes([packed[12], packed[13]]), -21);
        assert_eq!(i16::from_le_bytes([packed[14], packed[15]]), 5);
        assert!((f32::from_le_bytes(packed[..4].try_into().unwrap()) + 18.2).abs() < 0.001);
    }

    #[test]
    fn a_camera_frame_gets_the_pose_and_keeps_its_lens_and_clip_planes() {
        assert!(!Matrix([0; 0x40]).plausible(), "zero vectors are no entity's");
        let mut shared = Shared::new();
        let pose = pose(2200.0);
        shared.aim(pose, Instant::now());
        let shot = shared.shot.unwrap();
        assert_eq!((shot.moved, shot.speed), ([0.0; 3], [0.0; 3]));

        #[repr(align(16))]
        struct Frame([u8; 0x60]);
        let mut frame = Frame([0x33; 0x60]);
        // SAFETY: a frame of our own, aligned and longer than what is written.
        unsafe { shot.write(frame.0.as_mut_ptr() as usize) };
        let matrix = Matrix(frame.0[..0x40].try_into().unwrap());
        let fov = f32::from_le_bytes(frame.0[FRAME_FOV..FRAME_FOV + 4].try_into().unwrap());
        assert!(pose.accepts(matrix.position(), matrix.vector(1), fov));
        assert_eq!(frame.0[0x40..FRAME_FOV], [0x33; 0x10]);
        assert_eq!(frame.0[FRAME_FOV + 4..], [0x33; 0xc]);
    }

    /// The Windows build's cases.
    #[test]
    fn a_drawn_camera_is_the_laps_only_near_one_of_its_last_poses() {
        let mut shared = Shared::new();
        let (start, mut now) = (pose(0.0), Instant::now());
        shared.aim(start, now);
        assert!(!shared.accepts(start.at, start.forward, FOV_DEG), "no viewport took it yet");
        shared.drawn = 1;
        let mut fly = |shared: &mut Shared, metres: std::ops::RangeInclusive<usize>| {
            for d in metres {
                now += Duration::from_millis(50);
                shared.aim(pose(d as f64), now);
            }
        };
        fly(&mut shared, 1..=4);
        let speed = shared.shot.unwrap().speed;
        assert!((dot(speed, speed).sqrt() - 20.0).abs() < 0.1, "a metre in 50 ms: {speed:?}");
        assert!(shared.accepts(start.at, start.forward, FOV_DEG), "a frame still queued");
        assert!(!shared.accepts(start.at, start.right, FOV_DEG));
        assert!(!shared.accepts(start.at, start.forward, FOV_DEG + 5.0));
        assert!(!shared.accepts(start.at, start.forward, f32::NAN));
        fly(&mut shared, 5..=POSES);
        assert!(!shared.accepts(start.at, start.forward, FOV_DEG), "too old");
    }

    #[test]
    fn one_look_at_another_camera_a_frozen_or_a_missing_one_fails_the_lap() {
        let mut checks: [ViewCheck; 5] = Default::default();
        for i in 0..30 {
            let at = [i as f32 * 2.0, 0.0, 0.0];
            checks[0].observe(at, Some(at), true);
            checks[1].observe(at, Some([0.0; 3]), true);
            checks[2].observe(at, None, false);
            checks[3].observe(at, Some([at[0] - 80.0, 0.0, 1.5]), true);
            checks[4].observe(at, Some(at), i != 15);
        }
        assert!(checks[0].valid());
        assert!(checks[1].stalled);
        assert_eq!(checks[4].wrong, 1);
        assert!(checks[1..].iter().all(|check| !check.valid()));

        let mut short = ViewCheck::default();
        for _ in 0..9 {
            short.observe([0.0; 3], Some([0.0; 3]), true);
        }
        assert!(!short.valid(), "too few looks to tell");
    }

    extern "win64" fn update(world: usize, b: usize, c: usize, d: usize) -> usize {
        world + 2 * b + 3 * c + 4 * d
    }

    #[test]
    fn the_hooked_functions_get_their_arguments_and_return_through_the_hooks() {
        UPDATE_AT.store(update as *const () as usize, Ordering::Relaxed);
        VIEWPORT_ORIGINAL.store(update as *const () as usize, Ordering::Release);
        // SAFETY: the naked entry jumps to `update` with the caller's registers and stack as they were.
        let boundary: extern "win64" fn(usize, usize, usize, usize) -> usize =
            unsafe { std::mem::transmute(boundary_entry as *const () as usize) };
        for hooked in [boundary, viewport] {
            assert_eq!(hooked(1, 10, 100, 1000), 1 + 20 + 300 + 4000);
        }
    }
}
