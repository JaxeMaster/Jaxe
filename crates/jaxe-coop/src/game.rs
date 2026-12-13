//! The game side: co-op's own hook in the title, and what it does each frame.
//!
//! The hook is on the entry of the `PLAYER_PED_ID` native's handler, which
//! the game's scripts call every frame from their script threads. That puts
//! the tick on the game's update path with a script thread current, which the
//! natives need, and is a different place from Menyoo's main-thread hook (a
//! call site elsewhere), so the two do not meet. The tick runs once a frame,
//! always in the same script thread ([`crate::elect`]).
//!
//! Each frame it reads this player's character and leaves it for the network
//! thread, then shows the other player's as a ped of their model (the
//! "ghost"), and on the guest's side keeps the clock and weather to the
//! host's. Every step is timed ([`crate::timing`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use jaxe_abi::regs::Regs;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::config::{Config, Weather};
use crate::crowd;
use crate::debug::Debug;
use crate::elect::{Election, Verdict};
use crate::events::{Event as Happening, What};
use crate::natives::{
    Args, EntityRef, Found, Native, NativeContext, Natives, Ret, call_at, find_all,
};
use crate::net::{Heard, Net, NetConfig};
use crate::proto::{
    CROWD_PED, CROWD_VEHICLE, CarInput, Crowd, CrowdEntry, CrowdOutfit, FLAG_CUTSCENE, FLAG_FADED,
    FLAG_SWITCH, Hello, LOOK_CROWD, LOOK_PLAYER_CAR, Look, MOVE_RUN, MOVE_SPRINT, MOVE_STILL,
    MOVE_VEHICLE, MOVE_WALK, Outfit, PlayerState, VehicleState, WorldState,
};
use crate::puppet::{self, Step, distance};
use crate::session::Role;
use crate::smooth::{Mode, Sample};
use crate::table::{Code, Table, native_id_at};
use crate::timing::Timing;

/// Turning co-op on and off from the menu ([`crate::control`]).
mod switch;

/// `push rsi; push rdi; push rbx; sub rsp, 30h`: the first instructions of
/// the `PLAYER_PED_ID` handler in build 1.0.2.1, which the hook moves.
const PLAYER_PED_ID_PROLOGUE: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30];
/// The script runtime's type of the task `VI_CREATE_PED_ASYNC` returns (the
/// hash at +0x10 of its type record; ViceHook's finding).
const PED_TASK_TYPE: u64 = 0x50C4_00F3_3D4A_0D55;
/// The type of the tasks the outfit natives answer with (seen in the game's own calls
/// of `_FILL_OUTFIT_COLLECTION_ASYNC` and `_ADD_INVENTORY_ITEM_TO_PED` at load).
const OUTFIT_TASK_TYPE: u64 = 0xAF22_FD63_D109_E336;
/// The type of the task the vehicle create native answers with (ViceHook's finding).
const VEHICLE_TASK_TYPE: u64 = 0xB160_382E_3F59_FF92;
/// The other player's vehicle is theirs no longer when nothing was heard of it for this long.
const VEHICLE_FRESH_MS: u64 = 1500;
/// ... unless nothing else comes from them either: then this long.
const VEHICLE_SILENT_MS: u64 = 10_000;
/// The keys of a driver's controls (joaat of their names), for
/// `_TRY_GET_VEHICLE_CONTROL_INPUT_VALUE` and `_SET_VEHICLE_CONTROL_INPUT_FLOAT`.
const INPUT_THROTTLE: u32 = 0xEA01_51DC;
const INPUT_BRAKE: u32 = 0x0E83_633C;
const INPUT_STEER: u32 = 0x74D5_E091;
const INPUT_HANDBRAKE: u32 = 0x281E_61A5;
/// This player's outfit is read this often.
const OUTFIT_READ_MS: u64 = 2000;
/// A dressing that failed is tried again after this long.
const DRESS_RETRY_MS: u64 = 10_000;
/// A create task not finished after this many frames is given up.
const SPAWN_FRAMES: u32 = 600;
const SPAWN_RETRY_MS: u64 = 10_000;
/// How far this player's own vehicle may be from where the other reports theirs and still be
/// taken for it: the copy on their side runs a few metres off (6-8 m seen in a playtest).
const OURS_NEAR_M: f32 = 12.0;
/// A ped's coordinates are its middle, about this far above its feet; making one there
/// puts its feet that high, and it drops. Peds are made this much lower.
const PED_ROOT_M: f32 = 1.0;

/// Where to make a ped whose coordinates are `pos`.
fn ped_made_at(pos: [f32; 3]) -> [f32; 3] {
    [pos[0], pos[1], pos[2] - PED_ROOT_M]
}
const SPAWN_TRIES: u32 = 3;
const REPORT_EVERY_S: u64 = 5;
/// How often a `places` line is written to the jsonl (milliseconds).
const PLACES_EVERY_MS: u64 = 250;
/// The population's standing density multipliers (f32, 1.0 as the game leaves them): six for
/// peds, two for vehicles, as Menyoo DX12 v3.1.0's `rvas.json` gives them (kb/offsets.tsv).
/// The `..._THIS_FRAME` natives zero only three of the ped ones and none of these vehicle
/// ones (seen in the game), and the crowd comes back with them alone.
const DENSITY_RVAS: [usize; 8] = [
    0x6dd5894, 0x6dd58a0, 0x6dd58b8, 0x6dd5880, 0x6dd5888, 0x6dd588c, 0x6dc9b8c, 0x6dc9b98,
];

/// The tick's count and its step now, for the watchdog: a freeze names where it was.
static TICKS: AtomicU64 = AtomicU64::new(0);
static STEP: AtomicUsize = AtomicUsize::new(usize::MAX);
const STEP_NAMES: [&str; 7] = [
    "read", "share", "ghost", "world", "outfit", "vehicle", "crowd",
];

/// Logs, once a freeze, where co-op's tick was when it stopped advancing for 8 s
/// (in a native or not). Started once; [`watchdog_stop`] ends it.
pub(crate) fn watchdog() {
    let mut running = WATCHDOG.lock().unwrap_or_else(|e| e.into_inner());
    if running.is_some() {
        return;
    }
    WATCHDOG_STOP.store(false, Ordering::Relaxed);
    *running = std::thread::Builder::new()
        .name("jaxe-coop-watchdog".into())
        .spawn(|| {
            let (mut last, mut since, mut told) = (0u64, Instant::now(), false);
            while !WATCHDOG_STOP.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(100));
                let ticks = TICKS.load(Ordering::Relaxed);
                if ticks != last {
                    if told {
                        tracing::warn!("coop: watchdog: the tick runs again (tick {ticks})");
                    }
                    (last, since, told) = (ticks, Instant::now(), false);
                } else if ticks > 0 && !told && since.elapsed().as_secs() >= 8 {
                    told = true;
                    let step = STEP_NAMES.get(STEP.load(Ordering::Relaxed)).copied().unwrap_or("none");
                    let (native, inside) = crate::natives::last_native();
                    tracing::warn!(
                        "coop: watchdog: no tick for {} s (tick {ticks}); last step {step}, last native {native}{}",
                        since.elapsed().as_secs(),
                        if inside { " (still in it)" } else { " (returned)" }
                    );
                }
            }
        })
        .ok();
}

/// Ends co-op in this process, for a reload (the world was tidied by the stop before):
/// the game's state dropped (its socket closed, its thread joined), the debug port and
/// the watchdog ended. No title thread is in co-op's code when this is called.
pub(crate) fn shutdown() {
    DEAD.store(true, Ordering::Relaxed);
    let game = GAME.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(game) = game {
        if let Some(debug) = &game.debug {
            debug.stop();
        }
        drop(game);
    }
    watchdog_stop();
}

static WATCHDOG: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static WATCHDOG_STOP: AtomicBool = AtomicBool::new(false);

/// Ends the watchdog and waits for its thread.
pub(crate) fn watchdog_stop() {
    WATCHDOG_STOP.store(true, Ordering::Relaxed);
    if let Some(thread) = WATCHDOG.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = thread.join();
    }
}

const READ: usize = 0;
const SHARE: usize = 1;
const GHOST: usize = 2;
const WORLD: usize = 3;
const OUTFIT: usize = 4;
const VEHICLE: usize = 5;
const CROWD: usize = 6;
/// The guest's copies of the host's crowd: at most this many, this many being made at
/// once; and of its own crowd it removes this many every this many ticks.
const CROWD_COPIES: usize = 64;
const CROWD_PENDING: usize = 4;
/// New crowd copies are begun at most one per this long (one parked to reuse comes at
/// once): several made in one frame stall the game.
const CROWD_BEGIN_GAP_MS: u64 = 120;
/// Crowd vehicle copies: their high-detail model is asked for once made (so it is loaded
/// before they come near, not swapped in late), and held on nearer than the first
/// distance, let go past the second.
const CROWD_HD_ON_M: f32 = 70.0;
const CROWD_HD_OFF_M: f32 = 90.0;
const CROWD_HD_EVERY_MS: u64 = 250;
/// How often the guest holds its clock against the host's.
const CLOCK_CHECK_MS: u64 = 250;
/// How often one crowd copy's outfit is read back.
const OUTFIT_CHECK_MS: u64 = 500;
/// How far over a ped's own place its name goes.
const TAG_OVER_M: f32 = 1.05;
/// How far under where it was a parked copy is put.
const PARK_UNDER_M: f32 = 60.0;
const CROWD_CLEAR_MAX: u32 = 2;
const CROWD_CLEAR_TICKS: u64 = 3;
/// A vehicle's last read position is kept this long (for its measured velocity). What the
/// host sends is within [`CROWD_KEEP_M`] (see [`CROWD_UNLISTED_MS`]).
const CROWD_KEEP_MS: u64 = 2000;
/// An entity once listed is kept while it exists and is near, listed or not (the game's
/// lists hold only the 32 nearest: a car 50 m off fell out of them, was let go and made
/// again as a new one, about four creates a second on the guest in playtest 6), up to
/// this long unlisted, and at most this many of each kind (the nearest).
const CROWD_UNLISTED_MS: u64 = 30_000;
const CROWD_KEEP_VEHICLES: usize = 64;
const CROWD_KEEP_PEDS: usize = 48;
const CROWD_KEEP_M: f32 = 90.0;
/// Parked vehicles (sent now and then, see `crowd::PARKED_RESEND_MS`) are kept this far.
const CROWD_PARKED_KEEP_M: f32 = 180.0;
/// Copies farther than this from the guest are moved every third tick only.
const CROWD_NEAR_M: f32 = 40.0;
/// A crowd car's driver is made of its true model only this near the player (and the car standing).
const DRIVER_TRUE_M: f32 = 8.0;
/// How far apart the two games' weather blends may be before the guest's is set.
const WEATHER_BLEND_SLACK: f32 = 0.15;
/// Vehicle looks: the host sends a crowd vehicle's at most this often, this many a pass;
/// a player's own vehicle's is read this often and sent when it changed (or again at
/// the resend interval, in case it was lost). A look put on a copy is checked this
/// long after, and put on again (at most `LOOK_TRIES` times) if the copy differs.
const LOOK_RESEND_MS: u64 = 5000;
const LOOKS_PER_PASS: usize = 3;
const LOOK_EVERY_MS: u64 = 1000;
const LOOK_CHECK_MS: u64 = 1500;
const LOOK_TRIES: u8 = 3;
/// Copies given their look in one tick, at most.
const LOOKS_PER_TICK: usize = 2;

/// A look put on a copy: which (its hash), when to check it, how often it was put on.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct LookApplied {
    hash: u64,
    check_ms: u64,
    tries: u8,
    done: bool,
    /// Seen on the vehicle as sent (once `done`).
    ok: bool,
}

fn look_hash(look: &Look) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ look.model;
    let mut items: Vec<u32> = look.items().to_vec();
    items.sort_unstable();
    for v in items.into_iter().chain([(look.dirt * 20.0).round() as u32]) {
        h = (h ^ u64::from(v)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

static TICKING: AtomicBool = AtomicBool::new(false);
static DEAD: AtomicBool = AtomicBool::new(false);
static GAME: Mutex<Option<Game>> = Mutex::new(None);

enum Ghost {
    /// None in the world; the next try is not before `retry_ms`.
    Absent {
        retry_ms: u64,
    },
    /// Being created: the task is held until it finishes.
    Pending {
        holder: Box<[u64; 4]>,
        frames: u32,
        model: u64,
        started: Instant,
    },
    Live {
        entity: EntityRef,
        model: u64,
    },
    /// Given up for this run.
    Off,
}

/// The other player's vehicle here.
enum Car {
    Absent {
        retry_ms: u64,
    },
    Pending {
        holder: Box<[u64; 4]>,
        frames: u32,
        model: u64,
    },
    Live {
        entity: EntityRef,
        model: u64,
    },
}

/// A copy being made, made, or to be asked for again.
/// A test car of the host's `traffic` command: a real game car with an AI driver driving a
/// circle around where the player stood, sent to the other side as crowd (it is not one of
/// `extras`). Each car's 15 s cycle stops it from 9 s to 12 s, as `coop-peer --traffic`.
struct TrafficCar {
    center: [f32; 3],
    radius: f32,
    /// 1: counter-clockwise, -1: clockwise.
    dir: f32,
    speed: f32,
    started_ms: u64,
    car: Option<EntityRef>,
    driver: Option<EntityRef>,
    /// A create task still running and the frames it has had.
    waiting: Option<(Box<[u64; 4]>, u32)>,
    /// The speed it is driven at now (m/s), and when it was last driven.
    now_speed: f32,
    driven_ms: u64,
    failed: bool,
}

const TRAFFIC_CAR: u64 = 0xF061_C096_18DF_81F2;
const TRAFFIC_DRIVER: u64 = 0xfbf1_dae4_1545_b75d;
const TRAFFIC_CYCLE_MS: u64 = 15_000;
const TRAFFIC_STOP_MS: std::ops::Range<u64> = 9_000..12_000;

enum Made {
    Failed { retry_ms: u64 },
    Pending { holder: Box<[u64; 4]>, frames: u32 },
    Live(EntityRef),
}

impl Made {
    fn entity(&self) -> Option<EntityRef> {
        match self {
            Self::Live(e) => Some(*e),
            _ => None,
        }
    }
}

/// The guest's copy of one of the host's crowd, and of the ped at its wheel.
struct CrowdCopy {
    /// This player got into it: theirs now, never moved or removed by the sync.
    taken: bool,
    vehicle: bool,
    model: u64,
    body: Made,
    driver_model: u64,
    /// The model the driver is made of: a stand-in already loaded, until the player comes near (0: not chosen).
    driver_shown: u64,
    driver: Option<Made>,
    seated: bool,
    ped: puppet::PedCtl,
    car: puppet::CarCtl,
    look: LookApplied,
    /// The outfit put on the copy (a walking ped's), and when dressing may be tried again.
    worn: Option<Outfit>,
    dress_retry_ms: u64,
    dress_tries: u8,
    /// Whether the ped was read back wearing what it was dressed in (not yet: `None`).
    outfit_ok: Option<bool>,
    /// The items missing at the last read back: missing again after dressing, they are not tried again.
    outfit_missing: Vec<u64>,
    /// Where the body came from ("made", "pool", "pool with driver") and when it went live.
    origin: &'static str,
    live_ms: u64,
    /// Its high detail: asked for (loads while it is still far), and held on while near.
    hd_asked: bool,
    hd_forced: bool,
}

impl CrowdCopy {
    fn new(vehicle: bool, model: u64, driver_model: u64) -> Self {
        Self {
            taken: false,
            vehicle,
            model,
            body: Made::Failed { retry_ms: 0 },
            driver_model,
            driver_shown: 0,
            driver: None,
            seated: false,
            ped: puppet::PedCtl::default(),
            car: puppet::CarCtl::default(),
            look: LookApplied::default(),
            worn: None,
            dress_retry_ms: 0,
            dress_tries: 0,
            outfit_ok: None,
            outfit_missing: Vec::new(),
            origin: "",
            live_ms: 0,
            hd_asked: false,
            hd_forced: false,
        }
    }

    fn pending(&self) -> bool {
        matches!(self.body, Made::Pending { .. })
            || matches!(self.driver, Some(Made::Pending { .. }))
    }
}

/// The copy being dressed: the collection built from the other player's items, and the
/// task that loads its kits (`adding` false) or puts them on (`adding` true).
struct Dress {
    holder: Box<[u64; 4]>,
    collection: u32,
    outfit: Outfit,
    entity: EntityRef,
    adding: bool,
    frames: u32,
    started: Instant,
}

/// A look or outfit is kept this long after its entry was last heard of: a gap in the
/// updates is not the entry gone, and it is said only once (the host gives no number to
/// another entity for `crowd::ID_GRACE_MS`, which is longer).
const CROWD_FORGET_MS: u64 = 4000;

/// Whether what was heard about crowd entry `id` is still to be kept at `now`.
fn still_known(heards: &crowd::Heards, unheard: &mut HashMap<u16, u64>, id: u16, now: u64) -> bool {
    if heards.by_id.contains_key(&id) {
        unheard.remove(&id);
        return true;
    }
    let since = *unheard.entry(id).or_insert(now);
    if now.saturating_sub(since) < CROWD_FORGET_MS {
        true
    } else {
        unheard.remove(&id);
        false
    }
}

enum DressPoll {
    Going(Dress),
    Worn {
        entity: EntityRef,
        outfit: Outfit,
        ms: u64,
    },
    /// Why, if it is worth saying (not when the entity went away).
    Failed(Option<String>),
}

/// How often a crowd copy is dressed before it is left as it is.
const CROWD_DRESS_TRIES: u8 = 3;
/// Host: crowd outfits sent a pass, and how soon one is sent again.
const OUTFITS_PER_PASS: usize = 2;
const OUTFIT_RESEND_MS: u64 = 10_000;

/// Ragdolls are sent as a run of starts, each this long, while the player lies.
const RAGDOLL_PIECE_MS: u16 = 1500;
const RAGDOLL_RESEND_MS: u64 = 1000;
/// Shots closer together than this are one (a held trigger sends one a burst-step).
const SHOT_GAP_MS: u64 = 120;
/// How long the copy is left to its getting-in walk before it is put in.
const ENTER_MS: u64 = 5000;
/// How long the copy is left to its leaving-the-car animation.
const LEAVE_MS: u64 = 2000;
/// A dead player's copy lies this long (sent again while dead).
const DEAD_RAGDOLL_MS: u16 = 4000;

/// Happenings: what this player did last frame (to see what changed) and the other's being
/// played on the copy (while it may not be moved), with counts.
#[derive(Debug, Default)]
struct Happen {
    ragdoll: bool,
    ragdoll_sent_ms: u64,
    getting_in: bool,
    in_vehicle: bool,
    seat: i8,
    health: Option<u16>,
    shot_ms: u64,
    /// The weapon the copy was last made to hold, and whether it was given a set of weapons.
    copy_weapon: u32,
    armed: bool,
    /// The copy is left to what it is doing (a ragdoll, getting in or out) until then.
    hold_until: u64,
    /// The copy was sent to get into their car's copy; until then it is not put in.
    entering_until: u64,
    sent: [u32; 7],
    played: [u32; 7],
    late_applied: u32,
    stale: u32,
    failed: u32,
}

struct Game {
    base: usize,
    end: usize,
    natives: Natives,
    pin: usize,
    unpin: usize,
    config: Config,
    net: Net,
    election: Election,
    last_frame: i32,
    /// The last frame any script's call came in, how many such frames, and the frame
    /// count and that number at the last report.
    any_frame: i32,
    any_frames: u64,
    reported_frame: i32,
    reported_any: u64,
    ticks: u64,
    model: u64,
    ghost: Ghost,
    spawn_failures: u32,
    spawns: u32,
    /// The ped task type's token in a script program: (program, token).
    tokens: HashMap<(usize, u64), u32>,
    /// Moving the other player's copy on foot.
    ped_ctl: puppet::PedCtl,
    epoch: u64,
    world_seen: u64,
    clock_sets: u32,
    /// Guest: the host's clock run on, when the guest's was last held against it, and how
    /// far off it was each time (game seconds).
    host_clock: crate::clock::HostClock,
    clock_checked_ms: u64,
    clock_off: puppet::Errors,
    weather_set: Option<(u32, u64)>,
    weather_sets: u32,
    timing: Timing<7>,
    /// The other player's vehicle, the ped sitting in it and where, its tilt as
    /// shown (eased towards the newest), and this player's own vehicle as last
    /// read (the reference, its model, the seat).
    car: Car,
    seated: Option<(EntityRef, EntityRef, i8)>,
    own_car: Option<(EntityRef, u64, i8)>,
    /// The vehicle this player was last in (and its model): never sent as crowd nor cleared,
    /// since the other side keeps a copy of it parked where it was left.
    last_car: Option<(EntityRef, u64)>,
    /// Copies this player got into and drives: let go (not moved by the sync again).
    taken_copies: u64,
    cars: u64,
    /// Driving the other player's car.
    car_ctl: puppet::CarCtl,
    /// When this player's outfit was last read, what the copy wears (and which ped),
    /// the dressing under way, and when a failed one may be tried again.
    outfit_read_ms: Option<u64>,
    outfit_worn: Option<(EntityRef, Outfit)>,
    dress: Option<Dress>,
    dress_retry_ms: u64,
    reported: Instant,
    /// The numbers file, and what the once-a-second measuring keeps between its runs.
    recorder: crate::stats::Recorder,
    measured: Instant,
    measures: u64,
    second_ticks: u64,
    second_frame: i32,
    second_snaps: u32,
    second_net: (u64, u64),
    tick_worst_us: u32,
    /// Asked to go to the other player (the menu's Teleport): done at the next tick that
    /// has them.
    meet: bool,
    crowd_last_sent: u32,
    outfit_check_ms: u64,
    outfits_read_wrong: u64,
    peer_name: String,
    /// The checks that were wrong at the last measuring (their names).
    wrong: Vec<String>,
    /// The copies furthest from where they should be this second, as JSON objects.
    far_off: String,
    /// Debug lines run each tick until a time (`every`).
    repeating: Vec<(String, u64)>,
    /// Drivers made of a stand-in model, and made again of their true one when met.
    drivers_stand_in: u32,
    /// Copies missing the same items after being dressed again: not tried more.
    outfits_unwearable: u32,
    drivers_made_true: u32,
    reported_ticks: u64,
    first: bool,
    /// (RVA, size) of the title's code, for checking a native before the debug port calls it.
    text: (u32, u32),
    debug: Option<Arc<Debug>>,
    /// Every native known by name, for the debug port: name -> (id, RVA, parameters, result).
    all: HashMap<String, (u64, u32, String, String)>,
    /// The debug port's `model`: the other player's ped is created with it.
    model_override: Option<u64>,
    /// Peds the debug port's `spawn` asked for, and those that came.
    extra_pending: Vec<(Box<[u64; 4]>, u32, u64)>,
    traffic: Vec<TrafficCar>,
    extras: Vec<(EntityRef, u64)>,
    /// The debug port's camera: its id, and what it follows from where (entity, offset).
    cam: Option<u64>,
    cam_follow: Option<(EntityRef, [f32; 3])>,
    /// Whether the debug camera is the one shown (said again every frame: the game takes its own back).
    cam_on: bool,
    /// The debug zone: where the player is put at the first tick of a run with the debug port on.
    spot: Option<[f32; 3]>,
    /// Whether the debug port keeps the police off the player (on with the port; `calm off` ends it).
    calm: bool,
    /// Crowd vehicle copies' high detail (`hd on|off`).
    crowd_hd: bool,
    crowd_hd_ms: u64,
    /// Whether a vehicle model is a train's (asked of the game once a model).
    trains: HashMap<u64, bool>,
    calm_frames: u32,
    /// Memory the debug port's calls can point natives at (`b:N` is the address of
    /// cell N): filled with `buf set`, read back with `buf`.
    buf: Box<[u64; 256]>,
    /// Tasks the debug port holds (`call ... hold`): the holder and what made it.
    held: Vec<(Box<[u64; 4]>, String)>,
    /// Until when the player is put back in the debug zone (the game moves the player
    /// to the save's place some frames after the first tick), and the frames spent there.
    spot_until: Option<Instant>,
    spot_frames: u32,
    /// The debug port's `quiet`: no crowd is spawned here (density 0 every frame).
    quiet: bool,
    /// The crowd: the host's numbers for what it sends, when it last sent, its looks
    /// counted; whether the crowd is shared now; the guest's own crowd held off for it,
    /// what it has heard of the host's, its copies, those that went while being made
    /// (vehicle or not), and counts.
    crowd_ids: crowd::Ids<[u64; 2]>,
    crowd_sent_ms: u64,
    /// The crowd last sent: its ids and the entities they are (the `places` log's truth).
    crowd_sent_keys: Vec<(u16, EntityRef)>,
    /// Each crowd vehicle's place when last read, for [`moved_velocity`].
    crowd_last_at: HashMap<[u64; 2], ([f32; 3], u64)>,
    /// Speech (`speech.rs`): the lines seen said here, those said by copies, the next look.
    speech_watch: crate::speech::Watch,
    speech_say: crate::speech::Say,
    speech_next_ms: u64,
    /// Lines whose copy was unmuted this tick, said at the next (an unmute takes a frame).
    speech_pending: Vec<(u32, u32, u32, u32)>,
    /// Audio object address -> its hash (the voices among them), read once on first use.
    voice_hashes: Option<HashMap<u64, u32>>,
    /// When the last `places` line was written.
    places_ms: u64,
    /// What the host sends: entity -> (vehicle, when its game last listed it).
    crowd_kept: HashMap<[u64; 2], (bool, u64)>,
    crowd_snapshot: u16,
    /// Dead reckoning of the crowd sent: what each id's copy was last told, and why each
    /// entry went (first, keyframe, place, heading, speed, mode) and how many were held back.
    crowd_tracks: HashMap<u16, crate::reckon::Track>,
    /// Where and when each crowd entry was last sent (parked vehicles go now and then).
    crowd_sent_at: HashMap<u16, ([f32; 3], u64)>,
    /// Guest: a crowd copy waited its turn this tick (drivers wait for those).
    crowd_waiting: bool,
    crowd_why: [u64; 6],
    crowd_held: u64,
    /// The other player's dot on the minimap.
    blips: crate::blips::Blips,
    /// When the live blip was last checked to still exist.
    blip_checked_ms: u64,
    /// Crowd ownership (`config.own`): where both players are, while the crowd is shared.
    own_view: Option<crate::owner::View>,
    /// Entries left out of what this side sends, being in the other's zone.
    own_left_out: u64,
    /// The game's own left alone by the clearing, being in this side's zone.
    own_spared: u64,
    /// The host's scene flags (`FLAG_*`), read every [`SCENE_READ_MS`].
    scene_flags: u8,
    scene_read_ms: u64,
    /// Guest: following the host through its missions.
    follow: Follow,
    crowd_sharing: bool,
    crowd_quiet: bool,
    heards: crowd::Heards,
    copies: HashMap<u16, CrowdCopy>,
    crowd_orphans: Vec<(Box<[u64; 4]>, bool)>,
    /// Guest: copies kept for the next entry of their model.
    pool: crate::pool::Pool<EntityRef>,
    /// Host: when each crowd vehicle's look was last read, and its hash as sent.
    crowd_look_sent: HashMap<u16, (u64, u64)>,
    /// Host: when each of its crowd's outfits was last read, and what was sent. Guest: the outfits heard,
    /// the copy being dressed, and counts.
    crowd_outfit_sent: HashMap<u16, (u64, Option<Outfit>)>,
    crowd_outfits: HashMap<u16, CrowdOutfit>,
    /// Entries with a look or outfit that are not heard of now, and since when.
    crowd_unheard: HashMap<u16, u64>,
    crowd_dress: Option<(u16, Dress)>,
    crowd_dressed: u64,
    crowd_dress_failed: u64,
    /// This player's own vehicle's look: when last read, and the hash and time last sent.
    own_look_ms: u64,
    own_look_sent: (u64, u64),
    /// Looks heard: the other player's vehicle's, the host's crowd vehicles'; and put on.
    car_look: Option<Look>,
    car_look_applied: Option<(EntityRef, LookApplied)>,
    crowd_looks: HashMap<u16, Look>,
    looks_applied: u32,
    look_items_changed: u64,
    crowd_sent: u64,
    crowd_made: u32,
    /// Guest: its own game's crowd kept as copies to use.
    crowd_adopted: u64,
    crowd_failed: u32,
    crowd_cleared: u32,
    /// The last clearing pass, vehicles then peds: listed, ours, a player's; and removed, all passes.
    crowd_clear_last: [[u32; 4]; 2],
    /// Where to leave the other player's vehicle copy when they got out of it.
    car_park: Option<VehicleState>,
    /// One-off happenings: this player's watched for, the other's played.
    happen: Happen,
    /// Copies made again because the game removed them; microseconds spent clearing
    /// this player's own crowd, stepping copies, and the rest of the guest's crowd step.
    crowd_vanished: u32,
    crowd_us: [f64; 3],
    /// When a crowd copy was last let in to be made.
    crowd_begun_ms: u64,
    /// The slowest crowd copies step (microseconds): in a tick that let one in, and in one that did not.
    crowd_worst_us: [f64; 2],
    /// The density multipliers as found (`None` until read; empty when they did not look like them).
    densities: Option<Vec<f32>>,
}

// ---------------------------------------------------------------------------
// Reading the title's memory where a wrong guess must not fault
// ---------------------------------------------------------------------------

/// Reads `out.len()` bytes at `addr`, or fails (never faults). One system
/// call: for the rare paths (creating the ghost), not for every frame.
pub(crate) fn peek_bytes(addr: usize, out: &mut [u8]) -> bool {
    if addr < 0x1_0000 {
        return false;
    }
    let mut read = 0usize;
    // SAFETY: reads our own process into a buffer of ours; a bad address is an error return.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            addr as _,
            out.as_mut_ptr().cast(),
            out.len(),
            &mut read,
        )
    };
    ok != 0 && read == out.len()
}

pub(crate) fn peek_u64(addr: usize) -> Option<u64> {
    let mut bytes = [0u8; 8];
    peek_bytes(addr, &mut bytes).then(|| u64::from_le_bytes(bytes))
}

pub(crate) fn peek_u32(addr: usize) -> Option<u32> {
    let mut bytes = [0u8; 4];
    peek_bytes(addr, &mut bytes).then(|| u32::from_le_bytes(bytes))
}

/// The calling thread's block of the title's static TLS: what the title's
/// own `[gs:58h][0]` reads under jaxe's redirect.
pub(crate) fn title_tls_block() -> Option<usize> {
    let index = crate::host::title_tls_index()? as usize;
    let array: usize;
    // SAFETY: the thread's TLS array pointer (TEB+0x58), a plain load.
    unsafe {
        std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags))
    };
    peek_u64(array + index * 8)
        .map(|v| v as usize)
        .filter(|&v| v != 0)
}

// ---------------------------------------------------------------------------
// The mapped image
// ---------------------------------------------------------------------------

struct Image {
    size: usize,
    /// (RVA, size)
    text: (u32, u32),
    pdata: (u32, u32),
}

/// The title's sections, from its headers in memory.
fn image_of(base: usize) -> Option<Image> {
    let u32_at = |at: usize| peek_u32(base + at);
    let u16_at = |at: usize| u32_at(at).map(|v| v as u16);
    if u16_at(0)? != 0x5A4D {
        return None;
    }
    let pe = u32_at(0x3C)? as usize;
    if u32_at(pe)? != 0x0000_4550 {
        return None;
    }
    let sections = u16_at(pe + 6)? as usize;
    let optional = pe + 24;
    let first = optional + u16_at(pe + 20)? as usize;
    let size = u32_at(optional + 56)? as usize;
    let pdata = (
        u32_at(optional + 112 + 3 * 8)?,
        u32_at(optional + 112 + 3 * 8 + 4)?,
    );
    let mut text = None;
    for i in 0..sections.min(64) {
        let at = first + i * 40;
        let mut name = [0u8; 8];
        if !peek_bytes(base + at, &mut name) {
            return None;
        }
        if &name == b".text\0\0\0" {
            text = Some((u32_at(at + 12)?, u32_at(at + 8)?));
        }
    }
    let inside = |(rva, len): (u32, u32)| {
        len != 0
            && (rva as usize)
                .checked_add(len as usize)
                .is_some_and(|e| e <= size)
    };
    let text = text.filter(|&t| inside(t))?;
    inside(pdata).then_some(Image { size, text, pdata })
}

// ---------------------------------------------------------------------------
// Start
// ---------------------------------------------------------------------------

/// Finds the natives, opens the socket and puts the hook in. `Err` says why
/// co-op stays off; nothing of the title is changed then.
///
/// # Safety
/// `base` is the mapped title, and no title thread runs yet.
pub(crate) unsafe fn install(
    base: usize,
    hash: &str,
    config: Config,
    table: &Table,
) -> Result<String, String> {
    if !hash.starts_with(&table.build) {
        return Err(format!(
            "the title is not the build its address table is for ({})",
            table.build
        ));
    }
    let image = image_of(base).ok_or("the title's headers could not be read")?;
    // SAFETY: both ranges lie inside the mapped image (`image_of` checked them against its size).
    let (text, pdata) = unsafe {
        (
            std::slice::from_raw_parts(
                (base + image.text.0 as usize) as *const u8,
                image.text.1 as usize,
            ),
            std::slice::from_raw_parts(
                (base + image.pdata.0 as usize) as *const u8,
                image.pdata.1 as usize,
            ),
        )
    };
    let started = Instant::now();
    let found = find_all(
        table,
        Code {
            rva: image.text.0,
            bytes: text,
        },
        pdata,
    );
    let (mut moved, mut missing) = (Vec::new(), Vec::new());
    for &(native, how) in &found {
        match how {
            Found::AtTable(_) => {}
            Found::Moved(rva) => moved.push(format!("{} at {rva:#x}", native.name())),
            Found::Missing => missing.push(native.name()),
        }
    }
    tracing::info!(
        natives = found.len(),
        moved = moved.len(),
        missing = missing.len(),
        ms = started.elapsed().as_millis() as u64,
        "coop: natives checked against the title's code"
    );
    if !moved.is_empty() {
        tracing::warn!(
            moved = moved.join(", "),
            "coop: natives not where the table says, found by id"
        );
    }
    if !missing.is_empty() {
        tracing::warn!(
            missing = missing.join(", "),
            "coop: natives not found; what needs them stays off"
        );
    }
    let natives = Natives::new(base, &found);
    watchdog();
    for needed in [
        Native::PLAYER_PED_ID,
        Native::GET_FRAME_COUNT,
        Native::GET_ID_OF_THIS_THREAD,
        Native::GET_ENTITY_COORDS,
    ] {
        if !natives.has(needed) {
            return Err(format!(
                "the native {} was not found in the title",
                needed.name()
            ));
        }
    }
    let engine = |name: &str| {
        table
            .functions
            .get(name)
            .map_or(0, |&rva| base + rva as usize)
    };
    let build = u64::from_str_radix(hash.get(..16).unwrap_or_default(), 16).unwrap_or(0);
    let net = switch::open_net(&config, build)?;
    let summary = match (config.role, config.host) {
        _ if !net.running() => "standby (the menu hosts or joins)".to_owned(),
        (Role::Guest, Some(host)) => format!("guest of {host}, from {}", net.local_addr()),
        _ => format!("host on {}", net.local_addr()),
    };
    let hook_at = natives.address(Native::PLAYER_PED_ID);
    let game = Game {
        base,
        end: base + image.size,
        natives,
        pin: engine("pin_object"),
        unpin: engine("unpin_object"),
        ghost: if config.ghost {
            Ghost::Absent { retry_ms: 0 }
        } else {
            Ghost::Off
        },
        config,
        net,
        election: Election::default(),
        last_frame: -1,
        any_frame: -1,
        any_frames: 0,
        reported_frame: -1,
        reported_any: 0,
        ticks: 0,
        model: 0,
        spawn_failures: 0,
        spawns: 0,
        tokens: HashMap::new(),
        ped_ctl: puppet::PedCtl::default(),
        epoch: 0,
        world_seen: 0,
        clock_sets: 0,
        host_clock: crate::clock::HostClock::default(),
        clock_checked_ms: 0,
        clock_off: puppet::Errors::default(),
        weather_set: None,
        weather_sets: 0,
        timing: Timing::new([
            "read", "share", "ghost", "world", "outfit", "vehicle", "crowd",
        ]),
        car: Car::Absent { retry_ms: 0 },
        seated: None,
        own_car: None,
        last_car: None,
        taken_copies: 0,
        cars: 0,
        car_ctl: puppet::CarCtl::default(),
        outfit_read_ms: None,
        outfit_worn: None,
        dress: None,
        dress_retry_ms: 0,
        reported: Instant::now(),
        recorder: crate::stats::Recorder::default(),
        measured: Instant::now(),
        measures: 0,
        second_ticks: 0,
        second_frame: -1,
        second_snaps: 0,
        second_net: (0, 0),
        tick_worst_us: 0,
        meet: false,
        crowd_last_sent: 0,
        outfit_check_ms: 0,
        outfits_read_wrong: 0,
        peer_name: String::new(),
        wrong: Vec::new(),
        far_off: String::new(),
        repeating: Vec::new(),
        drivers_stand_in: 0,
        outfits_unwearable: 0,
        drivers_made_true: 0,
        reported_ticks: 0,
        first: true,
        text: image.text,
        debug: None,
        all: HashMap::new(),
        model_override: None,
        extra_pending: Vec::new(),
        trains: HashMap::new(),
        traffic: Vec::new(),
        extras: Vec::new(),
        cam: None,
        cam_follow: None,
        cam_on: false,
        spot: None,
        calm: false,
        crowd_hd: true,
        crowd_hd_ms: 0,
        calm_frames: 0,
        buf: Box::new([0; 256]),
        held: Vec::new(),
        spot_until: None,
        spot_frames: 0,
        quiet: false,
        crowd_ids: crowd::Ids::default(),
        crowd_sent_ms: 0,
        crowd_sent_keys: Vec::new(),
        crowd_last_at: HashMap::new(),
        speech_watch: crate::speech::Watch::default(),
        speech_say: crate::speech::Say::default(),
        speech_next_ms: 0,
        speech_pending: Vec::new(),
        voice_hashes: None,
        places_ms: 0,
        crowd_kept: HashMap::new(),
        crowd_snapshot: 0,
        crowd_tracks: HashMap::new(),
        crowd_sent_at: HashMap::new(),
        crowd_waiting: false,
        crowd_why: [0; 6],
        crowd_held: 0,
        blips: crate::blips::Blips::new(),
        blip_checked_ms: 0,
        own_view: None,
        own_left_out: 0,
        own_spared: 0,
        scene_flags: 0,
        scene_read_ms: 0,
        follow: Follow::default(),
        crowd_sharing: false,
        crowd_quiet: false,
        heards: crowd::Heards::default(),
        copies: HashMap::new(),
        crowd_orphans: Vec::new(),
        pool: crate::pool::Pool::default(),
        crowd_look_sent: HashMap::new(),
        crowd_outfit_sent: HashMap::new(),
        crowd_outfits: HashMap::new(),
        crowd_unheard: HashMap::new(),
        crowd_dress: None,
        crowd_dressed: 0,
        crowd_dress_failed: 0,
        own_look_ms: 0,
        own_look_sent: (0, 0),
        car_look: None,
        car_look_applied: None,
        crowd_looks: HashMap::new(),
        looks_applied: 0,
        look_items_changed: 0,
        crowd_sent: 0,
        crowd_made: 0,
        crowd_adopted: 0,
        crowd_failed: 0,
        crowd_cleared: 0,
        crowd_clear_last: [[0; 4]; 2],
        car_park: None,
        happen: Happen::default(),
        crowd_vanished: 0,
        crowd_us: [0.0; 3],
        crowd_begun_ms: 0,
        crowd_worst_us: [0.0; 2],
        densities: None,
    };
    let mut game = game;
    if let Some(port) = crate::debug::port(std::env::var("JAXE_COOP_DEBUG").ok().as_deref()) {
        match Debug::start(port) {
            Ok(debug) => {
                game.all = all_natives();
                game.spot = read_spot();
                game.calm = true;
                let port = debug.addr.port();
                tracing::info!(
                    port,
                    natives = game.all.len(),
                    "coop: debug port open on loopback"
                );
                println!("coop           debug port on {}", debug.addr);
                game.debug = Some(debug);
            }
            Err(e) => tracing::error!("coop: debug port {port} not opened: {e}"),
        }
    }
    if std::env::var_os("JAXE_COOP_TRACE").is_some() {
        // SAFETY: the caller's promise.
        unsafe { crate::trace::install(base, base + image.size, &all_natives()) };
    }
    *GAME.lock().unwrap_or_else(|e| e.into_inner()) = Some(game);
    // SAFETY: the caller's promise; `hook_entry` compares the bytes before it writes.
    if let Err(e) = unsafe { crate::host::hook_entry(hook_at, &PLAYER_PED_ID_PROLOGUE, before) } {
        *GAME.lock().unwrap_or_else(|e| e.into_inner()) = None; // closes the socket
        return Err(format!("hook on PLAYER_PED_ID: {e:#}"));
    }
    Ok(format!(
        "{summary}, hook on PLAYER_PED_ID at title+{:#x}",
        hook_at - base
    ))
}

/// Runs before the `PLAYER_PED_ID` handler, in whichever script thread calls it.
unsafe extern "C" fn before(regs: *mut Regs) {
    // SAFETY: the thunk's saved registers; rcx is the native's context.
    let ctx = unsafe { (*regs).rcx } as *const NativeContext;
    // SAFETY: the context the title's script VM passes its natives.
    if ctx.is_null()
        || unsafe { (*ctx).argc } < 0
        || DEAD.load(Ordering::Relaxed)
        || crate::entry::reloading()
    {
        return;
    }
    // Our own PLAYER_PED_ID call comes through here too: never a tick inside a tick.
    if TICKING.swap(true, Ordering::Acquire) {
        return;
    }
    let outcome = std::panic::catch_unwind(|| {
        if let Ok(mut game) = GAME.try_lock()
            && let Some(game) = game.as_mut()
        {
            // SAFETY: on a game script thread, inside a native call of the title's own.
            unsafe { game.tick() };
        }
    });
    if outcome.is_err() {
        DEAD.store(true, Ordering::Relaxed);
        tracing::error!("coop: its tick panicked; co-op is off for the rest of this run");
    }
    TICKING.store(false, Ordering::Release);
}

fn micros(since: Instant) -> u32 {
    since.elapsed().as_micros().min(u128::from(u32::MAX)) as u32
}

impl Game {
    /// # Safety
    /// As [`Natives::call`].
    unsafe fn call(&self, native: Native, args: Args) -> Ret {
        // SAFETY: the caller's promise.
        unsafe { self.natives.call(native, args) }.unwrap_or_default()
    }

    fn timed(&mut self, step: usize, since: Instant) {
        if let Some(slow) = self.timing.add(step, micros(since)) {
            tracing::warn!("coop: slow step: {slow} (tick {})", self.ticks);
        }
    }

    /// # Safety
    /// On a game script thread, inside the title's update.
    unsafe fn tick(&mut self) {
        // SAFETY (the whole body): natives called with the layouts read from their handlers.
        unsafe {
            let frame = self.call(Native::GET_FRAME_COUNT, Args::new()).int();
            // How many frames some script called on (the tick's own thread may not on each).
            if frame != self.any_frame {
                self.any_frame = frame;
                self.any_frames += 1;
            }
            if frame == self.last_frame {
                return;
            }
            let thread = i64::from(self.call(Native::GET_ID_OF_THIS_THREAD, Args::new()).int());
            if thread <= 0 {
                return;
            }
            match self.election.call(i64::from(frame), thread) {
                Verdict::No => return,
                Verdict::Yes => {}
                Verdict::Chosen { frames, candidates } => {
                    tracing::info!(
                        thread,
                        frames,
                        candidates,
                        frame,
                        "coop: its tick runs in this game script thread"
                    );
                }
            }
            self.last_frame = frame;
            self.ticks += 1;
            TICKS.store(self.ticks, Ordering::Relaxed);
            let now = self.net.now_ms();
            let tick_started = Instant::now();
            if !self.control_step() {
                return;
            }

            let t = Instant::now();
            STEP.store(READ, Ordering::Relaxed);
            let local = self.read_local(now);
            self.timed(READ, t);

            let t = Instant::now();
            STEP.store(SHARE, Ordering::Relaxed);
            let own_vehicle = match &local {
                Some(local) if local.move_state == MOVE_VEHICLE && self.vehicles() => {
                    self.read_vehicle(local)
                }
                _ => {
                    // On foot: no vehicle of this player's now. Left set, the one got out of
                    // still counted as this player's: when the other got into it, it was
                    // handed to their copy and taken back every few seconds (one more made
                    // in between, the copy of them driving one not shown).
                    self.own_car = None;
                    None
                }
            };
            let happenings = self.happen_out(now, local.as_ref());
            let (
                sample,
                connected,
                epoch,
                world_in,
                outfit_in,
                car_sample,
                car_in,
                crowd_in,
                looks_in,
                crowd_outfits_in,
                heard,
                peer_now,
            ) = {
                let mut shared = self.net.shared();
                shared.local = local;
                shared.vehicle_out = own_vehicle;
                if shared.connected {
                    shared.happenings_out.extend(happenings);
                }
                (
                    shared.remote.sample(now),
                    shared.connected,
                    shared.epoch,
                    shared.world_in,
                    shared.outfit_in,
                    shared.remote_vehicle.sample(now),
                    shared.vehicle_in,
                    std::mem::take(&mut shared.crowd_in),
                    std::mem::take(&mut shared.looks_in),
                    std::mem::take(&mut shared.crowd_outfits_in),
                    std::mem::take(&mut shared.happenings_in),
                    shared.remote.sender_now(now),
                )
            };
            self.timed(SHARE, t);
            self.blip_step(now, connected, sample.as_ref(), car_sample.as_ref());
            self.follow_step(connected, sample.as_ref(), local.as_ref());

            if self.first && local.is_some() {
                self.first = false;
                // Not after a live reload: the player is where they were playing.
                if self.spot.is_some() && !crate::entry::resumed() {
                    self.spot_until = Some(Instant::now() + std::time::Duration::from_secs(30));
                }
                self.report_first(frame, thread, local.as_ref());
            }
            if let (Some(until), Some(spot), Some(local)) =
                (self.spot_until, self.spot, local.as_ref())
            {
                let off = (0..3)
                    .map(|i| (local.pos[i] - spot[i]).powi(2))
                    .sum::<f32>()
                    .sqrt();
                if off > 5.0 {
                    let me = self.call(Native::PLAYER_PED_ID, Args::new()).entity();
                    let args = Args::new()
                        .entity(me)
                        .vec3(spot)
                        .flag(false)
                        .flag(false)
                        .flag(false)
                        .float(-1.0);
                    self.call(Native::SET_ENTITY_COORDS_NO_OFFSET, args);
                    self.spot_frames = 0;
                    tracing::info!(
                        "coop: debug: player put in the debug zone at ({:.1}, {:.1}, {:.1})",
                        spot[0],
                        spot[1],
                        spot[2]
                    );
                } else {
                    self.spot_frames += 1;
                }
                // There for 5 s of frames, or 30 s gone: the player is free to leave.
                if self.spot_frames > 300 || Instant::now() > until {
                    self.spot_until = None;
                }
            }

            let t = Instant::now();
            STEP.store(GHOST, Ordering::Relaxed);
            self.happen_in(now, heard);
            self.ghost_step(now, connected, sample.as_ref());
            self.timed(GHOST, t);

            let t = Instant::now();
            STEP.store(VEHICLE, Ordering::Relaxed);
            self.vehicle_step(
                now,
                connected,
                sample.as_ref(),
                car_sample.as_ref(),
                car_in,
                own_vehicle,
            );
            self.look_step(now, connected, own_vehicle.as_ref(), looks_in);
            self.timed(VEHICLE, t);

            let t = Instant::now();
            STEP.store(CROWD, Ordering::Relaxed);
            self.crowd_step(
                now,
                sample.as_ref().filter(|_| connected),
                local.as_ref(),
                crowd_in,
            );
            self.timed(CROWD, t);
            if now.saturating_sub(self.places_ms) >= PLACES_EVERY_MS && self.recorder.path.is_some()
            {
                self.places_ms = now;
                self.places(
                    now,
                    peer_now,
                    local.as_ref(),
                    own_vehicle.as_ref(),
                    sample.as_ref(),
                    car_sample.as_ref(),
                );
            }

            let t = Instant::now();
            STEP.store(WORLD, Ordering::Relaxed);
            self.world_step(now, connected, epoch, world_in);
            self.timed(WORLD, t);

            let t = Instant::now();
            STEP.store(OUTFIT, Ordering::Relaxed);
            self.outfit_step(now, local.is_some(), outfit_in);
            self.crowd_outfit_step(now, crowd_outfits_in);
            self.timed(OUTFIT, t);

            if self.quiet {
                self.no_crowd();
            }
            if self.debug.is_some() {
                self.debug_step();
            }

            self.tag_step(local.as_ref());
            if std::mem::take(&mut self.meet) {
                self.meet_step(sample.as_ref().filter(|_| connected));
            }
            self.timing.end_tick();
            self.tick_worst_us = self
                .tick_worst_us
                .max(tick_started.elapsed().as_micros().min(u128::from(u32::MAX)) as u32);
            if self.measured.elapsed().as_millis() >= 1000 {
                self.measure(now, connected, local.as_ref(), sample.as_ref());
            }
            if self.reported.elapsed().as_secs() >= REPORT_EVERY_S {
                self.report(local.as_ref(), sample.as_ref(), thread);
            }
        }
    }

    // -----------------------------------------------------------------------
    // This player
    // -----------------------------------------------------------------------

    /// # Safety
    /// As [`Game::tick`].
    unsafe fn read_local(&mut self, now: u64) -> Option<PlayerState> {
        // SAFETY: as `tick`.
        unsafe {
            let me = self.call(Native::PLAYER_PED_ID, Args::new()).entity();
            if me.is_none() {
                return None;
            }
            let pos = self
                .call(
                    Native::GET_ENTITY_COORDS,
                    Args::new().entity(me).flag(false),
                )
                .vec3();
            let heading = self
                .call(Native::GET_ENTITY_HEADING, Args::new().entity(me))
                .float();
            let vel = self
                .call(
                    Native::GET_ENTITY_SPEED_VECTOR,
                    Args::new().entity(me).flag(false),
                )
                .vec3();
            if self.model == 0 || self.ticks.is_multiple_of(60) {
                self.model = self
                    .call(Native::GET_ENTITY_MODEL, Args::new().entity(me))
                    .u64();
            }
            let on = |native| self.call(native, Args::new().entity(me)).flag();
            let speed = (vel[0] * vel[0] + vel[1] * vel[1]).sqrt();
            let in_vehicle = self
                .call(
                    Native::IS_PED_IN_ANY_VEHICLE,
                    Args::new().entity(me).flag(false).flag(false).flag(false),
                )
                .flag();
            let move_state = if in_vehicle {
                MOVE_VEHICLE
            } else if on(Native::IS_PED_SPRINTING) {
                MOVE_SPRINT
            } else if on(Native::IS_PED_RUNNING) {
                MOVE_RUN
            } else if on(Native::IS_PED_WALKING) {
                MOVE_WALK
            } else if !self.natives.has(Native::IS_PED_WALKING) && speed > 0.5 {
                // Without the natives, from the speed alone.
                if speed > 5.5 {
                    MOVE_SPRINT
                } else if speed > 2.5 {
                    MOVE_RUN
                } else {
                    MOVE_WALK
                }
            } else {
                MOVE_STILL
            };
            let health = self
                .call(Native::GET_ENTITY_HEALTH, Args::new().entity(me))
                .int()
                .clamp(0, 0xFFFF) as u16;
            let finite = pos.iter().chain(&vel).all(|v| v.is_finite()) && heading.is_finite();
            if now.saturating_sub(self.scene_read_ms) >= SCENE_READ_MS {
                self.scene_read_ms = now;
                let mut flags = 0;
                for (native, flag) in [
                    (Native::IS_SCREEN_FADED_OUT, FLAG_FADED),
                    (Native::IS_CUTSCENE_PLAYING, FLAG_CUTSCENE),
                    (Native::IS_PLAYER_SWITCH_IN_PROGRESS, FLAG_SWITCH),
                ] {
                    if self.natives.has(native) && self.call(native, Args::new()).flag() {
                        flags |= flag;
                    }
                }
                if flags != self.scene_flags {
                    tracing::info!(
                        from = self.scene_flags,
                        to = flags,
                        "coop: scene flags (1 faded, 2 cutscene, 4 switch)"
                    );
                }
                self.scene_flags = flags;
            }
            let flags = self.scene_flags;
            finite.then_some(PlayerState {
                t_ms: now as u32,
                pos,
                vel,
                heading,
                model: self.model,
                move_state,
                flags,
                health,
            })
        }
    }

    // -----------------------------------------------------------------------
    // The other player's copy
    // -----------------------------------------------------------------------

    /// # Safety
    /// As [`Game::tick`].
    unsafe fn ghost_step(&mut self, now: u64, connected: bool, sample: Option<&Sample>) {
        let wanted = sample.filter(|s| connected && s.age_ms < crate::session::TIMEOUT_MS);
        let ghost = std::mem::replace(&mut self.ghost, Ghost::Off);
        // SAFETY (the calls below): as `tick`.
        self.ghost = match ghost {
            Ghost::Off => Ghost::Off,
            Ghost::Absent { retry_ms } => match wanted {
                Some(sample) if now >= retry_ms => {
                    let model = self.wanted_model(sample);
                    match unsafe {
                        self.spawn_begin(model, ped_made_at(sample.pos), sample.heading)
                    } {
                        Ok(holder) => Ghost::Pending {
                            holder,
                            frames: 0,
                            model,
                            started: Instant::now(),
                        },
                        Err(why) => self.spawn_failed(now, &why),
                    }
                }
                _ => Ghost::Absent { retry_ms },
            },
            Ghost::Pending {
                holder,
                frames,
                model,
                started,
            } => match unsafe { self.spawn_poll(&holder) } {
                Ok(Some(entity)) => {
                    self.spawns += 1;
                    // A new copy holds nothing yet.
                    (self.happen.armed, self.happen.copy_weapon) = (false, 0);
                    self.spawn_failures = 0;
                    tracing::info!(
                        model = format_args!("{model:#018x}"),
                        frames,
                        ms = started.elapsed().as_millis() as u64,
                        entity = format_args!("{:#x}:{:#x}", entity.0[0], entity.0[1]),
                        "coop: the other player's ped is in the world"
                    );
                    unsafe {
                        self.show(entity);
                        self.call(
                            Native::SET_ENTITY_INVINCIBLE,
                            Args::new().entity(entity).flag(true),
                        );
                        self.call(
                            Native::SET_ENTITY_AS_MISSION_ENTITY,
                            Args::new().entity(entity).flag(true).flag(true),
                        );
                        self.call(
                            Native::TASK_SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
                            Args::new().entity(entity).flag(true),
                        );
                        for native in [
                            Native::SET_PED_KEEP_TASK,
                            Native::SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT,
                        ] {
                            if self.natives.has(native) {
                                let on = native == Native::SET_PED_KEEP_TASK;
                                self.call(native, Args::new().entity(entity).flag(on));
                            }
                        }
                    }
                    self.ped_ctl.steer = puppet::Steer::default();
                    Ghost::Live { entity, model }
                }
                Ok(None) if frames < SPAWN_FRAMES => Ghost::Pending {
                    holder,
                    frames: frames + 1,
                    model,
                    started,
                },
                Ok(None) => {
                    // Releasing a task that still runs corrupts the script heap: it stays held.
                    std::mem::forget(holder);
                    self.spawn_failed(now, "the create task did not finish (left held)")
                }
                Err(why) => self.spawn_failed(now, &why),
            },
            Ghost::Live { entity, model } => match wanted {
                None => {
                    unsafe { self.delete(entity) };
                    tracing::info!(
                        "coop: the other player's ped was removed (no longer connected)"
                    );
                    Ghost::Absent { retry_ms: now }
                }
                Some(sample) => {
                    let gone = self.ticks.is_multiple_of(30)
                        && self.natives.has(Native::DOES_ENTITY_EXIST)
                        && !unsafe {
                            self.call(Native::DOES_ENTITY_EXIST, Args::new().entity(entity))
                        }
                        .flag();
                    let other_model = self.wanted_model(sample) != model;
                    if gone {
                        tracing::warn!(
                            "coop: the other player's ped is gone from the world (the game removed it); creating it again"
                        );
                        Ghost::Absent {
                            retry_ms: now + 2000,
                        }
                    } else if other_model {
                        unsafe { self.delete(entity) };
                        tracing::info!(
                            "coop: the other player changed character; creating their ped again"
                        );
                        Ghost::Absent {
                            retry_ms: now + 500,
                        }
                    } else {
                        // In the other player's vehicle the copy goes where the vehicle goes.
                        let seated = self.seated.is_some_and(|(ped, ..)| ped == entity);
                        if !seated && now >= self.happen.hold_until {
                            let mut ctl = std::mem::take(&mut self.ped_ctl);
                            unsafe { self.drive(&mut ctl, entity, sample, now) };
                            self.ped_ctl = ctl;
                        }
                        Ghost::Live { entity, model }
                    }
                }
            },
        };
    }

    /// The model the other player's ped should have.
    fn wanted_model(&self, sample: &Sample) -> u64 {
        match self.model_override {
            Some(model) => model,
            None if sample.latest.model != 0 => sample.latest.model,
            None => self.model,
        }
    }

    fn spawn_failed(&mut self, now: u64, why: &str) -> Ghost {
        self.spawn_failures += 1;
        if self.spawn_failures >= SPAWN_TRIES {
            tracing::error!(
                why,
                tries = self.spawn_failures,
                "coop: the other player's ped could not be created; no more tries this run"
            );
            Ghost::Off
        } else {
            tracing::warn!(
                why,
                tries = self.spawn_failures,
                "coop: the other player's ped was not created; trying again in 10 s"
            );
            Ghost::Absent {
                retry_ms: now + SPAWN_RETRY_MS,
            }
        }
    }

    /// The script program the current script thread runs, as the title's task
    /// builder finds it: `[tls + 0x1478]`, then its fifth virtual function.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn current_program(&self) -> Result<usize, String> {
        let block = title_tls_block().ok_or("no title TLS block on this thread")?;
        let context = peek_u64(block + 0x1478)
            .filter(|&c| c != 0)
            .ok_or("no script context on this thread")? as usize;
        let vtable = peek_u64(context).ok_or("script context unreadable")? as usize;
        let getter = peek_u64(vtable + 0x20).ok_or("script context vtable unreadable")? as usize;
        if !(self.base..self.end).contains(&getter) {
            return Err(format!(
                "script context's program getter {getter:#x} is outside the title"
            ));
        }
        // SAFETY: the title's own virtual call on its own object, as its task builder
        // (RVA 0x192D3C0) makes it on this thread.
        let program = unsafe {
            let getter: unsafe extern "C" fn(usize) -> usize = std::mem::transmute(getter);
            getter(context)
        };
        if program == 0 {
            Err("the script thread has no program".into())
        } else {
            Ok(program)
        }
    }

    /// The token `program` knows the ped task type by: its type ranges are
    /// 24-byte entries (module, ?, first token, end) at +0x148, counted at
    /// +0x144; a module's 136-byte type records are at `[module + 0x30]`,
    /// each with the type's hash at +0x10.
    fn token_for(&mut self, program: usize, wanted: u64) -> Result<u32, String> {
        if let Some(&token) = self.tokens.get(&(program, wanted)) {
            return Ok(token);
        }
        let started = Instant::now();
        let count = peek_u32(program + 0x144).ok_or("program type table unreadable")?;
        let ranges = peek_u64(program + 0x148).ok_or("program type table unreadable")? as usize;
        let mut searched = 0u32;
        let mut records = vec![0u8; 136 * 4096];
        for i in 0..count.min(64) as usize {
            let mut entry = [0u8; 24];
            if !peek_bytes(ranges + i * 24, &mut entry) {
                continue;
            }
            let module = u64::from_le_bytes(entry[0..8].try_into().unwrap_or_default()) as usize;
            let first = u32::from_le_bytes(entry[16..20].try_into().unwrap_or_default());
            let end = u32::from_le_bytes(entry[20..24].try_into().unwrap_or_default());
            let Some(types) = peek_u64(module + 0x30).map(|v| v as usize) else {
                continue;
            };
            if end < first || end - first > 1_000_000 {
                continue;
            }
            let mut at = first;
            while at < end {
                let n = (end - at).min(4096) as usize;
                if !peek_bytes(types + (at - first) as usize * 136, &mut records[..n * 136]) {
                    break;
                }
                searched += n as u32;
                for k in 0..n {
                    let hash = u64::from_le_bytes(
                        records[k * 136 + 0x10..k * 136 + 0x18]
                            .try_into()
                            .unwrap_or_default(),
                    );
                    if hash == wanted {
                        let token = at + k as u32;
                        self.tokens.insert((program, wanted), token);
                        tracing::info!(
                            program = format_args!("{program:#x}"),
                            token,
                            searched,
                            ms = started.elapsed().as_millis() as u64,
                            wanted = format_args!("{wanted:#018x}"),
                            "coop: task type found in the script program"
                        );
                        return Ok(token);
                    }
                }
                at += n as u32;
            }
        }
        Err(format!(
            "this script program ({program:#x}) has no type {wanted:#018x} ({} ranges, {searched} types, {} ms)",
            count,
            started.elapsed().as_millis()
        ))
    }

    /// Asks the game for a ped of `model` where the other player is, and
    /// holds the task it answers with. (ViceHook's recipe, MIT.)
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn spawn_begin(
        &mut self,
        model: u64,
        pos: [f32; 3],
        heading: f32,
    ) -> Result<Box<[u64; 4]>, String> {
        if model == 0 {
            return Err("no model to create yet".into());
        }
        if !self.natives.has(Native::VI_CREATE_PED_ASYNC) || self.pin == 0 || self.unpin == 0 {
            return Err("the create native or the handle functions are missing".into());
        }
        // SAFETY: as `tick`.
        let program = unsafe { self.current_program() }?;
        let token = self.token_for(program, PED_TASK_TYPE)?;
        // The game's own calls: model, position, heading, true, false, true, (unread), a
        // per-call value (0 works), -15793149, true, two cells (0, 0 work), the type token.
        let args = Args::new()
            .cell(model)
            .vec3(pos)
            .float(heading)
            .flag(true)
            .flag(false)
            .flag(true)
            .cell(0)
            .cell(0)
            .int(-15_793_149)
            .flag(true)
            .cell(0)
            .cell(0)
            .cell(u64::from(token));
        // SAFETY: as `tick`; 14 cells, as the handler reads them.
        let task = unsafe { self.call(Native::VI_CREATE_PED_ASYNC, args) }.u64() as usize;
        let mut head = [0u8; 0x40];
        if !peek_bytes(task, &mut head) {
            return Err(format!("the create native gave no task ({task:#x})"));
        }
        let mut holder = Box::new([0u64; 4]);
        // SAFETY: the script runtime's own strong-handle helper (RVA 0x381A110), on a
        // script thread, with a holder of ours and the task it just made.
        unsafe {
            let pin: unsafe extern "C" fn(*mut u64, usize) = std::mem::transmute(self.pin);
            pin(holder.as_mut_ptr(), task);
        }
        if holder[0] as u32 == 0 {
            return Err("the task could not be held".into());
        }
        tracing::info!(
            model = format_args!("{model:#018x}"),
            token,
            handle = format_args!("{:#010x}", holder[0] as u32),
            "coop: asked the game for the other player's ped"
        );
        Ok(holder)
    }

    /// Where the held task is now (the script heap moves objects) and whether
    /// it finished: status byte at +0x12 (5 done), error at +0x20, the entity
    /// at +0x28.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn spawn_poll(&mut self, holder: &[u64; 4]) -> Result<Option<EntityRef>, String> {
        let handle = holder[0] as u32;
        let block = title_tls_block().ok_or("no title TLS block on this thread")?;
        let heap = peek_u64(block + 0x1470)
            .filter(|&h| h != 0)
            .ok_or("no script heap on this thread")? as usize;
        let slots = peek_u64(heap + 0x1610).ok_or("script heap unreadable")? as usize;
        let stride = peek_u32(heap + 0x161C).ok_or("script heap unreadable")? as usize;
        let slot = peek_u64(slots + ((handle >> 4) & 0xFF_FFFF) as usize * stride)
            .ok_or("handle slot unreadable")?;
        let task = (slot & 0x00FF_FFFF_FFFF_FFFF) as usize;
        let mut bytes = [0u8; 0x40];
        if task == 0 || !peek_bytes(task, &mut bytes) {
            return Ok(None);
        }
        if bytes[0x12] != 5 {
            return Ok(None);
        }
        // Released only once done.
        let mut copy = *holder;
        // SAFETY: the script runtime's release helper (RVA 0x205D410) with the holder
        // its counterpart filled, on a script thread.
        unsafe {
            let unpin: unsafe extern "C" fn(*mut u64) = std::mem::transmute(self.unpin);
            unpin(copy.as_mut_ptr());
        }
        let cell = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or_default());
        if cell(0x20) != 0 {
            return Err("the game refused the create request (error in the task)".into());
        }
        let entity = EntityRef([cell(0x28), cell(0x30)]);
        if entity.is_none() {
            Err("the finished task holds no entity".into())
        } else {
            Ok(Some(entity))
        }
    }

    fn vehicles(&self) -> bool {
        use Native::*;
        self.pin != 0
            && self.unpin != 0
            && [
                GET_VEHICLE_PED_IS_USING,
                GET_PED_IN_VEHICLE_SEAT,
                GET_ENTITY_ROTATION,
                SET_ENTITY_ROTATION,
                VI_CREATE_VEHICLE_ASYNC,
                DELETE_VEHICLE,
                SET_PED_INTO_VEHICLE,
                CLEAR_PED_TASKS_IMMEDIATELY,
            ]
            .into_iter()
            .all(|n| self.natives.has(n))
    }

    /// The vehicle this player is in: where it is, how it moves and tilts, its
    /// model and the player's seat (the last two looked up when the vehicle
    /// changes and once a second).
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn read_vehicle(&mut self, local: &PlayerState) -> Option<VehicleState> {
        // SAFETY: as `tick`.
        unsafe {
            let me = self.call(Native::PLAYER_PED_ID, Args::new()).entity();
            let vehicle = self
                .call(
                    Native::GET_VEHICLE_PED_IS_USING,
                    Args::new().entity(me).flag(false),
                )
                .entity();
            if vehicle.is_none() {
                self.own_car = None;
                return None;
            }
            let known = self
                .own_car
                .filter(|&(entity, ..)| entity == vehicle && !self.ticks.is_multiple_of(60));
            let (model, seat) = match known {
                Some((_, model, seat)) => (model, seat),
                None => {
                    let model = self
                        .call(Native::GET_ENTITY_MODEL, Args::new().entity(vehicle))
                        .u64();
                    let seat = (-1..=6i8)
                        .find(|&s| {
                            self.call(
                                Native::GET_PED_IN_VEHICLE_SEAT,
                                Args::new().entity(vehicle).int(i32::from(s)),
                            )
                            .entity()
                                == me
                        })
                        .unwrap_or(-1);
                    self.own_car = Some((vehicle, model, seat));
                    self.last_car = Some((vehicle, model));
                    (model, seat)
                }
            };
            let pos = self
                .call(
                    Native::GET_ENTITY_COORDS,
                    Args::new().entity(vehicle).flag(false),
                )
                .vec3();
            let heading = self
                .call(Native::GET_ENTITY_HEADING, Args::new().entity(vehicle))
                .float();
            let vel = self
                .call(
                    Native::GET_ENTITY_SPEED_VECTOR,
                    Args::new().entity(vehicle).flag(false),
                )
                .vec3();
            let rot = self
                .call(
                    Native::GET_ENTITY_ROTATION,
                    Args::new().entity(vehicle).int(2),
                )
                .vec3();
            let steer = if self.natives.has(Native::GET_VEHICLE_STEERING_ANGLE) {
                self.call(
                    Native::GET_VEHICLE_STEERING_ANGLE,
                    Args::new().entity(vehicle),
                )
                .float()
            } else {
                0.0
            };
            let input = if seat == -1 {
                self.car_input(vehicle)
            } else {
                None
            };
            let ok = pos.iter().chain(&vel).chain(&rot).all(|v| v.is_finite())
                && heading.is_finite()
                && model != 0;
            ok.then_some(VehicleState {
                state: PlayerState {
                    t_ms: local.t_ms,
                    pos,
                    vel,
                    heading,
                    model,
                    move_state: MOVE_VEHICLE,
                    flags: 0,
                    health: 0,
                },
                pitch: rot[0],
                roll: rot[1],
                seat,
                steer: if steer.is_finite() {
                    steer.clamp(-1.5, 1.5)
                } else {
                    0.0
                },
                input,
            })
        }
    }

    /// The controls the game took for `vehicle` this frame: none unless every one reads.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn car_input(&self, vehicle: EntityRef) -> Option<CarInput> {
        if !self
            .natives
            .has(Native::TRY_GET_VEHICLE_CONTROL_INPUT_VALUE)
        {
            return None;
        }
        let read = |key: u32| {
            let mut cell = 0u64;
            let args = Args::new()
                .entity(vehicle)
                .cell(u64::from(key))
                .cell(&mut cell as *mut u64 as u64);
            // SAFETY: as `tick`; the out cell lives across the call.
            let ok = unsafe { self.call(Native::TRY_GET_VEHICLE_CONTROL_INPUT_VALUE, args) }.flag();
            let v = f32::from_bits(cell as u32);
            (ok && v.is_finite()).then_some(v)
        };
        Some(CarInput {
            throttle: read(INPUT_THROTTLE)?,
            brake: read(INPUT_BRAKE)?,
            steer: read(INPUT_STEER)?,
            handbrake: read(INPUT_HANDBRAKE)?,
        })
    }

    /// Holds a driver's controls on `vehicle` for this frame (the game lets them go each frame).
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn set_car_input(&self, vehicle: EntityRef, input: &CarInput) {
        for (key, v) in [
            (INPUT_THROTTLE, input.throttle),
            (INPUT_BRAKE, input.brake),
            (INPUT_STEER, input.steer),
            (INPUT_HANDBRAKE, input.handbrake),
        ] {
            // SAFETY: as `tick`.
            unsafe {
                self.call(
                    Native::SET_VEHICLE_CONTROL_INPUT_FLOAT,
                    Args::new()
                        .entity(vehicle)
                        .cell(u64::from(key))
                        .float(v)
                        .int(0),
                )
            };
        }
    }

    /// Asks the game for a vehicle of `model` and holds the task it answers
    /// with. (ViceHook's recipe, MIT: a 96-byte block as the game's own calls
    /// fill it, then the cancel token and the type token.)
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn vehicle_begin(
        &mut self,
        model: u64,
        pos: [f32; 3],
        heading: f32,
    ) -> Result<Box<[u64; 4]>, String> {
        if model == 0 {
            return Err("no vehicle model".into());
        }
        // SAFETY: as `tick`.
        unsafe {
            let program = self.current_program()?;
            let token = self.token_for(program, VEHICLE_TASK_TYPE)?;
            let pair =
                |low: f32, high: f32| u64::from(low.to_bits()) | u64::from(high.to_bits()) << 32;
            let mut cells = [0u64; 14];
            cells[0] = model;
            cells[3] = 0xFFFF_FFFF_0000_0000; // -1 at +0x1C
            cells[4] = pair(pos[0], pos[1]); // position at +0x20
            cells[5] = u64::from(pos[2].to_bits());
            cells[6] = u64::from(heading.to_bits()); // heading at +0x30
            cells[7] = 0x1_0100; // flags at +0x38
            cells[10] = 0xBF80_0000_0000_0000; // -1.0 at +0x54
            cells[13] = u64::from(token);
            let mut args = Args::new();
            for cell in cells {
                args = args.cell(cell);
            }
            let task = self.call(Native::VI_CREATE_VEHICLE_ASYNC, args).u64() as usize;
            self.hold(task)
        }
    }

    /// Takes the copy out of the other player's vehicle, if it sits in it.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn unseat(&mut self) {
        let Some((ped, ..)) = self.seated.take() else {
            return;
        };
        if matches!(&self.ghost, Ghost::Live { entity, .. } if *entity == ped) {
            // SAFETY: as `tick`. On foot again, the next frame's walk puts it where they are.
            unsafe {
                self.call(
                    Native::CLEAR_PED_TASKS_IMMEDIATELY,
                    Args::new().entity(ped).flag(false).flag(false),
                )
            };
            self.ped_ctl.steer = puppet::Steer::default();
        }
    }

    /// The other player got out of their vehicle: their copy climbs out as they did and is
    /// left to it a moment; without the native it is taken out at once.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn leave_car(&mut self, now: u64) {
        let ghost = match &self.ghost {
            Ghost::Live { entity, .. } => Some(*entity),
            _ => None,
        };
        match self.seated {
            Some((ped, ..))
                if Some(ped) == ghost && self.natives.has(Native::TASK_LEAVE_ANY_VEHICLE) =>
            {
                // SAFETY: as `tick`.
                unsafe {
                    self.call(
                        Native::TASK_LEAVE_ANY_VEHICLE,
                        Args::new().entity(ped).int(0).int(0),
                    )
                };
                self.seated = None;
                self.happen.hold_until = now + LEAVE_MS;
                self.ped_ctl.steer = puppet::Steer::default();
            }
            // SAFETY: as `tick`.
            _ => unsafe { self.unseat() },
        }
    }

    /// What this player did since the last frame that the other side should see happen:
    /// a ragdoll (a run of starts while it lasts), a shot, getting into a vehicle, out of
    /// one, a hit. Read from the game each frame; numbered and sent until heard by the session.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn happen_out(&mut self, now: u64, local: Option<&PlayerState>) -> Vec<Happening> {
        let mut out = Vec::new();
        let Some(local) = local else {
            self.happen.health = None;
            return out;
        };
        let t_ms = local.t_ms;
        let mut send = |what: What, happen: &mut Happen| {
            happen.sent[usize::from(what.kind()).min(6)] += 1;
            out.push(Happening {
                id: 0,
                t_ms,
                subject: 0,
                what,
            });
        };
        // SAFETY (the calls below): as `tick`.
        unsafe {
            let me = self.call(Native::PLAYER_PED_ID, Args::new()).entity();
            let has = |n| self.natives.has(n);
            if has(Native::IS_PED_RAGDOLL) {
                let ragdoll = self
                    .call(Native::IS_PED_RAGDOLL, Args::new().entity(me))
                    .flag();
                if ragdoll
                    && (!self.happen.ragdoll
                        || now.saturating_sub(self.happen.ragdoll_sent_ms) >= RAGDOLL_RESEND_MS)
                {
                    self.happen.ragdoll_sent_ms = now;
                    send(
                        What::Ragdoll {
                            start: true,
                            min_ms: RAGDOLL_PIECE_MS,
                            max_ms: RAGDOLL_PIECE_MS,
                            push: [0.0; 3],
                        },
                        &mut self.happen,
                    );
                } else if !ragdoll && self.happen.ragdoll {
                    send(
                        What::Ragdoll {
                            start: false,
                            min_ms: 0,
                            max_ms: 0,
                            push: [0.0; 3],
                        },
                        &mut self.happen,
                    );
                }
                self.happen.ragdoll = ragdoll;
            }
            if has(Native::IS_PED_SHOOTING)
                && now.saturating_sub(self.happen.shot_ms) >= SHOT_GAP_MS
                && self
                    .call(Native::IS_PED_SHOOTING, Args::new().entity(me))
                    .flag()
            {
                self.happen.shot_ms = now;
                let mut weapon = 0u64;
                if has(Native::GET_CURRENT_PED_WEAPON) {
                    let args = Args::new()
                        .entity(me)
                        .cell(&mut weapon as *mut u64 as u64)
                        .int(0)
                        .flag(false);
                    self.call(Native::GET_CURRENT_PED_WEAPON, args);
                }
                let mut hit = [0u64; 2];
                let impact = has(Native::GET_PED_LAST_WEAPON_IMPACT_COORD)
                    && self
                        .call(
                            Native::GET_PED_LAST_WEAPON_IMPACT_COORD,
                            Args::new().entity(me).cell(hit.as_mut_ptr() as u64),
                        )
                        .flag();
                let target = if impact {
                    [
                        f32::from_bits(hit[0] as u32),
                        f32::from_bits((hit[0] >> 32) as u32),
                        f32::from_bits(hit[1] as u32),
                    ]
                } else {
                    // Nothing hit (or unknown): a point far along where the player faces.
                    [
                        local.pos[0] - local.heading.sin() * 50.0,
                        local.pos[1] + local.heading.cos() * 50.0,
                        local.pos[2] + 0.5,
                    ]
                };
                if target.iter().all(|v| v.is_finite()) {
                    send(
                        What::Shot {
                            weapon: weapon as u32,
                            target,
                        },
                        &mut self.happen,
                    );
                }
            }
            if has(Native::IS_PED_GETTING_INTO_A_VEHICLE) {
                let getting_in = self
                    .call(
                        Native::IS_PED_GETTING_INTO_A_VEHICLE,
                        Args::new().entity(me),
                    )
                    .flag();
                if getting_in && !self.happen.getting_in {
                    let seat = if has(Native::GET_SEAT_PED_IS_TRYING_TO_ENTER) {
                        self.call(
                            Native::GET_SEAT_PED_IS_TRYING_TO_ENTER,
                            Args::new().entity(me),
                        )
                        .int()
                        .clamp(-1, 15) as i8
                    } else {
                        -1
                    };
                    self.happen.seat = seat;
                    send(
                        What::Enter {
                            vehicle: 0,
                            seat,
                            warp: false,
                        },
                        &mut self.happen,
                    );
                }
                self.happen.getting_in = getting_in;
            }
            let in_vehicle = local.move_state == MOVE_VEHICLE;
            if self.happen.in_vehicle && !in_vehicle {
                send(
                    What::Exit {
                        seat: self.happen.seat,
                        warp: false,
                    },
                    &mut self.happen,
                );
            }
            self.happen.in_vehicle = in_vehicle;
            if let Some(before) = self.happen.health
                && local.health < before
            {
                send(
                    What::Damage {
                        health: local.health,
                        armour: 0,
                        weapon: 0,
                    },
                    &mut self.happen,
                );
            }
            self.happen.health = Some(local.health);
        }
        // SAFETY: as `tick`.
        out.extend(unsafe { self.speech_out(now, local) });
        out
    }

    /// Looks, every `speech::POLL_MS`, at what this player and (the host) its shared peds
    /// near either player are saying; a new line becomes a happening. The guest also mutes
    /// again the copies that spoke a while ago.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn speech_out(&mut self, now: u64, local: &PlayerState) -> Vec<Happening> {
        use crate::speech::{MUTE_AFTER_MS, POLL_MS, RADIUS_M};
        let mut out = Vec::new();
        let needed = [
            Native::_GET_LAST_PLAYED_SPEECH_FOR_PED,
            Native::_GET_PLAYING_SPEECH_CONTEXT,
        ];
        if !self.config.speech
            || now < self.speech_next_ms
            || !needed.iter().all(|&n| self.natives.has(n))
        {
            return out;
        }
        self.speech_next_ms = now + POLL_MS;
        // SAFETY (the calls below): as `tick`.
        unsafe {
            let me = self.call(Native::PLAYER_PED_ID, Args::new()).entity();
            let mut peds = vec![(0u32, me)];
            if self.config.role == Role::Host {
                let ghost_at = match &self.ghost {
                    Ghost::Live { entity, .. } => Some(
                        self.call(
                            Native::GET_ENTITY_COORDS,
                            Args::new().entity(*entity).flag(false),
                        )
                        .vec3(),
                    ),
                    _ => None,
                };
                for &(id, ped) in &self.crowd_sent_keys {
                    if id == 0
                        || !self
                            .call(Native::DOES_ENTITY_EXIST, Args::new().entity(ped))
                            .flag()
                    {
                        continue;
                    }
                    let at = self
                        .call(
                            Native::GET_ENTITY_COORDS,
                            Args::new().entity(ped).flag(false),
                        )
                        .vec3();
                    let near = puppet::distance(at, local.pos) <= RADIUS_M
                        || ghost_at.is_some_and(|g| puppet::distance(at, g) <= RADIUS_M);
                    if near {
                        peds.push((u32::from(id), ped));
                    }
                }
            }
            for (subject, ped) in peds {
                let read = |n| self.call(n, Args::new().entity(ped)).u64() as u32;
                let playing = read(Native::_GET_PLAYING_SPEECH_CONTEXT);
                let last = read(Native::_GET_LAST_PLAYED_SPEECH_FOR_PED);
                // The voice hash (voice_hash): the copy is given it before it says the line.
                let voice = if playing != 0 {
                    self.voice_hash(ped)
                } else {
                    0
                };
                if let Some(line) = self.speech_watch.look(now, subject, playing, last, voice) {
                    tracing::info!(
                        subject,
                        context = format!("{:#x}", line.context),
                        "coop: speech out"
                    );
                    out.push(Happening {
                        id: 0,
                        t_ms: local.t_ms,
                        subject,
                        what: What::Speech {
                            voice,
                            context: line.context,
                            line: 0,
                        },
                    });
                }
            }
            self.speech_watch
                .forget_older(now.saturating_sub(MUTE_AFTER_MS));
            if self.config.role == Role::Guest && self.natives.has(Native::STOP_PED_SPEAKING) {
                for subject in self.speech_say.to_mute(now) {
                    if let Some(ped) = self.speech_ped(subject) {
                        self.call(
                            Native::STOP_PED_SPEAKING,
                            Args::new().entity(ped).flag(true),
                        );
                    }
                }
            }
        }
        out
    }

    /// The ped that says a line sent about `subject`: the other player's copy (0), else the
    /// copy of that crowd entry.
    fn speech_ped(&self, subject: u32) -> Option<EntityRef> {
        if subject == 0 {
            return match &self.ghost {
                Ghost::Live { entity, .. } => Some(*entity),
                _ => None,
            };
        }
        let id = u16::try_from(subject).ok()?;
        self.copies
            .get(&id)
            .filter(|c| !c.vehicle)
            .and_then(|c| c.body.entity())
    }

    /// Every audio metadata object of manager 0 (`[0x14764E3A0]`): address -> hash, the
    /// rows of `audio-objects.tsv`, a count per type byte, and the chunk count.
    ///
    /// # Safety
    /// As [`Game::tick`].
    #[allow(clippy::type_complexity)]
    unsafe fn audio_objects(
        &self,
    ) -> Result<(HashMap<u64, u32>, String, HashMap<u8, u32>, u32), &'static str> {
        let table = self.base + 0x764_E3A0;
        let mgr = peek_u64(table)
            .filter(|&m| m != 0)
            .ok_or("no audio manager 0")? as usize;
        let chunks = peek_u64(mgr + 0x58).ok_or("no chunks")? as usize;
        let count = peek_u32(mgr + 0x60).ok_or("no count")? & 0xFFFF;
        let mut rows = String::from(
            "hash	chunk	value	type	object
",
        );
        let mut objects: HashMap<u64, u32> = HashMap::new();
        let mut kinds: HashMap<u8, u32> = HashMap::new();
        for c in 0..count as usize {
            // A chunk: +0x10 data, +0x1C u32 count and +0x28 a table of {hash u32,
            // offset u32} (0x4E7E340/0x4E7E380, the path taken with no chunk named).
            let chunk = chunks + c * 0xF8;
            let data = peek_u64(chunk + 0x10).unwrap_or(0) as usize;
            let n = peek_u32(chunk + 0x1C).unwrap_or(0) as usize;
            let table = peek_u64(chunk + 0x28).unwrap_or(0) as usize;
            let mut entries = vec![0u8; n.min(1 << 20) * 8];
            if !peek_bytes(table, &mut entries) {
                continue;
            }
            for e in entries.chunks(8) {
                let hash = u32::from_le_bytes(e[0..4].try_into().unwrap());
                let value = u64::from(u32::from_le_bytes(e[4..8].try_into().unwrap()));
                let object = data + value as usize;
                let mut kind = [0u8; 1];
                let kind = if peek_bytes(object, &mut kind) {
                    kind[0]
                } else {
                    0xFF
                };
                *kinds.entry(kind).or_default() += 1;
                objects.insert(object as u64, hash);
                rows += &format!(
                    "{hash:#010x}	{c}	{value:#x}	{kind:#04x}	{object:#x}
"
                );
            }
        }
        Ok((objects, rows, kinds, count))
    }

    /// A ped's voice as SET_AMBIENT_VOICE_NAME stores it (0x4C04000): CPed (0x526E340 on
    /// the entity ref), its component 8 (0xA60AF0, speech), that component's virtual +0x48
    /// (the voice slot), the slot's +0x20 (the voice object). (cped, comp, slot, object).
    ///
    /// # Safety
    /// As [`Game::tick`]; `ped` a live ped.
    unsafe fn voice_object(&self, ped: EntityRef) -> (usize, usize, usize, u64) {
        unsafe {
            let cped_of: unsafe extern "C" fn(*const [u64; 2]) -> usize =
                std::mem::transmute(self.base + 0x526_E340);
            let comp_of: unsafe extern "C" fn(usize, u32) -> usize =
                std::mem::transmute(self.base + 0xA6_0AF0);
            let cped = cped_of(&ped.0);
            let comp = if cped != 0 { comp_of(cped, 8) } else { 0 };
            let slot = match (comp != 0)
                .then(|| peek_u64(comp))
                .flatten()
                .and_then(|vt| peek_u64(vt as usize + 0x48))
            {
                Some(f) if (self.base..self.end).contains(&(f as usize)) => {
                    let f: unsafe extern "C" fn(usize) -> usize = std::mem::transmute(f as usize);
                    f(comp)
                }
                _ => 0,
            };
            let voice = if slot != 0 {
                peek_u64(slot + 0x20).unwrap_or(0)
            } else {
                0
            };
            (cped, comp, slot, voice)
        }
    }

    /// A ped's voice hash (0 when it has none or it is not in the table).
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn voice_hash(&mut self, ped: EntityRef) -> u32 {
        unsafe {
            if self.voice_hashes.is_none() {
                self.voice_hashes = Some(self.audio_objects().map(|t| t.0).unwrap_or_default());
            }
            let (_, _, _, object) = self.voice_object(ped);
            self.voice_hashes
                .as_ref()
                .and_then(|m| m.get(&object).copied())
                .unwrap_or(0)
        }
    }

    /// Has the copy of `subject` say a line: in the sender's voice, the same context.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn speech_in(
        &mut self,
        now: u64,
        subject: u32,
        voice: u32,
        context: u32,
        line: u32,
    ) -> bool {
        if !self.config.speech || !self.natives.has(Native::PLAY_PED_AMBIENT_SPEECH_NATIVE) {
            return false;
        }
        let Some(ped) = self.speech_ped(subject) else {
            tracing::info!(
                subject,
                context = format!("{context:#x}"),
                "coop: speech in, no copy to say it"
            );
            return false;
        };
        if !self.speech_say.admit(now, subject, context) {
            return false;
        }
        // SAFETY (the calls below): as `tick`.
        unsafe {
            if self.natives.has(Native::STOP_PED_SPEAKING) {
                self.call(
                    Native::STOP_PED_SPEAKING,
                    Args::new().entity(ped).flag(false),
                );
            }
        }
        // Said at the next tick: in the same frame as the unmute the game refuses it
        // (seen in game: said=false; a frame later the same call speaks).
        self.speech_pending.push((subject, voice, context, line));
        true
    }

    /// Says the lines whose copies were unmuted at the last tick.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn speech_say_pending(&mut self) {
        for (subject, voice, context, line) in std::mem::take(&mut self.speech_pending) {
            let Some(ped) = self.speech_ped(subject) else {
                continue;
            };
            // SAFETY: as `tick`.
            let said = unsafe { self.say(ped, context, voice, line) };
            tracing::info!(
                subject,
                said,
                voice = format!("{voice:#x}"),
                context = format!("{context:#x}"),
                "coop: speech in"
            );
        }
    }

    /// Has `ped` say `context`, first in `voice` when that is not 0. Whether the game took it.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn say(&self, ped: EntityRef, context: u32, voice: u32, line: u32) -> bool {
        unsafe {
            if voice != 0 && self.natives.has(Native::SET_AMBIENT_VOICE_NAME) {
                self.call(
                    Native::SET_AMBIENT_VOICE_NAME,
                    Args::new().entity(ped).cell(u64::from(voice)),
                );
            }
            if self.natives.has(Native::STOP_PED_SPEAKING) {
                self.call(
                    Native::STOP_PED_SPEAKING,
                    Args::new().entity(ped).flag(false),
                );
            }
            let request = crate::speech::request(context, voice, line as i32);
            // The request is read during the call only.
            self.call(
                Native::PLAY_PED_AMBIENT_SPEECH_NATIVE,
                Args::new().entity(ped).cell(request.as_ptr() as u64),
            )
            .flag()
        }
    }

    /// Plays the other player's happenings on their copy: a ragdoll as a ragdoll (and a
    /// death as a long one), a shot as a bullet from the copy to where theirs went, getting
    /// in as a walk to their car's copy when it is here. Getting out needs nothing here: the
    /// vehicle step sees them out and plays it.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn happen_in(&mut self, now: u64, heard: Vec<Heard>) {
        // SAFETY: as `tick`.
        unsafe { self.speech_say_pending() };
        let ghost = match &self.ghost {
            Ghost::Live { entity, .. } => Some(*entity),
            _ => None,
        };
        for h in heard {
            let late = now.saturating_sub(h.arrival_ms).min(u64::from(u32::MAX)) as u32;
            let age = h.age_ms.saturating_add(late);
            let event = h.event;
            let play = age <= event.what.max_age_ms();
            if !play {
                tracing::info!(
                    kind = event.what.kind(),
                    age,
                    on_arrival = h.age_ms,
                    "coop: a happening came too late to play"
                );
            }
            if !play && !event.what.apply_late() {
                self.happen.stale += 1;
                continue;
            }
            if !play {
                self.happen.late_applied += 1;
            }
            if let What::Speech {
                voice,
                context,
                line,
            } = event.what
            {
                // SAFETY: as `tick`.
                if play && unsafe { self.speech_in(now, event.subject, voice, context, line) } {
                    self.happen.played[6] += 1;
                }
                continue;
            }
            let Some(ped) = ghost.filter(|_| event.subject == 0) else {
                continue;
            };
            let kind = usize::from(event.what.kind()).min(6);
            // SAFETY (the calls below): as `tick`.
            let done = unsafe {
                match event.what {
                    What::Ragdoll {
                        start: true,
                        min_ms,
                        max_ms,
                        ..
                    } if play && self.seated.is_none() => self.ragdoll(ped, min_ms, max_ms, now),
                    What::Damage { health: 0, .. } if self.seated.is_none() => {
                        self.ragdoll(ped, DEAD_RAGDOLL_MS, DEAD_RAGDOLL_MS, now)
                    }
                    What::Shot { weapon, target }
                        if play && self.natives.has(Native::SHOOT_SINGLE_BULLET_BETWEEN_COORDS) =>
                    {
                        self.arm(ped, weapon);
                        let at = self
                            .call(
                                Native::GET_ENTITY_COORDS,
                                Args::new().entity(ped).flag(false),
                            )
                            .vec3();
                        // From just out of the copy's body (towards the target), so the
                        // bullet does not stop in it.
                        let d = [
                            target[0] - at[0],
                            target[1] - at[1],
                            target[2] - at[2] - 0.6,
                        ];
                        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(0.01);
                        let out = (0.8 / len).min(1.0);
                        let from = [
                            at[0] + d[0] * out,
                            at[1] + d[1] * out,
                            at[2] + 0.6 + d[2] * out,
                        ];
                        // No damage: only the shooter's own game deals it. No owner either:
                        // a bullet owned by the copy is never fired (seen in game: no hit,
                        // no impact), one owned by nobody is.
                        let nobody = EntityRef([0, 0]);
                        let args = Args::new()
                            .vec3(from)
                            .vec3(target)
                            .int(0)
                            .flag(true)
                            .cell(u64::from(weapon))
                            .entity(nobody)
                            .flag(true)
                            .float(-1.0)
                            .flag(false);
                        self.call(Native::SHOOT_SINGLE_BULLET_BETWEEN_COORDS, args);
                        true
                    }
                    What::Enter {
                        seat, warp: false, ..
                    } if play
                        && self.seated.is_none()
                        && self.natives.has(Native::TASK_ENTER_VEHICLE) =>
                    {
                        match &self.car {
                            Car::Live { entity, .. } => {
                                let args = Args::new()
                                    .entity(ped)
                                    .entity(*entity)
                                    .int(ENTER_MS as i32)
                                    .int(i32::from(seat))
                                    .float(1.0)
                                    .int(0);
                                self.call(Native::TASK_ENTER_VEHICLE, args);
                                self.happen.entering_until = now + ENTER_MS;
                                self.happen.hold_until = now + ENTER_MS;
                                true
                            }
                            // No copy of their car yet (they get into one of the world's): the copy
                            // gets into the vehicle beside it, which becomes their copy when the
                            // vehicle's updates come (a world car is taken over, a crowd copy too).
                            _ => match self.vehicle_beside(ped) {
                                Some(vehicle) => {
                                    let args = Args::new()
                                        .entity(ped)
                                        .entity(vehicle)
                                        .int(ENTER_MS as i32)
                                        .int(i32::from(seat))
                                        .float(1.0)
                                        .int(0);
                                    self.call(Native::TASK_ENTER_VEHICLE, args);
                                    self.happen.entering_until = now + ENTER_MS;
                                    self.happen.hold_until = now + ENTER_MS;
                                    true
                                }
                                None => false,
                            },
                        }
                    }
                    _ => false,
                }
            };
            if done {
                self.happen.played[kind] += 1;
            } else if play
                && matches!(
                    event.what,
                    What::Ragdoll { start: true, .. } | What::Shot { .. }
                )
            {
                self.happen.failed += 1;
            }
        }
    }

    /// Puts a weapon in the copy's hands: the one the player shot with if the copy has it,
    /// else its best. It is first given the police officer's set (the game's loadout
    /// `lo_police_officer`, the way its own scripts arm peds), once.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn arm(&mut self, ped: EntityRef, weapon: u32) {
        const LOADOUT: u32 = 0xADBC_0C67; // joaat("lo_police_officer")
        const REASON: u32 = 0x0665_32DD; // joaat("LoadOut")
        const UNARMED: u32 = 0x5595_784F;
        let n = |x| self.natives.has(x);
        if !(n(Native::GIVE_WEAPON_COLLECTION_TO_PED)
            && n(Native::SET_CURRENT_PED_WEAPON)
            && n(Native::GET_BEST_PED_WEAPON))
        {
            return;
        }
        // SAFETY (the calls below): as `tick`.
        unsafe {
            if !self.happen.armed {
                self.happen.armed = true;
                self.call(
                    Native::GIVE_WEAPON_COLLECTION_TO_PED,
                    Args::new()
                        .entity(ped)
                        .cell(u64::from(LOADOUT))
                        .cell(u64::from(REASON)),
                );
            }
            // What it holds, asked each time: the set is given over a frame or more, so an
            // equip right after giving it can find nothing yet.
            let held = || {
                let mut held = 0u64;
                self.call(
                    Native::GET_CURRENT_PED_WEAPON,
                    Args::new()
                        .entity(ped)
                        .cell(&mut held as *mut u64 as u64)
                        .int(0)
                        .flag(false),
                );
                held as u32
            };
            if !n(Native::GET_CURRENT_PED_WEAPON) {
                return;
            }
            let equip = |w: u32| {
                self.call(
                    Native::SET_CURRENT_PED_WEAPON,
                    Args::new()
                        .entity(ped)
                        .cell(u64::from(w))
                        .flag(true)
                        .int(0)
                        .flag(false)
                        .flag(false)
                        .int(4),
                )
            };
            let now_held = held();
            let wanted = if weapon != 0 && weapon != UNARMED {
                weapon
            } else {
                now_held
            };
            if now_held == wanted && now_held != UNARMED {
                return;
            }
            equip(wanted);
            if held() != wanted {
                let best = self
                    .call(
                        Native::GET_BEST_PED_WEAPON,
                        Args::new().entity(ped).flag(false).flag(true),
                    )
                    .u64() as u32;
                if best != 0 && best != UNARMED {
                    equip(best);
                }
            }
            self.happen.copy_weapon = held();
        }
    }

    /// Throws the copy into a ragdoll for `min_ms` to `max_ms` and leaves it to it.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn ragdoll(&mut self, ped: EntityRef, min_ms: u16, max_ms: u16, now: u64) -> bool {
        if !self.natives.has(Native::REQUEST_RAGDOLL_FOR_PED) {
            return false;
        }
        // The request block: kind `relax` (go limp where it stands), then the two times.
        let mut block = [0u64; 16];
        block[0] = 0x4349_E22B | u64::from(min_ms) << 32;
        block[1] = u64::from(max_ms.max(min_ms));
        // SAFETY: as `tick`; the block lives across the call.
        let ok = unsafe {
            self.call(
                Native::REQUEST_RAGDOLL_FOR_PED,
                Args::new().entity(ped).cell(block.as_mut_ptr() as u64),
            )
        }
        .flag();
        if ok {
            self.happen.hold_until = self
                .happen
                .hold_until
                .max(now + u64::from(max_ms.max(min_ms)) + 300);
            self.ped_ctl.steer = puppet::Steer::default();
        }
        ok
    }

    /// Spawns no crowd this frame: every population density at zero.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn no_crowd(&mut self) {
        let found = self.densities.get_or_insert_with(|| {
            let read: Vec<f32> = DENSITY_RVAS
                .iter()
                .filter_map(|&rva| peek_u32(self.base + rva).map(f32::from_bits))
                .collect();
            let sane =
                read.len() == DENSITY_RVAS.len() && read.iter().all(|v| (0.0..=10.0).contains(v));
            if sane {
                tracing::info!(?read, "coop: the density multipliers");
                read
            } else {
                tracing::warn!(
                    ?read,
                    "coop: the density multipliers are not where they were: left alone"
                );
                Vec::new()
            }
        });
        if !found.is_empty() {
            for &rva in &DENSITY_RVAS {
                // SAFETY: the title's own data (checked readable and plausible above), an
                // aligned f32 the game reads each frame; written on its update thread.
                unsafe { std::ptr::write_volatile((self.base + rva) as *mut f32, 0.0) };
            }
        }
        for native in [
            Native::SET_PED_DENSITY_MULTIPLIER_THIS_FRAME,
            Native::SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME,
            Native::SET_AMBIENT_PED_DENSITY_MULTIPLIER_THIS_FRAME,
            Native::SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
            Native::SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
            Native::SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
        ] {
            if self.natives.has(native) {
                // SAFETY: as `tick`.
                unsafe { self.call(native, Args::new().float(0.0)) };
            }
        }
    }

    /// Gives the game its density multipliers back as they were found.
    fn crowd_back(&mut self) {
        if let Some(found) = self.densities.as_ref().filter(|f| !f.is_empty()) {
            for (&rva, &v) in DENSITY_RVAS.iter().zip(found) {
                // SAFETY: as in `no_crowd`.
                unsafe { std::ptr::write_volatile((self.base + rva) as *mut f32, v) };
            }
        }
    }

    /// Removes a ped or vehicle of the game's own crowd: made a mission entity first
    /// (the game deletes none of its own otherwise), a vehicle's occupants before it.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn remove_ambient(&self, entity: EntityRef, vehicle: bool) {
        // SAFETY: as `tick`.
        unsafe {
            let mission = |e: EntityRef| {
                self.call(
                    Native::SET_ENTITY_AS_MISSION_ENTITY,
                    Args::new().entity(e).flag(true).flag(true),
                );
            };
            if vehicle {
                for seat in -1..=6 {
                    let ped = self
                        .call(
                            Native::GET_PED_IN_VEHICLE_SEAT,
                            Args::new().entity(entity).int(seat),
                        )
                        .entity();
                    if !ped.is_none()
                        && !self
                            .call(Native::IS_PED_A_PLAYER, Args::new().entity(ped))
                            .flag()
                    {
                        mission(ped);
                        self.delete(ped);
                    }
                }
                mission(entity);
                self.delete_vehicle(entity);
            } else {
                mission(entity);
                self.delete(entity);
            }
        }
    }

    /// # Safety
    /// As [`Game::tick`].
    /// Makes a vehicle of this world the other player's copy: kept (a mission entity),
    /// unbreakable, its engine on, emptied of all but players and the copy.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn adopt_vehicle(&self, entity: EntityRef) {
        let ghost = match &self.ghost {
            Ghost::Live { entity, .. } => Some(*entity),
            _ => None,
        };
        // SAFETY: as `tick`.
        unsafe {
            for seat in -1..=6 {
                let ped = self
                    .call(
                        Native::GET_PED_IN_VEHICLE_SEAT,
                        Args::new().entity(entity).int(seat),
                    )
                    .entity();
                if !ped.is_none()
                    && Some(ped) != ghost
                    && !self
                        .call(Native::IS_PED_A_PLAYER, Args::new().entity(ped))
                        .flag()
                {
                    self.call(
                        Native::SET_ENTITY_AS_MISSION_ENTITY,
                        Args::new().entity(ped).flag(true).flag(true),
                    );
                    self.delete(ped);
                }
            }
            self.call(
                Native::SET_ENTITY_AS_MISSION_ENTITY,
                Args::new().entity(entity).flag(true).flag(true),
            );
            self.call(
                Native::SET_ENTITY_INVINCIBLE,
                Args::new().entity(entity).flag(true),
            );
            if self.natives.has(Native::SET_VEHICLE_ENGINE_ON) {
                self.call(
                    Native::SET_VEHICLE_ENGINE_ON,
                    Args::new().entity(entity).flag(true).flag(true).flag(false),
                );
            }
        }
    }

    unsafe fn delete_vehicle(&self, entity: EntityRef) {
        let mut reference = entity.0;
        // SAFETY: as `tick`; DELETE_VEHICLE takes a pointer to the reference.
        unsafe {
            self.call(
                Native::DELETE_VEHICLE,
                Args::new().cell(reference.as_mut_ptr() as u64),
            )
        };
    }

    /// Keeps the other player's vehicle here while they are in one: made when
    /// they get in, moved every frame, the copy seated in it; left parked when
    /// they get out, removed when they take another or leave. When the vehicle
    /// they are in is this player's own (they ride with this player), the copy
    /// is seated in that one and no other is made.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn vehicle_step(
        &mut self,
        now: u64,
        connected: bool,
        player: Option<&Sample>,
        sample: Option<&Sample>,
        newest: Option<VehicleState>,
        own: Option<VehicleState>,
    ) {
        if !self.vehicles() {
            return;
        }
        // In a vehicle or not: the last word of their own updates, however old (a late or
        // lost vehicle update alone does not take the copy out). Not the vehicle updates'
        // age once theirs are a moment late: on foot and standing they come slowly, and the
        // copy was put back in the vehicle they had left at each gap (and its driver's seat,
        // which this player was taking).
        let in_vehicle = player.is_none_or(|p| p.latest.move_state == MOVE_VEHICLE);
        // Nothing at all from them (their game froze: seen in the playtest, 2-3.5 s at a
        // time): the vehicle is kept, for up to `VEHICLE_SILENT_MS`, not got out of.
        let silent = player.is_none_or(|p| p.age_ms >= VEHICLE_FRESH_MS / 3);
        let wanted = sample
            .filter(|s| {
                let fresh = s.age_ms < VEHICLE_FRESH_MS || (silent && s.age_ms < VEHICLE_SILENT_MS);
                connected && in_vehicle && fresh && s.latest.model != 0
            })
            .zip(newest);
        let ghost = match &self.ghost {
            Ghost::Live { entity, .. } => Some(*entity),
            _ => None,
        };
        if wanted.is_none() && self.seated.is_some() {
            // Out of their own vehicle's copy, or out of this player's vehicle (riding along).
            let theirs = matches!(&self.car, Car::Live { entity, .. } if self.seated.is_some_and(|(_, v, _)| v == *entity));
            // SAFETY: as `tick`. Got out: the copy climbs out (left to it a moment), or is taken out.
            unsafe { self.leave_car(now) };
            // Parked where their own stopped, not where this copy got to behind it. Out of this
            // player's vehicle, their own copy (parked earlier) stays where it is: moved to where
            // they got out, it landed on both players.
            self.car_park = if theirs { newest } else { None };
            tracing::info!("coop: the other player got out of their vehicle");
        }
        // Their vehicle is this player's own: the same model where this player's vehicle is
        // (not the copy of theirs this player sits in, which is moved as usual).
        let replica = match &self.car {
            Car::Live { entity, .. } => Some(*entity),
            _ => None,
        };
        let shared = match (wanted, own, self.own_car) {
            (Some((sample, _)), Some(mine), Some((vehicle, model, my_seat)))
                if sample.latest.model == model && replica != Some(vehicle) =>
            {
                let speed = (mine.state.vel[0].powi(2) + mine.state.vel[1].powi(2)).sqrt();
                // Once riding along, a wider margin to stop (the copy's place lags theirs).
                let riding = self.seated.is_some_and(|(_, v, _)| v == vehicle);
                let margin = if riding {
                    8.0 + speed * 0.6
                } else {
                    4.0 + speed * 0.4
                };
                (puppet::distance(sample.pos, mine.state.pos) < margin)
                    .then_some((vehicle, my_seat))
            }
            _ => None,
        };
        if let (Some((vehicle, my_seat)), Some((_, newest))) = (shared, wanted) {
            // No copy of the vehicle is made, ghost or not yet.
            if let Some(ped) = ghost
                && newest.seat != my_seat
                && self.seated != Some((ped, vehicle, newest.seat))
            {
                // SAFETY: as `tick`.
                unsafe {
                    self.call(
                        Native::SET_PED_INTO_VEHICLE,
                        Args::new()
                            .entity(ped)
                            .entity(vehicle)
                            .int(i32::from(newest.seat)),
                    )
                };
                self.seated = Some((ped, vehicle, newest.seat));
                tracing::info!(
                    seat = newest.seat,
                    "coop: the other player's ped was put in this player's vehicle (they ride along)"
                );
            }
            return;
        }
        let car = std::mem::replace(&mut self.car, Car::Absent { retry_ms: 0 });
        // SAFETY (the calls below): as `tick`.
        self.car = match car {
            Car::Absent { retry_ms } => match wanted {
                Some((sample, _))
                    if now >= retry_ms
                        && let Some(car) =
                            unsafe { self.taken_from_us(sample.latest.model, sample.pos) } =>
                {
                    // They drove off in a vehicle of this world (the one this player left, or
                    // one of the crowd): it becomes their copy, so the copy that got in stays
                    // in (removed and made anew, it was thrown out and seated again).
                    unsafe { self.adopt_vehicle(car) };
                    if self.last_car.is_some_and(|(c, _)| c == car) {
                        self.last_car = None;
                    }
                    tracing::info!(
                        "coop: the other player took a vehicle of ours: it is their copy now"
                    );
                    (
                        self.car_ctl.placed,
                        self.car_ctl.far_since,
                        self.car_ctl.task_ms,
                        self.car_ctl.braking,
                    ) = (false, None, 0, false);
                    Car::Live {
                        entity: car,
                        model: sample.latest.model,
                    }
                }
                Some((sample, _))
                    if now >= retry_ms
                        && let Some(id) =
                            self.copy_of_model_near(sample.latest.model, sample.pos) =>
                {
                    // They got into a vehicle of the crowd: its copy here becomes theirs (no
                    // second one made beside it).
                    let mut copy = self.copies.remove(&id).expect("listed above");
                    // Not made again from what is still heard of it.
                    self.heards.by_id.remove(&id);
                    let entity = copy.body.entity().expect("live");
                    if let Some(Made::Live(ped)) = copy.driver.take() {
                        unsafe { self.delete(ped) };
                    }
                    tracing::info!(
                        id,
                        "coop: the other player got into a crowd vehicle: its copy is theirs now"
                    );
                    (
                        self.car_ctl.placed,
                        self.car_ctl.far_since,
                        self.car_ctl.task_ms,
                        self.car_ctl.braking,
                    ) = (false, None, 0, false);
                    Car::Live {
                        entity,
                        model: sample.latest.model,
                    }
                }
                // A vehicle of this player's of their model near where they are, still driven
                // by this player (getting out, or their copy of it a few metres off): the one
                // they are in. Waited for (taken above once this player is out), not made anew
                // beside it.
                Some((sample, _))
                    if now >= retry_ms
                        && unsafe { self.ours_near(sample.latest.model, sample.pos) } =>
                {
                    Car::Absent {
                        retry_ms: now + 250,
                    }
                }
                Some((sample, _)) if now >= retry_ms => match unsafe {
                    self.vehicle_begin(sample.latest.model, sample.pos, sample.heading)
                } {
                    Ok(holder) => Car::Pending {
                        holder,
                        frames: 0,
                        model: sample.latest.model,
                    },
                    Err(why) => {
                        tracing::warn!("coop: the other player's vehicle: {why}");
                        Car::Absent {
                            retry_ms: now + SPAWN_RETRY_MS,
                        }
                    }
                },
                _ => Car::Absent { retry_ms },
            },
            Car::Pending {
                holder,
                frames,
                model,
            } => match unsafe { self.spawn_poll(&holder) } {
                Ok(Some(entity)) => {
                    self.cars += 1;
                    tracing::info!(
                        model = format_args!("{model:#018x}"),
                        frames,
                        entity = format_args!("{:#x}:{:#x}", entity.0[0], entity.0[1]),
                        "coop: the other player's vehicle is in the world"
                    );
                    unsafe {
                        self.show(entity);
                        self.call(
                            Native::SET_ENTITY_INVINCIBLE,
                            Args::new().entity(entity).flag(true),
                        );
                        self.call(
                            Native::SET_ENTITY_AS_MISSION_ENTITY,
                            Args::new().entity(entity).flag(true).flag(true),
                        );
                        if self.natives.has(Native::SET_VEHICLE_ENGINE_ON) {
                            self.call(
                                Native::SET_VEHICLE_ENGINE_ON,
                                Args::new().entity(entity).flag(true).flag(true).flag(false),
                            );
                        }
                    }
                    (
                        self.car_ctl.placed,
                        self.car_ctl.far_since,
                        self.car_ctl.task_ms,
                        self.car_ctl.braking,
                    ) = (false, None, 0, false);
                    Car::Live { entity, model }
                }
                Ok(None) if frames < SPAWN_FRAMES => Car::Pending {
                    holder,
                    frames: frames + 1,
                    model,
                },
                Ok(None) => {
                    std::mem::forget(holder);
                    tracing::warn!(
                        "coop: the other player's vehicle: the create task did not finish (left held)"
                    );
                    Car::Absent {
                        retry_ms: now + SPAWN_RETRY_MS,
                    }
                }
                Err(why) => {
                    tracing::warn!("coop: the other player's vehicle: {why}");
                    Car::Absent {
                        retry_ms: now + SPAWN_RETRY_MS,
                    }
                }
            },
            Car::Live { entity, model } => {
                let gone = self.ticks.is_multiple_of(30)
                    && self.natives.has(Native::DOES_ENTITY_EXIST)
                    && !unsafe { self.call(Native::DOES_ENTITY_EXIST, Args::new().entity(entity)) }
                        .flag();
                match wanted {
                    _ if gone => {
                        self.seated = None;
                        tracing::warn!(
                            "coop: the other player's vehicle is gone from the world (the game removed it)"
                        );
                        Car::Absent {
                            retry_ms: now + 2000,
                        }
                    }
                    _ if self.own_car.is_some_and(|(car, ..)| car == entity)
                        && !matches!(wanted, Some((s, _)) if s.latest.model == model && self.seated.is_some_and(|(_, v, _)| v == entity)) =>
                    {
                        // This player got into the copy (the other has left it): it is this
                        // player's vehicle now, kept and no longer moved.
                        self.taken_copies += 1;
                        tracing::info!(
                            "coop: this player took the other player's parked vehicle; it is theirs now"
                        );
                        Car::Absent {
                            retry_ms: now + SPAWN_RETRY_MS,
                        }
                    }
                    _ if !connected => {
                        unsafe {
                            self.unseat();
                            self.delete_vehicle(entity);
                        }
                        tracing::info!(
                            "coop: the other player's vehicle was removed (no longer connected)"
                        );
                        Car::Absent { retry_ms: now }
                    }
                    // They got out (the copy was taken out above): it stays where they left it.
                    None => {
                        if let Some(park) = self.car_park.take() {
                            let place = Args::new()
                                .entity(entity)
                                .vec3(park.state.pos)
                                .flag(false)
                                .flag(false)
                                .flag(false)
                                .float(-1.0);
                            unsafe {
                                self.call(Native::SET_ENTITY_COORDS_NO_OFFSET, place);
                                self.call(
                                    Native::SET_ENTITY_ROTATION,
                                    Args::new()
                                        .entity(entity)
                                        .vec3([park.pitch, park.roll, park.state.heading])
                                        .int(2)
                                        .flag(false),
                                );
                                self.call(
                                    Native::SET_ENTITY_VELOCITY,
                                    Args::new().entity(entity).vec3([0.0; 3]),
                                );
                            }
                        }
                        Car::Live { entity, model }
                    }
                    Some((sample, _)) if sample.latest.model != model => {
                        unsafe {
                            self.unseat();
                            self.delete_vehicle(entity);
                        }
                        tracing::info!("coop: the other player took another vehicle; creating it");
                        Car::Absent { retry_ms: now }
                    }
                    Some((sample, newest)) => {
                        unsafe {
                            // Nothing new for a while: the car runs on under its own physics
                            // (not pinned, not stopped in the air) until updates come again.
                            if sample.mode != Mode::Held {
                                let driver = self
                                    .seated
                                    .filter(|&(_, car, seat)| car == entity && seat == -1)
                                    .map(|(ped, ..)| ped);
                                let mut ctl = std::mem::take(&mut self.car_ctl);
                                self.drive_car(&mut ctl, entity, driver, newest.input, sample, now);
                                self.car_ctl = ctl;
                            }
                            // Walking to it and getting in: left to that (a while), not put in.
                            let entering = |ped| {
                                now < self.happen.entering_until
                                    && self.natives.has(Native::IS_PED_GETTING_INTO_A_VEHICLE)
                                    && self
                                        .call(
                                            Native::IS_PED_GETTING_INTO_A_VEHICLE,
                                            Args::new().entity(ped),
                                        )
                                        .flag()
                            };
                            if let Some(ped) = ghost
                                && self.seated != Some((ped, entity, newest.seat))
                                && !entering(ped)
                            {
                                let args = Args::new()
                                    .entity(ped)
                                    .entity(entity)
                                    .int(i32::from(newest.seat));
                                self.call(Native::SET_PED_INTO_VEHICLE, args);
                                self.seated = Some((ped, entity, newest.seat));
                                tracing::info!(
                                    seat = newest.seat,
                                    "coop: the other player's ped was put in their vehicle"
                                );
                            }
                        }
                        Car::Live { entity, model }
                    }
                }
            }
        };
    }

    /// Moves the other player's car so that it drives like a car: with the copy
    /// at the wheel and the player's controls known, it is driven with those
    /// controls (steering and throttle bent a little toward where the player is);
    /// with the copy at the wheel and no controls, the game's driving task drives it (throttle, wheels,
    /// steering, suspension) toward where the player will be, and its velocity
    /// is nudged only when it falls behind; with nobody at the wheel it is
    /// pulled by its velocity and turned by its heading. It is placed outright
    /// only when far off or stuck.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn drive_car(
        &self,
        ctl: &mut puppet::CarCtl,
        entity: EntityRef,
        driver: Option<EntityRef>,
        input: Option<CarInput>,
        sample: &Sample,
        now: u64,
    ) {
        let dt_s = (now.saturating_sub(ctl.frame_ms) as f32 / 1000.0).min(0.1);
        ctl.frame_ms = now;
        // SAFETY: as `tick`.
        unsafe {
            let at = self
                .call(
                    Native::GET_ENTITY_COORDS,
                    Args::new().entity(entity).flag(false),
                )
                .vec3();
            let off = puppet::distance(at, sample.pos);
            ctl.errors.add(off);
            let on_screen = self.natives.has(Native::IS_ENTITY_ON_SCREEN)
                && self
                    .call(Native::IS_ENTITY_ON_SCREEN, Args::new().entity(entity))
                    .flag();
            let speed = sample.vel.iter().map(|v| v * v).sum::<f32>().sqrt();
            // Frozen while its car stands (put there, not left to fall: where the ground under
            // it is not loaded here, a standing copy fell 9 m and was put back each second, and
            // a standing one bobbed); let go when the car moves.
            if ctl.frozen {
                if speed < puppet::CAR_STOPPED && off <= puppet::CAR_SETTLED_M.max(1.0) {
                    return;
                }
                self.call(
                    Native::FREEZE_ENTITY_POSITION,
                    Args::new().entity(entity).flag(false),
                );
                ctl.frozen = false;
                if speed < puppet::CAR_STOPPED {
                    ctl.placed = false; // moved while standing: put where it stands now
                }
            }
            if off > puppet::CAR_STUCK_M {
                ctl.far_since.get_or_insert(now);
            } else {
                ctl.far_since = None;
            }
            // In sight it is given longer to be pulled back before it counts as stuck.
            let stuck_ms = if on_screen {
                puppet::CAR_STUCK_SEEN_MS
            } else {
                puppet::CAR_STUCK_MS
            };
            let stuck = ctl
                .far_since
                .is_some_and(|since| now.saturating_sub(since) >= stuck_ms);
            // In sight, a car put back outright is seen to jump and turn: it is pulled back
            // by its velocity instead, unless very far off (or stuck, below).
            let far =
                puppet::car_snaps(off, speed) && (!on_screen || off > puppet::CAR_SNAP_SEEN_M);
            let current = self
                .call(
                    Native::GET_ENTITY_SPEED_VECTOR,
                    Args::new().entity(entity).flag(false),
                )
                .vec3();
            // Both standing, a little apart: put where the car stands, unseen.
            let copy_still = (current[0].powi(2) + current[1].powi(2)).sqrt() < puppet::CAR_STOPPED;
            if speed < puppet::CAR_STOPPED && copy_still && off > puppet::CAR_SETTLED_M {
                ctl.still_since.get_or_insert(now);
            } else {
                ctl.still_since = None;
            }
            let settled = ctl
                .still_since
                .is_some_and(|since| now.saturating_sub(since) >= puppet::CAR_SETTLED_MS)
                && self.natives.has(Native::IS_ENTITY_ON_SCREEN)
                && !on_screen;
            if !ctl.placed || stuck || far || settled {
                ctl.still_since = None;
                let only_settled = settled && !stuck && !far;
                if ctl.placed && only_settled {
                    ctl.snaps_settled += 1;
                } else if ctl.placed {
                    if stuck {
                        ctl.snaps_stuck += 1
                    } else {
                        ctl.snaps_far += 1
                    }
                    if now.saturating_sub(ctl.snap_logged_ms) >= 1000 {
                        ctl.snap_logged_ms = now;
                        tracing::info!(
                            off = format_args!("{off:.2}"),
                            speed = format_args!("{speed:.1}"),
                            why = if stuck { "stuck" } else { "far" },
                            driver = driver.is_some(),
                            seen = on_screen,
                            "coop: a car's copy was placed outright"
                        );
                    }
                }
                // Rotation first: setting it stops the car (seen in the game), so the velocity goes last.
                // Never left frozen from before (a pooled car taken again keeps it).
                self.call(
                    Native::FREEZE_ENTITY_POSITION,
                    Args::new().entity(entity).flag(false),
                );
                let place = Args::new()
                    .entity(entity)
                    .vec3(sample.pos)
                    .flag(false)
                    .flag(false)
                    .flag(false)
                    .float(-1.0);
                self.call(Native::SET_ENTITY_COORDS_NO_OFFSET, place);
                let rotation = [sample.tilt[0], sample.tilt[1], sample.heading];
                self.call(
                    Native::SET_ENTITY_ROTATION,
                    Args::new().entity(entity).vec3(rotation).int(2).flag(false),
                );
                self.call(
                    Native::SET_ENTITY_VELOCITY,
                    Args::new().entity(entity).vec3(sample.vel),
                );
                if ctl.placed && !only_settled {
                    ctl.snaps += 1;
                }
                ctl.placed = true;
                ctl.far_since = None;
                ctl.task_ms = 0;
                ctl.nudging = false;
                if speed < puppet::CAR_STOPPED {
                    self.call(
                        Native::FREEZE_ENTITY_POSITION,
                        Args::new().entity(entity).flag(true),
                    );
                    ctl.frozen = true;
                }
                return;
            }
            // Its car's tilt, when far from the copy's (flipped, on its side, up a ramp), now
            // and then: the rotation call stops the car, so its velocity is given back.
            if now.saturating_sub(ctl.tilted_ms) >= 250 {
                let rot = self
                    .call(
                        Native::GET_ENTITY_ROTATION,
                        Args::new().entity(entity).int(2),
                    )
                    .vec3();
                let apart = |a: f32, b: f32| puppet::angle_between(a, b);
                if apart(rot[0], sample.tilt[0]) > puppet::CAR_TILT_FROM
                    || apart(rot[1], sample.tilt[1]) > puppet::CAR_TILT_FROM
                {
                    ctl.tilted_ms = now;
                    let rotation = [sample.tilt[0], sample.tilt[1], sample.heading];
                    self.call(
                        Native::SET_ENTITY_ROTATION,
                        Args::new().entity(entity).vec3(rotation).int(2).flag(false),
                    );
                    self.call(
                        Native::SET_ENTITY_VELOCITY,
                        Args::new().entity(entity).vec3(current),
                    );
                }
            }
            let (command, nudging) =
                puppet::car_command(sample.pos, sample.vel, at, current, ctl.nudging);
            if let (Some(_), Some(input)) = (
                driver,
                input.filter(|_| self.natives.has(Native::SET_VEHICLE_CONTROL_INPUT_FLOAT)),
            ) {
                let heading = self
                    .call(Native::GET_ENTITY_HEADING, Args::new().entity(entity))
                    .float();
                let input =
                    puppet::car_input_toward(input, sample.pos, sample.heading, at, heading);
                self.set_car_input(entity, &input);
                self.ease_heading(entity, sample.heading, dt_s);
                ctl.inputs += 1;
                ctl.nudging = nudging;
                if let Some(velocity) = command {
                    ctl.nudged += 1;
                    self.call(
                        Native::SET_ENTITY_VELOCITY,
                        Args::new().entity(entity).vec3(velocity),
                    );
                }
                return;
            }
            let tasks = driver.is_some()
                && self
                    .natives
                    .has(Native::TASK_VEHICLE_DRIVE_STRAIGHT_TO_POINT)
                && self.natives.has(Native::TASK_VEHICLE_TEMP_ACTION);
            ctl.nudging = nudging;
            if nudging {
                ctl.nudged += 1;
            }
            if let (true, Some(ped)) = (tasks, driver) {
                if now.saturating_sub(ctl.task_ms) >= puppet::CAR_TASK_MS {
                    ctl.task_ms = now;
                    if speed < puppet::CAR_STOPPED {
                        if !ctl.braking {
                            ctl.braking = true;
                            self.call(
                                Native::TASK_VEHICLE_TEMP_ACTION,
                                Args::new().entity(ped).entity(entity).int(27).int(10_000),
                            );
                            ctl.tasks += 1;
                        }
                    } else {
                        ctl.braking = false;
                        let lead = puppet::car_lead(sample.pos, sample.vel, sample.heading);
                        let args = Args::new()
                            .entity(ped)
                            .entity(entity)
                            .vec3(lead)
                            .float(speed)
                            .float(2.0)
                            .cell(0)
                            .flag(false);
                        self.call(Native::TASK_VEHICLE_DRIVE_STRAIGHT_TO_POINT, args);
                        ctl.tasks += 1;
                    }
                }
                // The driver steers, but a velocity given slides the car sideways (seen as
                // gliding, and a heading up to 50° off measured against the true cars): it is
                // also turned to the way the car faces, eased (the heading keeps the velocity).
                self.ease_heading(entity, sample.heading, dt_s);
                if let Some(velocity) = command {
                    self.call(
                        Native::SET_ENTITY_VELOCITY,
                        Args::new().entity(entity).vec3(velocity),
                    );
                }
            } else {
                // Nobody at the wheel: its velocity is all that moves it.
                let heading = self
                    .call(Native::GET_ENTITY_HEADING, Args::new().entity(entity))
                    .float();
                let heading = puppet::car_yaw(heading, sample.heading, dt_s)
                    .rem_euclid(std::f32::consts::TAU);
                // The heading keeps the velocity (the rotation does not), so it goes first anyway.
                self.call(
                    Native::SET_ENTITY_HEADING,
                    Args::new().entity(entity).float(heading),
                );
                let velocity = match command {
                    Some(v) => Some(v),
                    None if speed >= puppet::CAR_STOPPED => {
                        Some([sample.vel[0], sample.vel[1], current[2]])
                    }
                    None => None,
                };
                if let Some(velocity) = velocity {
                    self.call(
                        Native::SET_ENTITY_VELOCITY,
                        Args::new().entity(entity).vec3(velocity),
                    );
                }
            }
        }
    }

    /// Turns a car's copy toward `target` (radians), eased over `dt_s`, when it is off
    /// by more than a little (closer, its driver's own steering is left alone).
    ///
    /// # Safety
    /// As [`Game::tick`].
    /// A copy put on its car's path this frame (frozen, so the game's physics does not
    /// move it between): for what is towed or runs on rails.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn carry_car(&self, ctl: &mut puppet::CarCtl, entity: EntityRef, sample: &Sample) {
        // SAFETY: as `tick`.
        unsafe {
            if !ctl.frozen {
                self.call(
                    Native::FREEZE_ENTITY_POSITION,
                    Args::new().entity(entity).flag(true),
                );
                ctl.frozen = true;
            }
            let place = Args::new()
                .entity(entity)
                .vec3(sample.pos)
                .flag(false)
                .flag(false)
                .flag(false)
                .float(-1.0);
            self.call(Native::SET_ENTITY_COORDS_NO_OFFSET, place);
            let rotation = [sample.tilt[0], sample.tilt[1], sample.heading];
            self.call(
                Native::SET_ENTITY_ROTATION,
                Args::new().entity(entity).vec3(rotation).int(2).flag(false),
            );
            ctl.placed = true;
        }
    }

    unsafe fn ease_heading(&self, entity: EntityRef, target: f32, dt_s: f32) {
        // SAFETY: as `tick`.
        unsafe {
            // A car (nearly) standing is left to its wheels: turned in place it jitters.
            let v = self
                .call(
                    Native::GET_ENTITY_SPEED_VECTOR,
                    Args::new().entity(entity).flag(false),
                )
                .vec3();
            if (v[0] * v[0] + v[1] * v[1]).sqrt() < puppet::CAR_TURN_FROM {
                return;
            }
            let heading = self
                .call(Native::GET_ENTITY_HEADING, Args::new().entity(entity))
                .float();
            if puppet::angle_between(heading, target) > puppet::CAR_HEADING_FREE {
                let to = puppet::car_yaw(heading, target, dt_s).rem_euclid(std::f32::consts::TAU);
                self.call(
                    Native::SET_ENTITY_HEADING,
                    Args::new().entity(entity).float(to),
                );
            }
        }
    }

    /// A held task's first bytes once it is done (status byte 5 at +0x12), `None`
    /// while it runs. The script heap moves objects: the handle's slot says
    /// where the task is now.
    fn task_done(&self, holder: &[u64; 4]) -> Result<Option<[u8; 0x40]>, String> {
        let handle = holder[0] as u32;
        let block = title_tls_block().ok_or("no title TLS block on this thread")?;
        let heap = peek_u64(block + 0x1470)
            .filter(|&h| h != 0)
            .ok_or("no script heap on this thread")? as usize;
        let slots = peek_u64(heap + 0x1610).ok_or("script heap unreadable")? as usize;
        let stride = peek_u32(heap + 0x161C).ok_or("script heap unreadable")? as usize;
        let slot = peek_u64(slots + ((handle >> 4) & 0xFF_FFFF) as usize * stride)
            .ok_or("handle slot unreadable")?;
        let task = (slot & 0x00FF_FFFF_FFFF_FFFF) as usize;
        let mut bytes = [0u8; 0x40];
        if task == 0 || !peek_bytes(task, &mut bytes) || bytes[0x12] != 5 {
            return Ok(None);
        }
        Ok(Some(bytes))
    }

    /// Holds a task a native just answered with, as the game's scripts hold theirs.
    ///
    /// # Safety
    /// As [`Game::tick`]; `task` is what an async native returned in this tick.
    unsafe fn hold(&self, task: usize) -> Result<Box<[u64; 4]>, String> {
        let mut head = [0u8; 0x40];
        if !peek_bytes(task, &mut head) {
            return Err(format!("the native gave no task ({task:#x})"));
        }
        let mut holder = Box::new([0u64; 4]);
        // SAFETY: the script runtime's own strong-handle helper (RVA 0x381A110), on a
        // script thread, with a holder of ours and the task just made.
        unsafe {
            let pin: unsafe extern "C" fn(*mut u64, usize) = std::mem::transmute(self.pin);
            pin(holder.as_mut_ptr(), task);
        }
        if holder[0] as u32 == 0 {
            Err("the task could not be held".into())
        } else {
            Ok(holder)
        }
    }

    /// Lets a finished task go.
    ///
    /// # Safety
    /// As [`Game::tick`]; the task is done (letting a running one go corrupts the script heap).
    unsafe fn let_go(&self, mut holder: Box<[u64; 4]>) {
        // SAFETY: the script runtime's release helper (RVA 0x205D410) with the holder
        // its counterpart filled, on a script thread.
        unsafe {
            let unpin: unsafe extern "C" fn(*mut u64) = std::mem::transmute(self.unpin);
            unpin(holder.as_mut_ptr());
        }
    }

    fn outfits(&self) -> bool {
        use Native::*;
        self.pin != 0
            && self.unpin != 0
            && [
                REQUEST_OUTFIT_COLLECTION,
                RELEASE_OUTFIT_COLLECTION,
                COPY_PED_OUTFIT_TO_COLLECTION,
                GET_ELEMENTS_OF_OUTFIT,
                INSERT_OUTFIT_COLLECTION_ITEM,
                FETCH_OUTFIT_COLLECTION_KITS_ASYNC,
                ADD_INVENTORY_ITEM_TO_PED,
            ]
            .into_iter()
            .all(|n| self.natives.has(n))
    }

    /// What `ped` wears: every kit of its outfit (body and head kits too) and each
    /// kit's state, as the game lists them.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn read_outfit(&self, ped: EntityRef) -> Option<Outfit> {
        // SAFETY: as `tick`. The list is a script array the game makes (count at +8,
        // element size at +0x10, elements from +0x28), read before this tick ends:
        // nothing holds it afterwards.
        unsafe {
            let collection = self
                .call(Native::REQUEST_OUTFIT_COLLECTION, Args::new())
                .u64() as u32;
            if collection as u16 == 0xFFFF {
                return None;
            }
            let mut out = [0u64; 4];
            let copied = self
                .call(
                    Native::COPY_PED_OUTFIT_TO_COLLECTION,
                    Args::new().entity(ped).cell(u64::from(collection)),
                )
                .flag();
            let listed = copied
                && self
                    .call(
                        Native::GET_ELEMENTS_OF_OUTFIT,
                        Args::new()
                            .cell(u64::from(collection))
                            .cell(out.as_mut_ptr() as u64)
                            .int(1),
                    )
                    .flag();
            self.call(
                Native::RELEASE_OUTFIT_COLLECTION,
                Args::new().cell(u64::from(collection)),
            );
            if !listed {
                return None;
            }
            let array = out[0] as usize;
            let count = peek_u32(array + 8)? as usize;
            if peek_u32(array + 0x10)? != 8 || count == 0 || count > 4096 {
                return None;
            }
            let mut bytes = vec![0u8; count.min(crate::proto::OUTFIT_ITEMS) * 8];
            if !peek_bytes(array + 0x28, &mut bytes) {
                return None;
            }
            let items: Vec<u64> = bytes
                .chunks_exact(8)
                .map(|c| u64::from_le_bytes(c.try_into().unwrap_or_default()))
                .filter(|&i| i != 0)
                .collect();
            (!items.is_empty()).then(|| Outfit::new(&items))
        }
    }

    /// The mod items fitted on `vehicle` (its paint, livery, tint, wheels, parts), as the
    /// game lists them: a script array of item hashes. `None` if it gave none.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn mod_items(&self, vehicle: EntityRef) -> Option<Vec<u32>> {
        if !self.natives.has(Native::GET_MOD_ITEMS_ON_VEHICLE) {
            return None;
        }
        // SAFETY: as `tick`; the array is the script heap's, read before this tick ends.
        unsafe {
            let mut out = [0u64; 4];
            self.call(
                Native::GET_MOD_ITEMS_ON_VEHICLE,
                Args::new().entity(vehicle).cell(out.as_mut_ptr() as u64),
            );
            let array = out[0] as usize;
            if array == 0 {
                return None;
            }
            let count = peek_u32(array + 8)? as usize;
            let stride = peek_u32(array + 0x10)? as usize;
            if !(4..=0x10).contains(&stride) || count > 256 {
                tracing::warn!(
                    count,
                    stride,
                    "coop: a vehicle's mod item list is not as expected"
                );
                return None;
            }
            let mut bytes = vec![0u8; count * stride];
            if !peek_bytes(array + 0x28, &mut bytes) {
                return None;
            }
            Some(
                bytes
                    .chunks_exact(stride)
                    .map(|c| u32::from_le_bytes(c[..4].try_into().unwrap_or_default()))
                    .filter(|&i| i != 0)
                    .collect(),
            )
        }
    }

    /// `vehicle`'s look to send: its mod items and dirt.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn read_look(&self, kind: u8, id: u16, vehicle: EntityRef, model: u64) -> Option<Look> {
        // SAFETY: as `tick`.
        unsafe {
            let items = self.mod_items(vehicle)?;
            let dirt = if self.natives.has(Native::GET_VEHICLE_DIRT_LEVEL) {
                self.call(Native::GET_VEHICLE_DIRT_LEVEL, Args::new().entity(vehicle))
                    .float()
            } else {
                0.0
            };
            let dirt = if dirt.is_finite() {
                dirt.clamp(0.0, 1.0)
            } else {
                0.0
            };
            Some(Look::new(kind, id, model, dirt, &items))
        }
    }

    /// Makes `vehicle` look as `look` says: takes off the items it has that the look
    /// has not, fits the look's it has not (an item replaces its slot's), sets the dirt.
    /// The number of items changed.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn apply_look(&self, vehicle: EntityRef, look: &Look) -> usize {
        if !self.natives.has(Native::ADD_MOD_ITEM_TO_VEHICLE)
            || !self.natives.has(Native::REMOVE_MOD_ITEM_FROM_VEHICLE)
        {
            return 0;
        }
        // SAFETY: as `tick`.
        unsafe {
            let Some(now) = self.mod_items(vehicle) else {
                return 0;
            };
            let want = look.items();
            let mut changed = 0;
            for &item in now.iter().filter(|i| !want.contains(i)) {
                self.call(
                    Native::REMOVE_MOD_ITEM_FROM_VEHICLE,
                    Args::new().entity(vehicle).int(item as i32),
                );
                changed += 1;
            }
            for &item in want.iter().filter(|i| !now.contains(i)) {
                self.call(
                    Native::ADD_MOD_ITEM_TO_VEHICLE,
                    Args::new().entity(vehicle).int(item as i32).flag(false),
                );
                changed += 1;
            }
            if self.natives.has(Native::SET_VEHICLE_DIRT_LEVEL) {
                self.call(
                    Native::SET_VEHICLE_DIRT_LEVEL,
                    Args::new().entity(vehicle).float(look.dirt),
                );
            }
            changed
        }
    }

    /// The vehicles (`vehicles`) or peds near `ped`, as the game lists them
    /// (at most 32 each, nearest first as far as seen).
    ///
    /// # Safety
    /// As [`Game::tick`].
    pub(crate) unsafe fn nearby(&self, ped: EntityRef, vehicles: bool) -> Vec<EntityRef> {
        let native = if vehicles {
            Native::GET_PED_NEARBY_VEHICLES
        } else {
            Native::GET_PED_NEARBY_PEDS
        };
        if !self.natives.has(native) {
            return Vec::new();
        }
        // SAFETY: as `tick`. The list is a script array the game makes, read before this tick
        // ends (the script heap takes it back at the next wait).
        unsafe {
            let mut out = [0u64; 4];
            let args = Args::new().entity(ped).cell(out.as_mut_ptr() as u64);
            self.call(native, if vehicles { args } else { args.int(-1) });
            let array = out[0] as usize;
            if array == 0 {
                return Vec::new();
            }
            let (Some(count), Some(stride)) = (peek_u32(array + 8), peek_u32(array + 0x10)) else {
                return Vec::new();
            };
            if stride != 0x10 || count > 256 {
                return Vec::new();
            }
            let mut bytes = vec![0u8; count as usize * 16];
            if !peek_bytes(array + 0x28, &mut bytes) {
                return Vec::new();
            }
            bytes
                .chunks_exact(16)
                .map(|c| {
                    EntityRef([
                        u64::from_le_bytes(c[..8].try_into().unwrap_or_default()),
                        u64::from_le_bytes(c[8..].try_into().unwrap_or_default()),
                    ])
                })
                .filter(|e| e.0[1] != 0)
                .collect()
        }
    }

    /// Starts dressing `entity`: a collection of the items, and the task that loads their kits.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn dress_begin(&mut self, entity: EntityRef, outfit: Outfit) -> Result<Dress, String> {
        // SAFETY: as `tick`.
        unsafe {
            let program = self.current_program()?;
            let token = self.token_for(program, OUTFIT_TASK_TYPE)?;
            let collection = self
                .call(Native::REQUEST_OUTFIT_COLLECTION, Args::new())
                .u64() as u32;
            if collection as u16 == 0xFFFF {
                return Err("the game gave no outfit collection".into());
            }
            for &item in outfit.items() {
                // False for a kit or state this game does not know: the rest still goes on.
                self.call(
                    Native::INSERT_OUTFIT_COLLECTION_ITEM,
                    Args::new().cell(u64::from(collection)).cell(item),
                );
            }
            let args = Args::new()
                .cell(u64::from(collection))
                .cell(0)
                .cell(u64::from(token));
            let task = self
                .call(Native::FETCH_OUTFIT_COLLECTION_KITS_ASYNC, args)
                .u64() as usize;
            match self.hold(task) {
                Ok(holder) => Ok(Dress {
                    holder,
                    collection,
                    outfit,
                    entity,
                    adding: false,
                    frames: 0,
                    started: Instant::now(),
                }),
                Err(why) => {
                    self.call(
                        Native::RELEASE_OUTFIT_COLLECTION,
                        Args::new().cell(u64::from(collection)),
                    );
                    Err(why)
                }
            }
        }
    }

    /// Keeps the other player told what this one wears, and the copy dressed as
    /// the other player is.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn outfit_step(&mut self, now: u64, in_world: bool, outfit_in: Option<Outfit>) {
        if !self.outfits() {
            return;
        }
        if in_world
            && self
                .outfit_read_ms
                .is_none_or(|at| now.saturating_sub(at) >= OUTFIT_READ_MS)
        {
            self.outfit_read_ms = Some(now);
            // SAFETY: as `tick`.
            let own = unsafe {
                let me = self.call(Native::PLAYER_PED_ID, Args::new()).entity();
                self.read_outfit(me)
            };
            if own.is_some() {
                self.net.shared().outfit_out = own;
            }
        }
        let live = match &self.ghost {
            Ghost::Live { entity, .. } => Some(*entity),
            _ => None,
        };
        if let Some(dress) = self.dress.take() {
            let alive = live == Some(dress.entity);
            // SAFETY: as `tick`.
            match unsafe { self.dress_poll(dress, alive) } {
                DressPoll::Going(dress) => self.dress = Some(dress),
                DressPoll::Worn { entity, outfit, ms } => {
                    self.outfit_worn = Some((entity, outfit));
                    tracing::info!(
                        items = outfit.count,
                        ms,
                        "coop: the other player's ped wears the other player's outfit"
                    );
                }
                DressPoll::Failed(why) => {
                    self.dress_retry_ms = now + DRESS_RETRY_MS;
                    if let Some(why) = why {
                        tracing::warn!("coop: the copy's outfit: {why}");
                    }
                }
            }
            return;
        }
        if self.crowd_dress.is_some() {
            return;
        }
        let (Some(entity), Some(outfit)) = (live, outfit_in) else {
            return;
        };
        if self.outfit_worn == Some((entity, outfit)) || now < self.dress_retry_ms {
            return;
        }
        // SAFETY: as `tick`.
        match unsafe { self.dress_begin(entity, outfit) } {
            Ok(dress) => self.dress = Some(dress),
            Err(why) => {
                self.dress_retry_ms = now + DRESS_RETRY_MS;
                tracing::warn!("coop: the copy's outfit: {why}");
            }
        }
    }

    /// Moves a dressing on by a frame: its kits loading, then the outfit going on.
    /// `alive`: the entity is still the one to dress.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn dress_poll(&mut self, mut dress: Dress, alive: bool) -> DressPoll {
        match self.task_done(&dress.holder) {
            Ok(None) if dress.frames < SPAWN_FRAMES => {
                dress.frames += 1;
                DressPoll::Going(dress)
            }
            Ok(None) => {
                // Still running: neither the task nor its collection is let go.
                std::mem::forget(dress.holder);
                DressPoll::Failed(Some("the outfit task did not finish (left held)".into()))
            }
            Err(why) => {
                std::mem::forget(dress.holder);
                DressPoll::Failed(Some(why))
            }
            Ok(Some(bytes)) => {
                // The task's result is the collection it worked on; 0xFFFF in its low
                // half says it did not.
                let result = u16::from_le_bytes([bytes[0x28], bytes[0x29]]);
                let Dress {
                    holder,
                    collection,
                    outfit,
                    entity,
                    adding,
                    started,
                    ..
                } = dress;
                // SAFETY: as `tick`; the task is done.
                unsafe { self.let_go(holder) };
                let release = |game: &Self| {
                    // SAFETY: as `tick`.
                    unsafe {
                        game.call(
                            Native::RELEASE_OUTFIT_COLLECTION,
                            Args::new().cell(u64::from(collection)),
                        )
                    };
                };
                if result == 0xFFFF || !alive {
                    release(self);
                    DressPoll::Failed(
                        alive.then(|| format!("the game refused the outfit (adding {adding})")),
                    )
                } else if !adding {
                    // SAFETY: as `tick`.
                    let next = unsafe {
                        self.current_program()
                            .and_then(|program| self.token_for(program, OUTFIT_TASK_TYPE))
                            .and_then(|token| {
                                let args = Args::new()
                                    .entity(entity)
                                    .cell(u64::from(collection))
                                    .cell(0)
                                    .cell(u64::from(token));
                                let task = self.call(Native::ADD_INVENTORY_ITEM_TO_PED, args).u64()
                                    as usize;
                                self.hold(task)
                            })
                    };
                    match next {
                        Ok(holder) => DressPoll::Going(Dress {
                            holder,
                            collection,
                            outfit,
                            entity,
                            adding: true,
                            frames: 0,
                            started,
                        }),
                        Err(why) => {
                            release(self);
                            DressPoll::Failed(Some(why))
                        }
                    }
                } else {
                    release(self);
                    DressPoll::Worn {
                        entity,
                        outfit,
                        ms: started.elapsed().as_millis() as u64,
                    }
                }
            }
        }
    }

    /// Guest: dresses the copies of the host's walking crowd as the host's are, one
    /// at a time (the other player's copy goes first).
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn crowd_outfit_step(&mut self, now: u64, outfits_in: Vec<CrowdOutfit>) {
        if self.config.role != Role::Guest || !self.outfits() {
            return;
        }
        for o in outfits_in {
            self.crowd_outfits.insert(o.id, o);
        }
        let (heards, unheard) = (&self.heards, &mut self.crowd_unheard);
        self.crowd_outfits
            .retain(|&id, _| still_known(heards, unheard, id, now));
        if let Some((id, dress)) = self.crowd_dress.take() {
            let alive = self
                .copies
                .get(&id)
                .is_some_and(|c| c.body.entity() == Some(dress.entity));
            // SAFETY: as `tick`.
            match unsafe { self.dress_poll(dress, alive) } {
                DressPoll::Going(dress) => self.crowd_dress = Some((id, dress)),
                DressPoll::Worn { outfit, .. } => {
                    self.crowd_dressed += 1;
                    if let Some(copy) = self.copies.get_mut(&id) {
                        copy.worn = Some(outfit);
                        copy.outfit_ok = None;
                    }
                }
                DressPoll::Failed(why) => {
                    if let Some(why) = why {
                        self.crowd_dress_failed += 1;
                        if self.crowd_dress_failed <= 5 {
                            tracing::warn!(id, "coop: a crowd copy's outfit: {why}");
                        }
                    }
                    if let Some(copy) = self.copies.get_mut(&id) {
                        copy.dress_retry_ms = now + DRESS_RETRY_MS;
                    }
                }
            }
            return;
        }
        if self.dress.is_some() {
            return;
        }
        let next = self.copies.iter().find_map(|(&id, c)| {
            let o = self.crowd_outfits.get(&id)?;
            let entity = c.body.entity()?;
            (!c.vehicle
                && o.model == c.model
                && c.worn != Some(o.outfit)
                && c.dress_tries < CROWD_DRESS_TRIES
                && now >= c.dress_retry_ms)
                .then_some((id, entity, o.outfit))
        });
        let Some((id, entity, outfit)) = next else {
            // Nobody to dress: read one back, to know that what was put on is on.
            if now.saturating_sub(self.outfit_check_ms) >= OUTFIT_CHECK_MS {
                self.outfit_check_ms = now;
                let unread = self.copies.iter().find_map(|(&id, c)| {
                    let worn = c.worn?;
                    (!c.vehicle && c.outfit_ok.is_none()).then_some((id, c.body.entity()?, worn))
                });
                if let Some((id, entity, worn)) = unread {
                    // SAFETY: as `tick`.
                    let on = unsafe { self.read_outfit(entity) };
                    let has = |item: &u64| on.as_ref().is_some_and(|o| o.items().contains(item));
                    let lacking: Vec<u64> = worn
                        .items()
                        .iter()
                        .copied()
                        .filter(|item| !has(item))
                        .collect();
                    let missing = lacking.len();
                    let tries = self.copies.get(&id).map_or(0, |c| c.dress_tries);
                    if missing > 0 {
                        self.outfits_read_wrong += 1;
                        if self.outfits_read_wrong <= 5 {
                            tracing::warn!(
                                id,
                                missing,
                                of = worn.count,
                                on = on.map_or(0, |o| o.count),
                                tries,
                                "coop: a crowd copy does not wear what it was dressed in"
                            );
                        }
                        let names: Vec<String> =
                            lacking.iter().take(8).map(|h| format!("{h:#x}")).collect();
                        self.recorder.event(
                            "outfit not on",
                            &format!(
                                "id {id}: {missing} of {} items missing after try {tries} ({})",
                                worn.count,
                                names.join(" ")
                            ),
                        );
                    }
                    if let Some(copy) = self.copies.get_mut(&id) {
                        copy.outfit_ok = Some(missing == 0);
                        // Dressed again, a while later, while tries are left.
                        let again = !lacking.is_empty() && copy.outfit_missing == lacking;
                        copy.outfit_missing = lacking;
                        if again {
                            self.outfits_unwearable += 1;
                        }
                        if missing > 0 && copy.dress_tries < CROWD_DRESS_TRIES && !again {
                            copy.worn = None;
                            copy.outfit_ok = None;
                            copy.dress_retry_ms = now + DRESS_RETRY_MS;
                        }
                    }
                }
            }
            return;
        };
        if let Some(copy) = self.copies.get_mut(&id) {
            copy.dress_tries += 1;
        }
        // SAFETY: as `tick`.
        match unsafe { self.dress_begin(entity, outfit) } {
            Ok(dress) => self.crowd_dress = Some((id, dress)),
            Err(why) => {
                self.crowd_dress_failed += 1;
                if let Some(copy) = self.copies.get_mut(&id) {
                    copy.dress_retry_ms = now + DRESS_RETRY_MS;
                }
                if self.crowd_dress_failed <= 5 {
                    tracing::warn!(id, "coop: a crowd copy's outfit: {why}");
                }
            }
        }
    }

    /// Makes a created ped visible: it comes into the world hidden, with alpha 0
    /// (seen in the game: `IS_ENTITY_VISIBLE` false and `GET_ENTITY_ALPHA` 0
    /// until both of these are called).
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn show(&self, entity: EntityRef) {
        // SAFETY: as `tick`.
        unsafe {
            self.call(
                Native::SET_ENTITY_VISIBLE,
                Args::new().entity(entity).flag(true),
            );
            self.call(
                Native::SET_ENTITY_ALPHA,
                Args::new().entity(entity).int(255).flag(false),
            );
        }
    }

    /// # Safety
    /// As [`Game::tick`].
    unsafe fn delete(&self, entity: EntityRef) {
        let mut reference = entity.0;
        // SAFETY: as `tick`; DELETE_PED takes a pointer to the reference.
        unsafe {
            self.call(
                Native::DELETE_PED,
                Args::new().cell(reference.as_mut_ptr() as u64),
            )
        };
    }

    /// Moves the copy for this frame.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn drive(&self, ctl: &mut puppet::PedCtl, entity: EntityRef, sample: &Sample, now: u64) {
        // SAFETY: as `tick`.
        unsafe {
            let at = self
                .call(
                    Native::GET_ENTITY_COORDS,
                    Args::new().entity(entity).flag(false),
                )
                .vec3();
            ctl.errors.add(puppet::distance(at, sample.pos));
            let heading = self
                .call(Native::GET_ENTITY_HEADING, Args::new().entity(entity))
                .float();
            let on_screen = !self.natives.has(Native::IS_ENTITY_ON_SCREEN)
                || self
                    .call(Native::IS_ENTITY_ON_SCREEN, Args::new().entity(entity))
                    .flag();
            let stand = self.natives.has(Native::TASK_STAND_STILL)
                && self.natives.has(Native::TASK_ACHIEVE_HEADING);
            match ctl.steer.step(
                self.config.puppet,
                sample,
                Some((at, heading)),
                on_screen,
                now,
            ) {
                Step::Place => {
                    let args = Args::new()
                        .entity(entity)
                        .vec3(sample.pos)
                        .flag(false)
                        .flag(false)
                        .flag(false)
                        .float(-1.0);
                    self.call(Native::SET_ENTITY_COORDS_NO_OFFSET, args);
                    self.call(
                        Native::SET_ENTITY_HEADING,
                        Args::new().entity(entity).float(sample.heading),
                    );
                    self.call(
                        Native::SET_ENTITY_VELOCITY,
                        Args::new().entity(entity).vec3(sample.vel),
                    );
                    ctl.placed += 1;
                }
                Step::Walk { target, ratio } => {
                    let block = puppet::go_straight_block(target, ratio);
                    self.call(
                        Native::TASK_GO_STRAIGHT_TO_COORD,
                        Args::new().entity(entity).bytes(&block),
                    );
                    ctl.walked += 1;
                }
                Step::Stand if stand => {
                    self.call(Native::TASK_STAND_STILL, Args::new().entity(entity).int(-1));
                    ctl.stood += 1;
                }
                Step::Turn { heading } if stand => {
                    self.call(
                        Native::TASK_ACHIEVE_HEADING,
                        Args::new().entity(entity).float(heading).int(-1),
                    );
                    ctl.turned += 1;
                }
                // Without those natives: face the right way at once.
                Step::Stand | Step::Turn { .. } => {
                    self.call(
                        Native::SET_ENTITY_HEADING,
                        Args::new().entity(entity).float(sample.heading),
                    );
                }
                Step::Keep => {}
            }
        }
    }

    // -----------------------------------------------------------------------
    // The crowd: the host's, shown to the guest (see `crowd.rs`)
    // -----------------------------------------------------------------------

    /// What is ours in the world and never part of anyone's crowd: this player, its
    /// vehicle, the other player's copy and car, the debug port's peds, every crowd copy.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn ours(&self) -> Vec<EntityRef> {
        // SAFETY: as `tick`.
        unsafe {
            let me = self.call(Native::PLAYER_PED_ID, Args::new()).entity();
            let own = self
                .call(
                    Native::GET_VEHICLE_PED_IS_USING,
                    Args::new().entity(me).flag(false),
                )
                .entity();
            let mut ours = vec![me, own];
            ours.extend(self.last_car.map(|(car, _)| car));
            ours.extend(["car", "ghost"].iter().filter_map(|w| self.named(w)));
            ours.extend(self.extras.iter().map(|e| e.0));
            for copy in self.copies.values() {
                ours.extend(
                    [
                        copy.body.entity(),
                        copy.driver.as_ref().and_then(Made::entity),
                    ]
                    .into_iter()
                    .flatten(),
                );
            }
            ours.extend(self.pool.entities());
            ours.retain(|e| !e.is_none());
            ours
        }
    }

    /// Vehicle looks: sends this player's own vehicle's when it changed, takes in the
    /// looks heard, and puts them on the copies (the other player's vehicle, the crowd's).
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn look_step(
        &mut self,
        now: u64,
        connected: bool,
        own: Option<&VehicleState>,
        looks_in: Vec<Look>,
    ) {
        if !self.vehicles() || !self.natives.has(Native::GET_MOD_ITEMS_ON_VEHICLE) {
            return;
        }
        // SAFETY: as `tick`.
        unsafe {
            if let (true, Some(own)) = (connected, own)
                && now.saturating_sub(self.own_look_ms) >= LOOK_EVERY_MS
            {
                self.own_look_ms = now;
                if let Some(vehicle) = self.named("mine")
                    && let Some(look) = self.read_look(LOOK_PLAYER_CAR, 0, vehicle, own.state.model)
                {
                    let hash = look_hash(&look);
                    // Sent until heard, so only when it changed.
                    if hash != self.own_look_sent.0 {
                        self.own_look_sent = (hash, now);
                        self.net.shared().looks_out.push(look);
                    }
                }
            }
            for look in looks_in {
                match look.kind {
                    LOOK_PLAYER_CAR => self.car_look = Some(look),
                    _ if self.config.role == Role::Guest => {
                        self.crowd_looks.insert(look.id, look);
                    }
                    _ => {}
                }
            }
            let mut budget = LOOKS_PER_TICK;
            // The other player's vehicle.
            if let (Car::Live { entity, model }, Some(look)) = (&self.car, self.car_look.as_ref())
                && look.model == *model
            {
                let (entity, look) = (*entity, *look);
                let mut state = match self.car_look_applied {
                    Some((e, state)) if e == entity => state,
                    _ => LookApplied::default(),
                };
                if self.look_due(&mut state, entity, &look, now) {
                    budget -= 1;
                }
                self.car_look_applied = Some((entity, state));
            }
            // The crowd's vehicles.
            let (heards, unheard) = (&self.heards, &mut self.crowd_unheard);
            self.crowd_looks
                .retain(|&id, _| still_known(heards, unheard, id, now));
            let ids: Vec<u16> = self
                .copies
                .iter()
                .filter(|(_, c)| c.vehicle && matches!(c.body, Made::Live(_)))
                .map(|(&id, _)| id)
                .collect();
            for id in ids {
                if budget == 0 {
                    break;
                }
                let Some(look) = self.crowd_looks.get(&id).copied() else {
                    continue;
                };
                let Some(copy) = self.copies.get(&id) else {
                    continue;
                };
                let (Made::Live(entity), mut state) = (&copy.body, copy.look) else {
                    continue;
                };
                if look.model != copy.model {
                    continue;
                }
                let entity = *entity;
                if self.look_due(&mut state, entity, &look, now) {
                    budget -= 1;
                }
                if let Some(copy) = self.copies.get_mut(&id) {
                    copy.look = state;
                }
            }
        }
    }

    /// Puts `look` on `vehicle` if it is new to it, or due for its check and still not
    /// on; whether it did.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn look_due(
        &mut self,
        state: &mut LookApplied,
        vehicle: EntityRef,
        look: &Look,
        now: u64,
    ) -> bool {
        let hash = look_hash(look);
        if state.hash != hash {
            *state = LookApplied {
                hash,
                ..LookApplied::default()
            };
        }
        if state.done || (state.tries > 0 && now < state.check_ms) {
            return false;
        }
        // SAFETY: as `tick`.
        unsafe {
            if state.tries > 0 {
                // The check: on as sent (an item still in flight is fitted by now).
                let mut on = self.mod_items(vehicle).unwrap_or_default();
                let mut want = look.items().to_vec();
                on.sort_unstable();
                want.sort_unstable();
                if on == want {
                    state.done = true;
                    state.ok = true;
                    return false;
                }
                if state.tries >= LOOK_TRIES {
                    state.done = true;
                    tracing::info!(
                        id = look.id,
                        kind = look.kind,
                        on = on.len(),
                        want = want.len(),
                        "coop: a vehicle copy's look did not take whole"
                    );
                    self.recorder.event(
                        "look not whole",
                        &format!(
                            "id {} kind {}: {} items on, {} wanted",
                            look.id,
                            look.kind,
                            on.len(),
                            want.len()
                        ),
                    );
                    return false;
                }
            }
            let changed = self.apply_look(vehicle, look);
            state.tries += 1;
            state.check_ms = now + LOOK_CHECK_MS;
            self.looks_applied += 1;
            self.look_items_changed += changed as u64;
            true
        }
    }

    /// The crowd this frame: the host sends its own; the guest shows the host's
    /// and spawns none of its own, while the players are near each other.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn crowd_step(
        &mut self,
        now: u64,
        other: Option<&Sample>,
        local: Option<&PlayerState>,
        parts: Vec<(u64, Crowd)>,
    ) {
        let apart = match (other, local) {
            (Some(o), Some(l)) if o.age_ms < crate::session::TIMEOUT_MS => {
                puppet::distance(o.pos, l.pos)
            }
            _ => f32::INFINITY,
        };
        let was = self.crowd_sharing;
        // A guest whose menu turned the crowd off keeps its own.
        self.crowd_sharing =
            crowd::sharing(was, apart) && (self.config.crowd || self.config.role == Role::Host);
        if self.crowd_sharing != was {
            tracing::info!(
                apart,
                sharing = self.crowd_sharing,
                "coop: the crowd is {}",
                if self.crowd_sharing {
                    "shared"
                } else {
                    "each player's own"
                }
            );
            self.recorder.event(
                if self.crowd_sharing {
                    "crowd shared"
                } else {
                    "crowd own"
                },
                &format!("{apart:.0} m apart"),
            );
        }
        let own = self.config.own;
        self.own_view = match (own && self.crowd_sharing, other, local) {
            (true, Some(o), Some(l)) => Some(match self.config.role {
                Role::Host => crate::owner::View {
                    host: l.pos,
                    guest: o.pos,
                },
                Role::Guest => crate::owner::View {
                    host: o.pos,
                    guest: l.pos,
                },
            }),
            _ => None,
        };
        // SAFETY: as `tick`.
        unsafe {
            // Who sends: the host; with ownership on, both (each its own zone's).
            if self.config.role == Role::Host || own {
                if self.crowd_sharing {
                    self.crowd_send(now);
                } else if was {
                    self.crowd_ids.clear();
                    self.crowd_kept.clear();
                    self.crowd_tracks.clear();
                }
            }
            // Who shows the other's: the guest; with ownership on, both.
            if self.config.role == Role::Guest || own {
                self.crowd_show(now, local, parts);
            }
            self.crowd_orphans_step();
        }
    }

    /// Host: every [`crowd::SEND_EVERY_MS`], the peds on foot and the vehicles its game lists
    /// near its player (not ours, not a player's), each with its number, to send.
    ///
    /// # Safety
    /// As [`Game::tick`].
    /// A `places` line in the jsonl: where everything is now, for matching the two PCs'
    /// logs by the host's clock (`t` here, `peer_t` the other side's clock now as best
    /// heard). Each place is `[x, y, z, heading]`; crowd ones `[id, x, y, z, heading]`.
    /// `sent` is this side's own crowd (the truth the other side copies), `copies` the
    /// other side's crowd as copied here; `*_target` the smoothed place a copy steers to.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn places(
        &mut self,
        now: u64,
        peer_now: Option<u32>,
        local: Option<&PlayerState>,
        own_vehicle: Option<&crate::proto::VehicleState>,
        sample: Option<&crate::smooth::Sample>,
        car_sample: Option<&crate::smooth::Sample>,
    ) {
        let f = |p: [f32; 3], h: f32| format!("[{:.2},{:.2},{:.2},{:.3}]", p[0], p[1], p[2], h);
        let state = |s: Option<&PlayerState>| s.map_or("null".to_string(), |s| f(s.pos, s.heading));
        // SAFETY: as `tick`.
        let at = |e: EntityRef| unsafe {
            if !self
                .call(Native::DOES_ENTITY_EXIST, Args::new().entity(e))
                .flag()
            {
                return None;
            }
            let p = self
                .call(Native::GET_ENTITY_COORDS, Args::new().entity(e).flag(false))
                .vec3();
            let h = self
                .call(Native::GET_ENTITY_HEADING, Args::new().entity(e))
                .float();
            Some((p, h))
        };
        // SAFETY: as `tick`.
        let entity = |w: &str| {
            unsafe { self.named(w) }
                .and_then(at)
                .map_or("null".to_string(), |(p, h)| f(p, h))
        };
        let crowd = |list: &mut dyn Iterator<Item = (u16, EntityRef)>| {
            list.filter_map(|(id, e)| {
                at(e).map(|(p, h)| format!("[{id},{:.2},{:.2},{:.2},{h:.3}]", p[0], p[1], p[2]))
            })
            .collect::<Vec<_>>()
            .join(",")
        };
        let sent = crowd(&mut self.crowd_sent_keys.iter().copied());
        let copies = crowd(&mut self.copies.iter().filter_map(|(&id, c)| {
            if let Made::Live(e) = c.body {
                Some((id, e))
            } else {
                None
            }
        }));
        let members = format!(
            "\"t\":{now},\"peer_t\":{},\"me\":{},\"my_car\":{},\"ghost\":{},\"ghost_target\":{},\"their_car\":{},\"car_target\":{},\"sent\":[{sent}],\"copies\":[{copies}]",
            peer_now.map_or("null".to_string(), |t| t.to_string()),
            state(local),
            state(own_vehicle.map(|v| &v.state)),
            entity("ghost"),
            sample.map_or("null".to_string(), |s| f(s.pos, s.heading)),
            entity("car"),
            car_sample.map_or("null".to_string(), |s| f(s.pos, s.heading)),
        );
        self.recorder.line("places", &members);
    }

    unsafe fn crowd_send(&mut self, now: u64) {
        if now.saturating_sub(self.crowd_sent_ms) < crowd::SEND_EVERY_MS {
            return;
        }
        self.crowd_sent_ms = now;
        // SAFETY: as `tick`.
        unsafe {
            let me = self.call(Native::PLAYER_PED_ID, Args::new()).entity();
            if me.is_none() {
                return;
            }
            let ours = self.ours();
            // Listed around this player, and around the other's character here (what is near
            // them is what they see).
            let other = self.named("ghost");
            for at in std::iter::once(me).chain(other) {
                for vehicles in [true, false] {
                    for e in self.nearby(at, vehicles) {
                        self.crowd_kept.insert(e.0, (vehicles, now));
                    }
                }
            }
            let from = self
                .call(
                    Native::GET_ENTITY_COORDS,
                    Args::new().entity(me).flag(false),
                )
                .vec3();
            let other_at = other.map(|g| {
                self.call(Native::GET_ENTITY_COORDS, Args::new().entity(g).flag(false))
                    .vec3()
            });
            let mut kept_all = std::mem::take(&mut self.crowd_kept);
            let mut near: [Vec<([u64; 2], f32)>; 2] = [Vec::new(), Vec::new()];
            kept_all.retain(|&e, (vehicle, seen)| {
                let key = e;
                let e = EntityRef(e);
                if now.saturating_sub(*seen) > CROWD_UNLISTED_MS
                    || !self
                        .call(Native::DOES_ENTITY_EXIST, Args::new().entity(e))
                        .flag()
                {
                    return false;
                }
                let at = self
                    .call(Native::GET_ENTITY_COORDS, Args::new().entity(e).flag(false))
                    .vec3();
                let d = other_at.map_or(puppet::distance(from, at), |o| {
                    puppet::distance(from, at).min(puppet::distance(o, at))
                });
                // Parked vehicles farther: they cost a send a second, not ten.
                let keep = d <= CROWD_KEEP_M
                    || (*vehicle
                        && d <= CROWD_PARKED_KEEP_M
                        && self
                            .call(
                                Native::GET_PED_IN_VEHICLE_SEAT,
                                Args::new().entity(e).int(-1),
                            )
                            .entity()
                            .is_none()
                        && self
                            .call(
                                Native::GET_ENTITY_SPEED_VECTOR,
                                Args::new().entity(e).flag(false),
                            )
                            .vec3()
                            .iter()
                            .map(|v| v * v)
                            .sum::<f32>()
                            .sqrt()
                            < crowd::PARKED_STILL_MS);
                if keep {
                    near[usize::from(*vehicle)].push((key, d));
                }
                keep
            });
            // The nearest of each kind only.
            let [peds, vehicles] = near;
            let wanted: std::collections::HashSet<[u64; 2]> =
                crowd::nearest_of(vehicles, CROWD_KEEP_VEHICLES)
                    .into_iter()
                    .chain(crowd::nearest_of(peds, CROWD_KEEP_PEDS))
                    .collect();
            kept_all.retain(|e, _| wanted.contains(e));
            self.crowd_kept = kept_all;
            let kept = |vehicles: bool| -> Vec<EntityRef> {
                self.crowd_kept
                    .iter()
                    .filter(|(_, (v, _))| *v == vehicles)
                    .map(|(&e, _)| EntityRef(e))
                    .collect()
            };
            let mut last_at = std::mem::take(&mut self.crowd_last_at);
            let player = |e: EntityRef| {
                self.call(Native::IS_PED_A_PLAYER, Args::new().entity(e))
                    .flag()
            };
            let mut keys = Vec::new();
            let mut entries = Vec::new();
            for v in kept(true) {
                if ours.contains(&v) {
                    continue;
                }
                let at_wheel = self
                    .call(
                        Native::GET_PED_IN_VEHICLE_SEAT,
                        Args::new().entity(v).int(-1),
                    )
                    .entity();
                let driver = if at_wheel.is_none() {
                    0
                } else if ours.contains(&at_wheel) || player(at_wheel) {
                    continue; // a player's vehicle: theirs to send
                } else {
                    self.call(Native::GET_ENTITY_MODEL, Args::new().entity(at_wheel))
                        .u64()
                };
                let rot = self
                    .call(Native::GET_ENTITY_ROTATION, Args::new().entity(v).int(2))
                    .vec3();
                let pos = self
                    .call(Native::GET_ENTITY_COORDS, Args::new().entity(v).flag(false))
                    .vec3();
                let said = self
                    .call(
                        Native::GET_ENTITY_SPEED_VECTOR,
                        Args::new().entity(v).flag(false),
                    )
                    .vec3();
                let last = last_at.insert(v.0, (pos, now));
                let vel = moved_velocity(said, pos, last, now);
                // Only with someone at the wheel: it reads the vehicle's control
                // inputs, absent for some world vehicles (seen in the game: an
                // access violation reading +0x1c of null as sharing started).
                let steer = if driver == 0 {
                    0.0
                } else {
                    self.call(Native::GET_VEHICLE_STEERING_ANGLE, Args::new().entity(v))
                        .float()
                };
                let entry = CrowdEntry {
                    kind: CROWD_VEHICLE,
                    model: self
                        .call(Native::GET_ENTITY_MODEL, Args::new().entity(v))
                        .u64(),
                    pos,
                    vel,
                    heading: self
                        .call(Native::GET_ENTITY_HEADING, Args::new().entity(v))
                        .float(),
                    pitch: rot[0],
                    roll: rot[1],
                    steer: if steer.is_finite() {
                        steer.clamp(-1.5, 1.5)
                    } else {
                        0.0
                    },
                    driver,
                    ..CrowdEntry::default()
                };
                keys.push(v.0);
                entries.push(entry);
            }
            for p in kept(false) {
                let in_vehicle = self
                    .call(
                        Native::IS_PED_IN_ANY_VEHICLE,
                        Args::new().entity(p).flag(false).flag(false).flag(false),
                    )
                    .flag();
                if ours.contains(&p) || in_vehicle || player(p) {
                    continue;
                }
                let vel = self
                    .call(
                        Native::GET_ENTITY_SPEED_VECTOR,
                        Args::new().entity(p).flag(false),
                    )
                    .vec3();
                let speed = (vel[0] * vel[0] + vel[1] * vel[1]).sqrt();
                let move_state = if speed < 0.3 {
                    MOVE_STILL
                } else if speed < 2.5 {
                    MOVE_WALK
                } else if speed < 5.5 {
                    MOVE_RUN
                } else {
                    MOVE_SPRINT
                };
                let entry = CrowdEntry {
                    kind: CROWD_PED,
                    move_state,
                    model: self
                        .call(Native::GET_ENTITY_MODEL, Args::new().entity(p))
                        .u64(),
                    pos: self
                        .call(Native::GET_ENTITY_COORDS, Args::new().entity(p).flag(false))
                        .vec3(),
                    vel,
                    heading: self
                        .call(Native::GET_ENTITY_HEADING, Args::new().entity(p))
                        .float(),
                    ..CrowdEntry::default()
                };
                keys.push(p.0);
                entries.push(entry);
            }
            last_at.retain(|_, (_, read)| now.saturating_sub(*read) <= CROWD_KEEP_MS);
            self.crowd_last_at = last_at;
            // Ownership: only this side's zone (the host's mission people and cars always).
            let host = self.config.role == Role::Host;
            if let Some(view) = self.own_view {
                let me = if host {
                    crate::owner::Side::Host
                } else {
                    crate::owner::Side::Guest
                };
                let before = keys.len();
                let mut kept_keys = Vec::new();
                let mut kept_entries = Vec::new();
                for (key, e) in keys.into_iter().zip(entries) {
                    let mission = host
                        && self
                            .call(
                                Native::IS_ENTITY_A_MISSION_ENTITY,
                                Args::new().entity(EntityRef(key)),
                            )
                            .flag();
                    if mission || crate::owner::zone_owner(None, e.pos, &view) == me {
                        kept_keys.push(key);
                        kept_entries.push(e);
                    }
                }
                self.own_left_out += (before - kept_keys.len()) as u64;
                (keys, entries) = (kept_keys, kept_entries);
            }
            let mut ids = self.crowd_ids.look(&keys, now);
            if !host {
                for id in ids.iter_mut().flatten() {
                    *id |= crate::owner::GUEST_ID_BIT;
                }
            }
            self.crowd_sent_keys = keys
                .iter()
                .zip(&ids)
                .filter_map(|(&key, id)| Some(((*id)?, EntityRef(key))))
                .collect();
            // Looks: a few vehicles a pass, those never sent (or longest ago) first.
            let mut due: Vec<(u64, u16, EntityRef, u64)> = keys
                .iter()
                .zip(&ids)
                .zip(&entries)
                .filter_map(|((&key, id), e)| {
                    let id = (*id)?;
                    (e.kind == CROWD_VEHICLE).then(|| {
                        (
                            self.crowd_look_sent.get(&id).map_or(0, |s| s.0),
                            id,
                            EntityRef(key),
                            e.model,
                        )
                    })
                })
                .filter(|&(read, ..)| read == 0 || now.saturating_sub(read) >= LOOK_RESEND_MS)
                .collect();
            due.sort_unstable_by_key(|&(read, id, ..)| (read, id));
            // (The guest's crowd goes without looks and outfits for now.)
            for &(_, id, vehicle, model) in due.iter().take(if host { LOOKS_PER_PASS } else { 0 }) {
                // Looked at again now and then, sent (until heard) only when it changed.
                let was = self.crowd_look_sent.get(&id).map_or(0, |s| s.1);
                let mut hash = was;
                if let Some(look) = self.read_look(LOOK_CROWD, id, vehicle, model) {
                    hash = look_hash(&look);
                    if hash != was {
                        self.net.shared().looks_out.push(look);
                    }
                }
                self.crowd_look_sent.insert(id, (now, hash));
            }
            // Outfits: a few walking peds a pass, the same way.
            if host && self.outfits() {
                let mut due: Vec<(u64, u16, EntityRef, u64)> = keys
                    .iter()
                    .zip(&ids)
                    .zip(&entries)
                    .filter_map(|((&key, id), e)| {
                        let id = (*id)?;
                        (e.kind == CROWD_PED).then(|| {
                            (
                                self.crowd_outfit_sent.get(&id).map_or(0, |s| s.0),
                                id,
                                EntityRef(key),
                                e.model,
                            )
                        })
                    })
                    .filter(|&(read, ..)| read == 0 || now.saturating_sub(read) >= OUTFIT_RESEND_MS)
                    .collect();
                due.sort_unstable_by_key(|&(read, id, ..)| (read, id));
                for &(_, id, ped, model) in due.iter().take(OUTFITS_PER_PASS) {
                    let was = self.crowd_outfit_sent.get(&id).and_then(|s| s.1);
                    let mut worn = was;
                    if let Some(outfit) = self.read_outfit(ped) {
                        worn = Some(outfit);
                        if worn != was {
                            self.net.shared().crowd_outfits_out.push(CrowdOutfit {
                                rid: 0,
                                id,
                                model,
                                outfit,
                            });
                        }
                    }
                    self.crowd_outfit_sent.insert(id, (now, worn));
                }
            }
            let live: std::collections::HashSet<u16> = ids.iter().flatten().copied().collect();
            self.crowd_look_sent.retain(|id, _| live.contains(id));
            self.crowd_outfit_sent.retain(|id, _| live.contains(id));
            let sane = |e: &CrowdEntry| {
                e.model != 0
                    && e.pos.iter().chain(&e.vel).all(|v| v.is_finite())
                    && e.heading.is_finite()
            };
            let entries: Vec<CrowdEntry> = entries
                .into_iter()
                .zip(ids)
                .filter_map(|(e, id)| Some(CrowdEntry { id: id?, ..e }))
                .filter(sane)
                .collect();
            // Parked vehicles now and then (they do not change), the rest every pass.
            let mut sent_at = std::mem::take(&mut self.crowd_sent_at);
            sent_at.retain(|id, _| entries.iter().any(|e| e.id == *id));
            let entries: Vec<CrowdEntry> = entries
                .into_iter()
                .filter(|e| {
                    let due = crowd::send_due(e, sent_at.get(&e.id).copied(), now);
                    if due {
                        sent_at.insert(e.id, (e.pos, now));
                    }
                    due
                })
                .collect();
            self.crowd_sent_at = sent_at;
            let entries = if self.config.reckon {
                self.crowd_reckon(entries, from, now)
            } else {
                entries
            };
            self.crowd_sent += entries.len() as u64;
            self.crowd_last_sent = entries.len() as u32;
            self.crowd_snapshot = self.crowd_snapshot.wrapping_add(1);
            let parts = crowd::parts(&entries, now as u32, self.crowd_snapshot);
            self.net.shared().crowd_out.extend(parts);
        }
    }

    /// The entries the guest's copies need now: those whose copy, run on as the guest runs
    /// it ([`crate::reckon`]), would be off by more than its kind allows (looser the farther
    /// from this player), changed what it does, or was not told for a second. The rest
    /// are held back: the copy's guess is good enough.
    fn crowd_reckon(
        &mut self,
        entries: Vec<CrowdEntry>,
        from: [f32; 3],
        now: u64,
    ) -> Vec<CrowdEntry> {
        use crate::reckon::{Kin, Why, decide};
        let t_ms = now as u32;
        // Ids no longer listed are gone: their tracks too (a new one is told from the start).
        let listed: std::collections::HashSet<u16> = entries.iter().map(|e| e.id).collect();
        self.crowd_tracks.retain(|id, _| listed.contains(id));
        let mut out = Vec::with_capacity(entries.len());
        for e in entries {
            // Vehicles go every pass: the guest shows them a little behind, between
            // updates, not run on from a guess (guessed, a braking car saw-toothed into
            // its stop and the copy jittered there).
            if e.kind == CROWD_VEHICLE {
                out.push(e);
                continue;
            }
            let mode = if e.kind == CROWD_VEHICLE {
                u8::from(e.driver != 0)
            } else {
                e.move_state
            };
            let kin = Kin {
                t_ms,
                pos: e.pos,
                vel: e.vel,
                heading: e.heading,
                mode,
            };
            let policy = crowd::reckon_policy(e.kind).at_distance(puppet::distance(from, e.pos));
            let track = self.crowd_tracks.entry(e.id).or_default();
            match decide(&policy, track, &kin) {
                Some(why) => {
                    track.accept(kin);
                    let i = match why {
                        Why::First => 0,
                        Why::Keyframe => 1,
                        Why::Place => 2,
                        Why::Heading => 3,
                        Why::Velocity => 4,
                        Why::Mode => 5,
                    };
                    self.crowd_why[i] += 1;
                    out.push(e);
                }
                None => self.crowd_held += 1,
            }
        }
        out
    }

    /// Guest: hears the host's crowd; while shared, spawns none here, removes what the
    /// game had, and makes, moves and removes the copies.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn crowd_show(
        &mut self,
        now: u64,
        local: Option<&PlayerState>,
        parts: Vec<(u64, Crowd)>,
    ) {
        for (at, part) in &parts {
            self.heards.take(*at, part);
        }
        // SAFETY: as `tick`.
        unsafe {
            let (true, Some(local)) = (self.crowd_sharing, local) else {
                if !self.copies.is_empty() {
                    let ids: Vec<u16> = self.copies.keys().copied().collect();
                    for id in ids {
                        self.crowd_remove(id);
                    }
                    tracing::info!("coop: the crowd's copies were removed");
                }
                for rest in self.pool.drain() {
                    self.rest_delete(rest);
                }
                if self.crowd_quiet {
                    self.crowd_quiet = false;
                    if !self.quiet {
                        self.crowd_back();
                    }
                }
                self.heards.clear();
                return;
            };
            self.crowd_quiet = true;
            // With ownership on, each game keeps making its own crowd (cleared where it is
            // the other's), so its density stays.
            if !self.config.own {
                self.no_crowd();
            }
            for id in self.heards.expire(now) {
                self.crowd_remove(id);
            }
            for rest in self.pool.expire(now) {
                self.rest_delete(rest);
            }
            let t = Instant::now();
            if self.ticks.is_multiple_of(CROWD_CLEAR_TICKS) {
                self.crowd_clear();
            }
            self.crowd_us[0] += t.elapsed().as_secs_f64() * 1e6;
            let pending = self.copies.values().filter(|c| c.pending()).count();
            let mut room = CROWD_PENDING.saturating_sub(pending);
            let mut let_in = false;
            self.crowd_waiting = false;
            for id in self.heards.spotlit(local.pos, local.vel) {
                if room == 0 || self.copies.len() >= CROWD_COPIES {
                    break;
                }
                if self.copies.contains_key(&id) {
                    continue;
                }
                let Some(heard) = self.heards.by_id.get(&id) else {
                    continue;
                };
                // One parked to reuse costs nothing; a new one waits its turn.
                let parked = self.pooling() && self.pool.has(heard.is_vehicle(), heard.entry.model);
                if !parked {
                    if let_in || now.saturating_sub(self.crowd_begun_ms) < CROWD_BEGIN_GAP_MS {
                        self.crowd_waiting = true;
                        continue;
                    }
                    self.crowd_begun_ms = now;
                    let_in = true;
                }
                let copy =
                    CrowdCopy::new(heard.is_vehicle(), heard.entry.model, heard.entry.driver);
                self.copies.insert(id, copy);
                room -= 1;
            }
            let t = Instant::now();
            let made_before = self.crowd_made;
            let ids: Vec<u16> = self.copies.keys().copied().collect();
            for id in ids {
                if let Some(mut copy) = self.copies.remove(&id) {
                    self.crowd_copy_step(id, &mut copy, now, local.pos);
                    self.copies.insert(id, copy);
                }
            }
            let took = t.elapsed().as_secs_f64() * 1e6;
            self.crowd_us[1] += took;
            // The slowest tick where a copy came (made and set up), and the slowest where none did.
            let worst = &mut self.crowd_worst_us[usize::from(self.crowd_made == made_before)];
            *worst = worst.max(took);
            self.crowd_hd_step(now, local.pos);
        }
    }

    /// One copy this frame: made (and its driver), then moved like the other player's ped or car.
    ///
    /// # Safety
    /// As [`Game::tick`].
    /// A walking copy's model, loaded already: what a driver far off is made of.
    fn stand_in_model(&self) -> Option<u64> {
        self.copies
            .values()
            .find(|c| !c.vehicle && matches!(c.body, Made::Live(_)))
            .map(|c| c.model)
    }

    /// A vehicle of this world (not a copy, not one this player drives) of `model` near
    /// `pos`: the one the other player has just driven off in. This player's own vehicle
    /// counts once this player no longer drives it (got out, or getting out, of it with the
    /// other in it): its copy on their side sits a few metres off it, so it is looked for
    /// farther ([`OURS_NEAR_M`]) than a vehicle of the street.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn taken_from_us(&self, model: u64, pos: [f32; 3]) -> Option<EntityRef> {
        // SAFETY: as `tick`.
        unsafe {
            let me = self.call(Native::PLAYER_PED_ID, Args::new()).entity();
            if me.is_none() {
                return None;
            }
            let copies: Vec<EntityRef> = self
                .copies
                .values()
                .filter_map(|c| c.body.entity())
                .collect();
            let ours: Vec<EntityRef> = self
                .own_car
                .map(|(c, ..)| c)
                .into_iter()
                .chain(self.last_car.map(|(c, _)| c))
                .collect();
            let mut candidates = ours.clone();
            candidates.extend(self.nearby(me, true));
            candidates.into_iter().find(|&v| {
                let within = if ours.contains(&v) { OURS_NEAR_M } else { 6.0 };
                !copies.contains(&v)
                    && self
                        .call(Native::DOES_ENTITY_EXIST, Args::new().entity(v))
                        .flag()
                    && self
                        .call(
                            Native::GET_PED_IN_VEHICLE_SEAT,
                            Args::new().entity(v).int(-1),
                        )
                        .entity()
                        != me
                    && self
                        .call(Native::GET_ENTITY_MODEL, Args::new().entity(v))
                        .u64()
                        == model
                    && puppet::distance(
                        self.call(Native::GET_ENTITY_COORDS, Args::new().entity(v).flag(false))
                            .vec3(),
                        pos,
                    ) < within
            })
        }
    }

    /// This player's vehicle (now or the last) is of `model` and within [`OURS_NEAR_M`] of
    /// `pos`: what the other player reports is most likely this one (its copy on their
    /// side), not another to make.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn ours_near(&self, model: u64, pos: [f32; 3]) -> bool {
        let ours = self
            .own_car
            .map(|(c, m, _)| (c, m))
            .into_iter()
            .chain(self.last_car);
        // SAFETY: as `tick`.
        ours.into_iter().any(|(v, m)| unsafe {
            m == model
                && self
                    .call(Native::DOES_ENTITY_EXIST, Args::new().entity(v))
                    .flag()
                && puppet::distance(
                    self.call(Native::GET_ENTITY_COORDS, Args::new().entity(v).flag(false))
                        .vec3(),
                    pos,
                ) < OURS_NEAR_M
        })
    }

    /// The vehicle nearest the copy, within a few metres, not this player's own: the one
    /// the other player is getting into.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn vehicle_beside(&self, ped: EntityRef) -> Option<EntityRef> {
        // SAFETY: as `tick`.
        unsafe {
            let at = self
                .call(
                    Native::GET_ENTITY_COORDS,
                    Args::new().entity(ped).flag(false),
                )
                .vec3();
            let own = self.own_car.map(|(c, ..)| c);
            let mut candidates: Vec<EntityRef> = self
                .copies
                .values()
                .filter(|c| c.vehicle && !c.taken)
                .filter_map(|c| c.body.entity())
                .collect();
            candidates.extend(self.nearby(ped, true));
            candidates
                .into_iter()
                .filter(|&v| {
                    Some(v) != own
                        && !v.is_none()
                        && self
                            .call(Native::DOES_ENTITY_EXIST, Args::new().entity(v))
                            .flag()
                })
                .map(|v| {
                    (
                        puppet::distance(
                            self.call(Native::GET_ENTITY_COORDS, Args::new().entity(v).flag(false))
                                .vec3(),
                            at,
                        ),
                        v,
                    )
                })
                .filter(|&(d, _)| d < 6.0)
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, v)| v)
        }
    }

    /// The id of a live crowd copy of a vehicle of `model` within a few metres of `pos`.
    fn copy_of_model_near(&self, model: u64, pos: [f32; 3]) -> Option<u16> {
        self.copies.iter().find_map(|(&id, c)| {
            let live = c.vehicle && c.model == model && !c.taken && c.body.entity().is_some();
            let near = self
                .heards
                .by_id
                .get(&id)
                .and_then(|h| h.buffer.newest())
                .is_some_and(|s| puppet::distance(s.pos, pos) < 6.0);
            (live && near).then_some(id)
        })
    }

    unsafe fn crowd_copy_step(&mut self, id: u16, copy: &mut CrowdCopy, now: u64, me: [f32; 3]) {
        // A copy this player got into is theirs now: the sync no longer moves it.
        if let (Made::Live(entity), Some((car, ..))) = (&copy.body, self.own_car)
            && *entity == car
        {
            if !copy.taken {
                copy.taken = true;
                self.taken_copies += 1;
                tracing::info!(id, "coop: this player got into a crowd copy: let go of it");
            }
            return;
        }
        let Some(heard) = self.heards.by_id.get(&id) else {
            return;
        };
        let Some(sample) = heard.buffer.sample(now) else {
            return;
        };
        // Far ones every third tick (each its own), once made.
        let far = puppet::distance(me, sample.pos) > CROWD_NEAR_M;
        if far && matches!(copy.body, Made::Live(_)) && (self.ticks + u64::from(id)) % 3 != 0 {
            return;
        }
        // SAFETY: as `tick`.
        unsafe {
            // A parked vehicle of the model with the same ped at its wheel: both at once.
            if copy.vehicle
                && copy.driver_model != 0
                && copy.driver.is_none()
                && matches!(copy.body, Made::Failed { retry_ms } if now >= retry_ms)
                && let Some(rest) = self.pool.take_driven(copy.model, copy.driver_model)
            {
                let driver = rest.driver.map(|(_, ped)| ped).filter(|&ped| {
                    self.call(Native::DOES_ENTITY_EXIST, Args::new().entity(ped))
                        .flag()
                });
                if self
                    .call(Native::DOES_ENTITY_EXIST, Args::new().entity(rest.entity))
                    .flag()
                {
                    self.unpark(rest.entity, &sample);
                    copy.body = Made::Live(rest.entity);
                    (copy.origin, copy.live_ms) = ("pool with driver", now);
                    if let Some(ped) = driver {
                        self.show(ped);
                        copy.driver = Some(Made::Live(ped));
                        copy.seated = true;
                    }
                } else if let Some(ped) = driver {
                    self.delete(ped);
                }
            }
            let made = std::mem::replace(&mut copy.body, Made::Failed { retry_ms: 0 });
            let (was_live, reused) = (matches!(made, Made::Live(_)), self.pool.reused);
            copy.body = self.made_step(made, copy.vehicle, copy.model, &sample, now);
            let Made::Live(entity) = copy.body else {
                return;
            };
            if !was_live {
                (copy.origin, copy.live_ms) = (
                    if self.pool.reused != reused {
                        "pool"
                    } else {
                        "made"
                    },
                    now,
                );
            }
            if copy.vehicle {
                if copy.driver_model != 0 {
                    // The driver is a stand-in of a model already loaded, unless the player is
                    // near enough to meet it: then (with the car standing) the true one.
                    let near = puppet::distance(me, sample.pos) <= DRIVER_TRUE_M;
                    let standing =
                        sample.vel.iter().map(|v| v * v).sum::<f32>().sqrt() < puppet::CAR_STOPPED;
                    if copy.driver_shown == 0 {
                        copy.driver_shown = if near {
                            copy.driver_model
                        } else {
                            self.stand_in_model().unwrap_or(copy.driver_model)
                        };
                        self.drivers_stand_in += u32::from(copy.driver_shown != copy.driver_model);
                    } else if copy.driver_shown != copy.driver_model
                        && near
                        && standing
                        && !matches!(copy.driver, Some(Made::Pending { .. }))
                    {
                        if let Some(Made::Live(ped)) = copy.driver.take() {
                            self.delete(ped);
                        }
                        copy.driver = None;
                        copy.seated = false;
                        copy.driver_shown = copy.driver_model;
                        self.drivers_made_true += 1;
                    }
                    let driver = copy.driver.take().unwrap_or(Made::Failed { retry_ms: 0 });
                    // Drivers come last: only on a turn no copy is waiting for, one per turn
                    // (only seen, they matter least).
                    let begins = matches!(driver, Made::Failed { retry_ms } if now >= retry_ms);
                    let turn = !self.crowd_waiting
                        && now.saturating_sub(self.crowd_begun_ms) >= CROWD_BEGIN_GAP_MS;
                    if begins && turn {
                        self.crowd_begun_ms = now;
                    }
                    let driver = if begins && !turn {
                        driver
                    } else {
                        self.made_step(driver, false, copy.driver_shown, &sample, now)
                    };
                    if let Made::Live(ped) = driver
                        && !copy.seated
                    {
                        self.call(
                            Native::SET_PED_INTO_VEHICLE,
                            Args::new().entity(ped).entity(entity).int(-1),
                        );
                        copy.seated = true;
                    }
                    copy.driver = Some(driver);
                }
                let driver = copy
                    .driver
                    .as_ref()
                    .and_then(Made::entity)
                    .filter(|_| copy.seated);
                // Held (nothing new heard for a while): a standing car is still set right; a moving one is left.
                let standing =
                    sample.vel.iter().map(|v| v * v).sum::<f32>().sqrt() < puppet::CAR_STOPPED;
                // Trains, and anything moving with nobody at its wheel (a trailer, a carriage,
                // a car pushed), are put on their path each frame, not driven: driven apart
                // from the truck that tows it, a trailer fought it (seen in the game).
                let train = match self.trains.get(&copy.model) {
                    Some(&known) => known,
                    None => {
                        let known = self
                            .by_name("IS_THIS_MODEL_A_TRAIN", Args::new().cell(copy.model))
                            .is_ok_and(|r| r.int() & 0xff != 0);
                        self.trains.insert(copy.model, known);
                        known
                    }
                };
                if train || (copy.driver_model == 0 && !standing) {
                    if sample.mode != Mode::Held {
                        self.carry_car(&mut copy.car, entity, &sample);
                    }
                } else if sample.mode != Mode::Held || standing {
                    self.drive_car(&mut copy.car, entity, driver, None, &sample, now);
                }
            } else {
                self.drive(&mut copy.ped, entity, &sample, now);
            }
        }
    }

    /// One step of making a copy: asks for it, waits for it, sets it up; a copy the
    /// game removed (or one that could not be made) is asked for again later.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn made_step(
        &mut self,
        made: Made,
        vehicle: bool,
        model: u64,
        sample: &Sample,
        now: u64,
    ) -> Made {
        // SAFETY: as `tick`.
        unsafe {
            match made {
                Made::Failed { retry_ms } if now >= retry_ms => {
                    // One parked of this model: there at once, nothing to make.
                    while let Some(rest) = self.pool.take(vehicle, model) {
                        if let Some((_, ped)) = rest.driver {
                            self.delete(ped);
                        }
                        if self
                            .call(Native::DOES_ENTITY_EXIST, Args::new().entity(rest.entity))
                            .flag()
                        {
                            self.unpark(rest.entity, sample);
                            return Made::Live(rest.entity);
                        }
                    }
                    let begun = if vehicle {
                        self.vehicle_begin(model, sample.pos, sample.heading)
                    } else {
                        self.spawn_begin(model, ped_made_at(sample.pos), sample.heading)
                    };
                    match begun {
                        Ok(holder) => Made::Pending { holder, frames: 0 },
                        Err(why) => {
                            self.crowd_failed += 1;
                            tracing::debug!("coop: a crowd copy of {model:#x}: {why}");
                            Made::Failed {
                                retry_ms: now + SPAWN_RETRY_MS,
                            }
                        }
                    }
                }
                Made::Pending { holder, frames } => match self.spawn_poll(&holder) {
                    Ok(Some(entity)) => {
                        self.crowd_made += 1;
                        self.show(entity);
                        self.copy_setup(entity, vehicle);
                        Made::Live(entity)
                    }
                    Ok(None) if frames < SPAWN_FRAMES => Made::Pending {
                        holder,
                        frames: frames + 1,
                    },
                    Ok(None) => {
                        // Releasing a task that still runs corrupts the script heap: it stays held.
                        std::mem::forget(holder);
                        self.crowd_failed += 1;
                        Made::Failed {
                            retry_ms: now + SPAWN_RETRY_MS,
                        }
                    }
                    Err(why) => {
                        self.crowd_failed += 1;
                        tracing::debug!("coop: a crowd copy of {model:#x}: {why}");
                        Made::Failed {
                            retry_ms: now + SPAWN_RETRY_MS,
                        }
                    }
                },
                Made::Live(entity)
                    if !self
                        .call(Native::DOES_ENTITY_EXIST, Args::new().entity(entity))
                        .flag() =>
                {
                    self.crowd_vanished += 1;
                    Made::Failed {
                        retry_ms: now + 500,
                    }
                }
                other => other,
            }
        }
    }

    /// Holds a vehicle at high detail, or lets it go.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn hd_force(&self, vehicle: EntityRef, on: bool) {
        if self.natives.has(Native::SET_FORCE_HD_VEHICLE) {
            // SAFETY: as `tick`.
            unsafe {
                self.call(
                    Native::SET_FORCE_HD_VEHICLE,
                    Args::new().entity(vehicle).flag(on),
                )
            };
        }
    }

    /// Crowd vehicle copies' detail: each asks for its high-detail model once made, so it is
    /// loaded while the copy is still far; held on while near (see [`CROWD_HD_ON_M`]).
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn crowd_hd_step(&mut self, now: u64, me: [f32; 3]) {
        if now.saturating_sub(self.crowd_hd_ms) < CROWD_HD_EVERY_MS {
            return;
        }
        self.crowd_hd_ms = now;
        let on = self.crowd_hd;
        let ask = self.natives.has(Native::REQUEST_VEHICLE_HIGH_DETAIL_MODEL);
        let ids: Vec<u16> = self.copies.keys().copied().collect();
        for id in ids {
            let Some(at) = self.heards.by_id.get(&id).map(|h| h.entry.pos) else {
                continue;
            };
            let Some(copy) = self.copies.get(&id) else {
                continue;
            };
            let (true, false, Made::Live(entity)) = (copy.vehicle, copy.taken, &copy.body) else {
                continue;
            };
            let entity = *entity;
            let d = puppet::distance(me, at);
            let force = on && (d < CROWD_HD_ON_M || (copy.hd_forced && d < CROWD_HD_OFF_M));
            let (asked, forced) = (copy.hd_asked, copy.hd_forced);
            // SAFETY: as `tick`.
            unsafe {
                if on && ask && !asked {
                    self.call(
                        Native::REQUEST_VEHICLE_HIGH_DETAIL_MODEL,
                        Args::new().entity(entity),
                    );
                }
                if force != forced {
                    self.hd_force(entity, force);
                }
            }
            if let Some(copy) = self.copies.get_mut(&id) {
                copy.hd_asked |= on && ask;
                copy.hd_forced = force;
            }
        }
    }

    /// Removes copy `id`: its driver, then it. One still being made is removed once it is.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn crowd_remove(&mut self, id: u16) {
        let Some(mut copy) = self.copies.remove(&id) else {
            return;
        };
        if copy.taken {
            // This player's vehicle now: left in the world as it is.
            return;
        }
        // SAFETY: as `tick`.
        unsafe {
            // Parked or gone, it need not stay detailed.
            if let (true, Made::Live(entity)) = (copy.hd_forced, &copy.body) {
                self.hd_force(*entity, false);
            }
            if let (true, Made::Live(entity)) = (self.pooling(), &copy.body)
                && self
                    .call(Native::DOES_ENTITY_EXIST, Args::new().entity(*entity))
                    .flag()
            {
                let entity = *entity;
                // Its driver stays at the wheel if seated; one not yet there is removed as before.
                let driver = match copy.driver.take() {
                    Some(Made::Live(ped))
                        if copy.seated
                            && self
                                .call(Native::DOES_ENTITY_EXIST, Args::new().entity(ped))
                                .flag() =>
                    {
                        self.call(
                            Native::SET_ENTITY_VISIBLE,
                            Args::new().entity(ped).flag(false),
                        );
                        Some((copy.driver_model, ped))
                    }
                    Some(Made::Live(ped)) => {
                        self.delete(ped);
                        None
                    }
                    Some(Made::Pending { holder, .. }) => {
                        self.crowd_orphans.push((holder, false));
                        None
                    }
                    _ => None,
                };
                self.park(entity);
                let rest = crate::pool::Rest {
                    vehicle: copy.vehicle,
                    model: copy.model,
                    entity,
                    driver,
                    since_ms: self.net.now_ms(),
                };
                if let Some(gone) = self.pool.put(rest) {
                    self.rest_delete(gone);
                }
                return;
            }
            for (made, vehicle) in [(copy.driver, false), (Some(copy.body), copy.vehicle)] {
                match made {
                    Some(Made::Live(entity)) => {
                        if vehicle {
                            self.delete_vehicle(entity);
                        } else {
                            self.delete(entity);
                        }
                    }
                    Some(Made::Pending { holder, .. }) => {
                        self.crowd_orphans.push((holder, vehicle))
                    }
                    _ => {}
                }
            }
        }
    }

    /// Makes an entity a copy to be moved by co-op: the game leaves it be, nothing hurts
    /// it, and a ped does what it is told and nothing of its own.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn copy_setup(&self, entity: EntityRef, vehicle: bool) {
        // SAFETY: as `tick`.
        unsafe {
            self.call(
                Native::SET_ENTITY_AS_MISSION_ENTITY,
                Args::new().entity(entity).flag(true).flag(true),
            );
            self.call(
                Native::SET_ENTITY_INVINCIBLE,
                Args::new().entity(entity).flag(true),
            );
            if vehicle {
                if self.natives.has(Native::SET_VEHICLE_ENGINE_ON) {
                    self.call(
                        Native::SET_VEHICLE_ENGINE_ON,
                        Args::new().entity(entity).flag(true).flag(true).flag(false),
                    );
                }
            } else {
                self.call(
                    Native::TASK_SET_BLOCKING_OF_NON_TEMPORARY_EVENTS,
                    Args::new().entity(entity).flag(true),
                );
                if self.natives.has(Native::SET_PED_KEEP_TASK) {
                    self.call(
                        Native::SET_PED_KEEP_TASK,
                        Args::new().entity(entity).flag(true),
                    );
                }
            }
        }
    }

    /// Guest: keeps one of its own game's crowd as a copy to use (parked until an entry
    /// of its model comes), where it would have been removed: a ped on foot, or a vehicle
    /// with nobody at its wheel. Whether it did.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn adopt(&mut self, entity: EntityRef, vehicle: bool) -> bool {
        if !self.config.adopt || !self.pooling() || !self.pool.has_room() {
            return false;
        }
        // SAFETY: as `tick`.
        unsafe {
            let taken = if vehicle {
                !self
                    .call(
                        Native::GET_PED_IN_VEHICLE_SEAT,
                        Args::new().entity(entity).int(-1),
                    )
                    .entity()
                    .is_none()
            } else {
                self.call(
                    Native::IS_PED_IN_ANY_VEHICLE,
                    Args::new()
                        .entity(entity)
                        .flag(false)
                        .flag(false)
                        .flag(false),
                )
                .flag()
            };
            let model = self
                .call(Native::GET_ENTITY_MODEL, Args::new().entity(entity))
                .u64();
            if taken || model == 0 {
                return false;
            }
            self.copy_setup(entity, vehicle);
            self.park(entity);
            // Room was asked for above: none goes for this one.
            let _ = self.pool.put(crate::pool::Rest {
                vehicle,
                model,
                entity,
                driver: None,
                since_ms: self.net.now_ms(),
            });
            true
        }
    }

    /// Whether copies no longer needed are kept for the next of their model.
    fn pooling(&self) -> bool {
        self.config.pool && self.natives.has(Native::FREEZE_ENTITY_POSITION)
    }

    /// Parks a copy: held still, unseen, and under the ground where nothing meets it.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn park(&self, entity: EntityRef) {
        // SAFETY: as `tick`.
        unsafe {
            let at = self
                .call(
                    Native::GET_ENTITY_COORDS,
                    Args::new().entity(entity).flag(false),
                )
                .vec3();
            self.call(
                Native::SET_ENTITY_VELOCITY,
                Args::new().entity(entity).vec3([0.0; 3]),
            );
            self.call(
                Native::FREEZE_ENTITY_POSITION,
                Args::new().entity(entity).flag(true),
            );
            self.call(
                Native::SET_ENTITY_VISIBLE,
                Args::new().entity(entity).flag(false),
            );
            let under = [at[0], at[1], at[2] - PARK_UNDER_M];
            self.call(
                Native::SET_ENTITY_COORDS_NO_OFFSET,
                Args::new()
                    .entity(entity)
                    .vec3(under)
                    .flag(false)
                    .flag(false)
                    .flag(false)
                    .float(-1.0),
            );
        }
    }

    /// Brings a parked copy back, where `sample` has its new entry.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn unpark(&self, entity: EntityRef, sample: &Sample) {
        // SAFETY: as `tick`.
        unsafe {
            self.call(
                Native::FREEZE_ENTITY_POSITION,
                Args::new().entity(entity).flag(false),
            );
            self.call(
                Native::SET_ENTITY_COORDS_NO_OFFSET,
                Args::new()
                    .entity(entity)
                    .vec3(sample.pos)
                    .flag(false)
                    .flag(false)
                    .flag(false)
                    .float(-1.0),
            );
            self.call(
                Native::SET_ENTITY_HEADING,
                Args::new().entity(entity).float(sample.heading),
            );
            self.call(
                Native::SET_ENTITY_VELOCITY,
                Args::new().entity(entity).vec3(sample.vel),
            );
            self.show(entity);
        }
    }

    /// Deletes a parked copy and its driver.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn rest_delete(&self, rest: crate::pool::Rest<EntityRef>) {
        // SAFETY: as `tick`.
        unsafe {
            if let Some((_, ped)) = rest.driver {
                self.delete(ped);
            }
            if rest.vehicle {
                self.delete_vehicle(rest.entity);
            } else {
                self.delete(rest.entity);
            }
        }
    }

    /// Copies whose entries went while they were being made: removed when they come.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn crowd_orphans_step(&mut self) {
        let orphans = std::mem::take(&mut self.crowd_orphans);
        for (holder, vehicle) in orphans {
            // SAFETY: as `tick`.
            unsafe {
                match self.spawn_poll(&holder) {
                    Ok(Some(entity)) if vehicle => self.delete_vehicle(entity),
                    Ok(Some(entity)) => self.delete(entity),
                    Ok(None) => self.crowd_orphans.push((holder, vehicle)),
                    Err(_) => {}
                }
            }
        }
    }

    /// Guest: removes up to [`CROWD_CLEAR_MAX`] of what its own game put near the
    /// player (nearest first), never ours or a player's.
    ///
    /// # Safety
    /// As [`Game::tick`].
    /// The other player as a dot on the minimap: a coordinate blip (the objective style, the
    /// one seen to draw: a pink dot) moved to where their copy is shown, so it is there even
    /// when they are too far away for a copy.
    /// Guest: the host's missions, followed. While the host's screen is faded out, a cutscene
    /// plays or a switch runs (its scene flags), the player is held (frozen, invincible); after
    /// it, or when the host jumps more than [`FOLLOW_JUMP_M`] between two updates (a fast
    /// travel, a mission's skip), the player is put beside the host if more than
    /// [`FOLLOW_NEAR_M`] away. The mission itself runs only in the host's game.
    unsafe fn follow_step(
        &mut self,
        connected: bool,
        sample: Option<&Sample>,
        local: Option<&PlayerState>,
    ) {
        let host = sample.filter(|s| {
            connected && self.config.follow && self.config.role == Role::Guest && s.age_ms < 5000
        });
        let hold =
            host.is_some_and(|s| s.latest.flags & (FLAG_FADED | FLAG_CUTSCENE | FLAG_SWITCH) != 0);
        // SAFETY (each call): as `tick`; the player's own ped.
        let me = unsafe { self.call(Native::PLAYER_PED_ID, Args::new()) }.entity();
        if me.is_none() {
            return;
        }
        if hold != self.follow.held {
            self.follow.held = hold;
            self.follow.reason = host.map_or(0, |s| s.latest.flags);
            tracing::info!(
                hold,
                flags = self.follow.reason,
                "coop: follow: {}",
                if hold {
                    "the host is in a scene: held"
                } else {
                    "let go"
                }
            );
            unsafe {
                self.call(
                    Native::FREEZE_ENTITY_POSITION,
                    Args::new().entity(me).flag(hold),
                );
                self.call(
                    Native::SET_ENTITY_INVINCIBLE,
                    Args::new().entity(me).flag(hold),
                );
            }
            if !hold {
                self.follow.beside = true;
            }
        }
        let Some(host) = host else {
            self.follow.last_host = None;
            return;
        };
        let latest = host.latest.pos;
        if let Some(before) = self.follow.last_host
            && distance(before, latest) > FOLLOW_JUMP_M
        {
            tracing::info!(
                m = distance(before, latest),
                "coop: follow: the host jumped"
            );
            self.follow.beside = true;
        }
        self.follow.last_host = Some(latest);
        if self.follow.beside && !hold {
            self.follow.beside = false;
            if let Some(local) = local
                && distance(local.pos, latest) > FOLLOW_NEAR_M
            {
                let to = [latest[0] + 2.0, latest[1] + 2.0, latest[2]];
                tracing::info!(from = ?local.pos, ?to, "coop: follow: put beside the host");
                self.follow.moved += 1;
                let args = Args::new()
                    .entity(me)
                    .vec3(to)
                    .flag(false)
                    .flag(false)
                    .flag(false)
                    .float(-1.0);
                unsafe { self.call(Native::SET_ENTITY_COORDS_NO_OFFSET, args) };
            }
        }
    }

    unsafe fn blip_step(
        &mut self,
        now: u64,
        connected: bool,
        sample: Option<&Sample>,
        car: Option<&Sample>,
    ) {
        // SAFETY (each call): in the game script thread the tick runs in, with blip handles
        // this blip_step made.
        use crate::blips::{Act, Target};
        /// blip_style_objective.
        const STYLE: u64 = 0x1857_A152;
        let want = sample
            .filter(|s| self.config.blips && connected && s.age_ms < 5000)
            .map(|s| {
                let in_vehicle = s.latest.move_state == MOVE_VEHICLE;
                let at = car.filter(|_| in_vehicle).unwrap_or(s);
                Target {
                    pos: at.pos,
                    heading: at.heading,
                    in_vehicle,
                }
            });
        if let Some(handle) = self.blips.handle()
            && now.saturating_sub(self.blip_checked_ms) >= 1000
        {
            self.blip_checked_ms = now;
            if !unsafe { self.call(Native::DOES_BLIP_EXIST, Args::new().int(handle as i32)) }.flag()
            {
                tracing::info!(handle, "coop: the other player's blip is gone; made again");
                self.blips.gone(now);
            }
        }
        let mut acts = self.blips.step(now, want.as_ref());
        while let Some(act) = acts.pop() {
            match act {
                Act::Create { pos, heading, .. } => {
                    let handle = unsafe {
                        self.call(
                            Native::BLIP_ADD_FOR_COORDS,
                            Args::new().cell(STYLE).vec3(pos),
                        )
                    }
                    .int() as u32 as u64;
                    if handle == 0 {
                        tracing::warn!("coop: no blip for the other player");
                        self.blips.failed(now);
                    } else {
                        self.blip_checked_ms = now;
                        acts.extend(self.blips.made(now, handle, pos, heading, want.is_some()));
                    }
                }
                Act::Move { handle, pos, .. } => {
                    unsafe {
                        self.call(
                            Native::SET_BLIP_COORDS,
                            Args::new().int(handle as i32).vec3(pos),
                        )
                    };
                }
                Act::Remove { handle } => unsafe { self.blip_remove(handle) },
            }
        }
    }

    /// # Safety
    /// In the tick's script thread; `handle` a blip `blip_step` made.
    unsafe fn blip_remove(&mut self, handle: u64) {
        // REMOVE_BLIP takes the handle's address (and zeroes it).
        let mut cell = Box::new(handle);
        // SAFETY: the caller's promise.
        unsafe {
            self.call(
                Native::REMOVE_BLIP,
                Args::new().cell(&mut *cell as *mut u64 as u64),
            )
        };
    }

    /// The other player's blip taken off the map (co-op turning off, or reloading: the next
    /// copy knows nothing of it); a later Host or Join makes one again.
    ///
    /// # Safety
    /// In the tick's script thread.
    pub(super) unsafe fn blips_clear(&mut self) {
        if let Some(crate::blips::Act::Remove { handle }) = self.blips.shutdown() {
            // SAFETY: the caller's promise.
            unsafe { self.blip_remove(handle) };
        }
        self.blips = crate::blips::Blips::new();
    }

    unsafe fn crowd_clear(&mut self) {
        // SAFETY: as `tick`.
        unsafe {
            let me = self.call(Native::PLAYER_PED_ID, Args::new()).entity();
            if me.is_none() {
                return;
            }
            let ours = self.ours();
            // Each kind its own budget: with one, cars driving in took it every
            // pass and peds were never reached.
            for (k, vehicles) in [true, false].into_iter().enumerate() {
                let mut left = CROWD_CLEAR_MAX;
                let list = self.nearby(me, vehicles);
                let removed = self.crowd_clear_last[k][3];
                self.crowd_clear_last[k] = [list.len() as u32, 0, 0, removed];
                for e in list {
                    if ours.contains(&e) {
                        self.crowd_clear_last[k][1] += 1;
                        continue;
                    }
                    let player_in = if vehicles {
                        let at_wheel = self
                            .call(
                                Native::GET_PED_IN_VEHICLE_SEAT,
                                Args::new().entity(e).int(-1),
                            )
                            .entity();
                        !at_wheel.is_none()
                            && (ours.contains(&at_wheel)
                                || self
                                    .call(Native::IS_PED_A_PLAYER, Args::new().entity(at_wheel))
                                    .flag())
                    } else {
                        self.call(Native::IS_PED_A_PLAYER, Args::new().entity(e))
                            .flag()
                    };
                    if player_in {
                        self.crowd_clear_last[k][2] += 1;
                        continue;
                    }
                    // A mission's people and cars are the mission's: never removed.
                    if self
                        .call(Native::IS_ENTITY_A_MISSION_ENTITY, Args::new().entity(e))
                        .flag()
                    {
                        self.crowd_clear_last[k][2] += 1;
                        continue;
                    }
                    // Ownership: only what is in the other's zone.
                    if let Some(view) = self.own_view {
                        let me = if self.config.role == Role::Host {
                            crate::owner::Side::Host
                        } else {
                            crate::owner::Side::Guest
                        };
                        let pos = self
                            .call(Native::GET_ENTITY_COORDS, Args::new().entity(e).flag(false))
                            .vec3();
                        if crate::owner::zone_owner(None, pos, &view) == me {
                            self.own_spared += 1;
                            continue;
                        }
                    }
                    if left == 0 {
                        continue; // counted, removed on a later pass
                    }
                    if self.adopt(e, vehicles) {
                        self.crowd_adopted += 1;
                    } else {
                        self.remove_ambient(e, vehicles);
                    }
                    self.crowd_cleared += 1;
                    self.crowd_clear_last[k][3] += 1;
                    left -= 1;
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Clock and weather
    // -----------------------------------------------------------------------

    /// # Safety
    /// As [`Game::tick`].
    unsafe fn read_world(&self) -> Option<WorldState> {
        if !self.natives.has(Native::GET_CLOCK_HOURS) {
            return None;
        }
        // SAFETY: as `tick`; GET_CURR_WEATHER_STATE writes a dword through each pointer.
        unsafe {
            let clock = |native| self.call(native, Args::new()).int().clamp(0, 59) as u8;
            let (mut prev, mut next, mut blend) = (0u64, 0u64, 0u64);
            let out = Args::new()
                .cell(&raw mut prev as u64)
                .cell(&raw mut next as u64)
                .cell(&raw mut blend as u64);
            self.call(Native::GET_CURR_WEATHER_STATE, out);
            let blend = f32::from_bits(blend as u32);
            Some(WorldState {
                hour: clock(Native::GET_CLOCK_HOURS).min(23),
                minute: clock(Native::GET_CLOCK_MINUTES),
                second: clock(Native::GET_CLOCK_SECONDS),
                weather_prev: prev as u32,
                weather_next: next as u32,
                blend: if blend.is_finite() {
                    blend.clamp(0.0, 1.0)
                } else {
                    0.0
                },
            })
        }
    }

    /// # Safety
    /// As [`Game::tick`].
    unsafe fn world_step(
        &mut self,
        now: u64,
        connected: bool,
        epoch: u64,
        world_in: Option<(u64, WorldState)>,
    ) {
        // SAFETY (the calls below): as `tick`.
        if epoch != self.epoch {
            self.epoch = epoch;
            self.recorder.event(
                if connected {
                    "connected"
                } else {
                    "disconnected"
                },
                &format!("epoch {epoch}"),
            );
            // Another connection has heard none of the looks and outfits: all are new to it.
            self.crowd_look_sent.clear();
            self.crowd_outfit_sent.clear();
            self.own_look_sent = (0, 0);
            self.host_clock.clear();
            if !connected && self.weather_set.take().is_some() {
                // The host is gone: the weather is the game's own again.
                unsafe { self.call(Native::CLEAR_WEATHER_TYPE_PERSIST, Args::new()) };
                tracing::info!("coop: weather handed back to the game");
            }
        }
        match self.config.role {
            Role::Host => {
                // Every frame: the session sends the newest, and a clock read even a
                // second before it is sent is 30 game seconds behind.
                {
                    let world = unsafe { self.read_world() };
                    self.net.shared().world_out = world;
                }
            }
            Role::Guest => {
                let seconds =
                    |h: u8, m: u8, s: u8| i32::from(h) * 3600 + i32::from(m) * 60 + i32::from(s);
                let new = world_in.filter(|&(count, _)| connected && count != self.world_seen);
                if let Some((_, host)) = new {
                    self.host_clock
                        .heard(now, seconds(host.hour, host.minute, host.second));
                }
                // The clock: where the host's is now, looked at a few times a second.
                if connected
                    && self.config.time
                    && self.natives.has(Native::SET_CLOCK_TIME)
                    && now.saturating_sub(self.clock_checked_ms) >= CLOCK_CHECK_MS
                    && let Some(want) = self.host_clock.now(now)
                {
                    self.clock_checked_ms = now;
                    // SAFETY: as `tick`.
                    let own = unsafe {
                        let clock =
                            |native| self.call(native, Args::new()).int().clamp(0, 59) as u8;
                        seconds(
                            clock(Native::GET_CLOCK_HOURS).min(23),
                            clock(Native::GET_CLOCK_MINUTES),
                            clock(Native::GET_CLOCK_SECONDS),
                        )
                    };
                    let ahead = crate::clock::ahead_s(want, own);
                    self.clock_off.add(ahead.abs() as f32);
                    if ahead.abs() > puppet::CLOCK_SLACK_S {
                        let args = Args::new()
                            .int((want / 3600).into())
                            .int((want / 60 % 60).into())
                            .int((want % 60).into())
                            .flag(false);
                        unsafe { self.call(Native::SET_CLOCK_TIME, args) };
                        self.clock_sets += 1;
                        self.recorder
                            .event("clock set", &format!("{ahead} s apart"));
                        if self.clock_sets <= 5 {
                            tracing::info!(
                                "coop: clock set to where the host's is, {:02}:{:02}:{:02} (was {:02}:{:02}:{:02}, {ahead} s apart)",
                                want / 3600,
                                want / 60 % 60,
                                want % 60,
                                own / 3600,
                                own / 60 % 60,
                                own % 60
                            );
                        }
                    }
                }
                let Some((count, host)) = new else { return };
                self.world_seen = count;
                let Some(own) = (unsafe { self.read_world() }) else {
                    return;
                };
                match self.config.weather {
                    Weather::Off => {}
                    Weather::Type => {
                        let want = puppet::main_weather(&host);
                        // Set again only if the game has not followed after 10 s.
                        let recently = self.weather_set.is_some_and(|(set, at)| {
                            set == want && now.saturating_sub(at) < 10_000
                        });
                        if want != 0 && want != puppet::main_weather(&own) && !recently {
                            let args = Args::new()
                                .cell(want.into())
                                .flag(true)
                                .flag(false)
                                .flag(true)
                                .float(0.0)
                                .flag(false)
                                .flag(false);
                            unsafe { self.call(Native::SET_WEATHER_TYPE, args) };
                            self.note_weather(want, now, &own);
                        }
                    }
                    Weather::State => {
                        // Other weathers: set at once. Only the blend apart (a change under way,
                        // each game running its own): set when well apart, and not again for 10 s.
                        let other = host.weather_prev != own.weather_prev
                            || host.weather_next != own.weather_next;
                        let blend_apart = (host.blend - own.blend).abs() > WEATHER_BLEND_SLACK;
                        let recently = self
                            .weather_set
                            .is_some_and(|(_, at)| now.saturating_sub(at) < 10_000);
                        if (other || (blend_apart && !recently)) && host.weather_prev != 0 {
                            let args = Args::new()
                                .cell(host.weather_prev.into())
                                .cell(host.weather_next.into())
                                .float(host.blend)
                                .flag(false);
                            unsafe { self.call(Native::SET_CURR_WEATHER_STATE, args) };
                            self.note_weather(puppet::main_weather(&host), now, &own);
                        }
                    }
                }
            }
        }
    }

    fn note_weather(&mut self, want: u32, now: u64, own: &WorldState) {
        self.weather_set = Some((want, now));
        self.weather_sets += 1;
        if self.weather_sets <= 5 {
            tracing::info!(
                "coop: weather set to the host's {want:#010x} (was {:#010x} > {:#010x} at {:.2})",
                own.weather_prev,
                own.weather_next,
                own.blend
            );
        }
    }

    // -----------------------------------------------------------------------
    // The debug port
    // -----------------------------------------------------------------------

    /// Answers the lines waiting on the debug port, and follows the peds it asked for.
    ///
    /// # Safety
    /// As [`Game::tick`].
    /// The `traffic` cars: made one at a time (car, then its driver, seated), then driven
    /// round their circle toward a point ahead on it, stopped part of each cycle.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn traffic_step(&mut self, now: u64) {
        let mut cars = std::mem::take(&mut self.traffic);
        let mut making = false;
        // SAFETY: as `tick`.
        unsafe {
            for t in &mut cars {
                if t.failed {
                    continue;
                }
                let theta0 = (t.radius * 0.37) % std::f32::consts::TAU;
                if let Some((holder, frames)) = t.waiting.take() {
                    making = true;
                    match self.spawn_poll(&holder) {
                        Ok(Some(e)) => {
                            if t.car.is_none() {
                                t.car = Some(e);
                            } else {
                                self.call(
                                    Native::SET_PED_INTO_VEHICLE,
                                    Args::new().entity(e).entity(t.car.unwrap_or(e)).int(-1),
                                );
                                t.driver = Some(e);
                            }
                        }
                        Ok(None) if frames < SPAWN_FRAMES => t.waiting = Some((holder, frames + 1)),
                        Ok(None) => {
                            std::mem::forget(holder);
                            t.failed = true;
                        }
                        Err(why) => {
                            tracing::info!("coop: debug: traffic car not made: {why}");
                            t.failed = true;
                        }
                    }
                    continue;
                }
                if t.car.is_none() || t.driver.is_none() {
                    if making {
                        continue; // one create task at a time
                    }
                    let at = [
                        t.center[0] + t.radius * theta0.cos(),
                        t.center[1] + t.radius * theta0.sin(),
                        t.center[2] + 0.5,
                    ];
                    let heading = if t.dir > 0.0 {
                        theta0
                    } else {
                        theta0 + std::f32::consts::PI
                    };
                    let begun = if t.car.is_none() {
                        self.vehicle_begin(TRAFFIC_CAR, at, heading)
                    } else {
                        self.spawn_begin(TRAFFIC_DRIVER, [at[0], at[1], at[2] + 2.0], heading)
                    };
                    match begun {
                        Ok(holder) => {
                            t.waiting = Some((holder, 0));
                            making = true;
                        }
                        Err(why) => {
                            tracing::info!("coop: debug: traffic car not begun: {why}");
                            t.failed = true;
                        }
                    }
                    continue;
                }
                let (Some(car), Some(ped)) = (t.car, t.driver) else {
                    continue;
                };
                if now.saturating_sub(t.driven_ms) < 500 {
                    continue;
                }
                t.driven_ms = now;
                // Seated again until the game says the driver is in (a ped just made is not
                // always taken in at once: seen standing beside its car, sent as a walker).
                if !self
                    .call(
                        Native::IS_PED_IN_ANY_VEHICLE,
                        Args::new().entity(ped).flag(false).flag(false).flag(false),
                    )
                    .flag()
                {
                    self.call(
                        Native::SET_PED_INTO_VEHICLE,
                        Args::new().entity(ped).entity(car).int(-1),
                    );
                    continue;
                }
                // The game's own driver steers (forcing the heading each frame made the cars
                // hop): toward a point 15 m ahead on the circle, braked part of each cycle.
                let phase = now.saturating_sub(t.started_ms) % TRAFFIC_CYCLE_MS;
                if TRAFFIC_STOP_MS.contains(&phase) {
                    if t.now_speed > 0.0 {
                        t.now_speed = 0.0;
                        self.call(
                            Native::TASK_VEHICLE_TEMP_ACTION,
                            Args::new().entity(ped).entity(car).int(27).int(10_000),
                        );
                    }
                    continue;
                }
                t.now_speed = t.speed;
                let p = self
                    .call(
                        Native::GET_ENTITY_COORDS,
                        Args::new().entity(car).flag(false),
                    )
                    .vec3();
                let theta =
                    (p[1] - t.center[1]).atan2(p[0] - t.center[0]) + t.dir * 15.0 / t.radius;
                let to = [
                    t.center[0] + t.radius * theta.cos(),
                    t.center[1] + t.radius * theta.sin(),
                    t.center[2],
                ];
                let args = Args::new()
                    .entity(ped)
                    .entity(car)
                    .vec3(to)
                    .float(t.speed)
                    .float(2.0)
                    .cell(0)
                    .flag(false);
                self.call(Native::TASK_VEHICLE_DRIVE_STRAIGHT_TO_POINT, args);
            }
        }
        self.traffic = cars;
    }

    unsafe fn debug_step(&mut self) {
        let Some(debug) = self.debug.clone() else {
            return;
        };
        for _ in 0..8 {
            let Some((line, answer)) = debug.next() else {
                break;
            };
            // `every MS LINE...`: the line is run again each tick for MS milliseconds (inputs a
            // game resets each frame, held); `every off` stops them all.
            let text = if let Some(rest) = line.strip_prefix("every ") {
                let (ms, again) = rest.split_once(' ').unwrap_or((rest, ""));
                if ms == "off" {
                    let n = self.repeating.len();
                    self.repeating.clear();
                    format!("{n} lines no longer run")
                } else if let (Ok(ms), false) = (ms.parse::<u64>(), again.is_empty()) {
                    let until = self.net.now_ms() + ms;
                    self.repeating.push((again.to_owned(), until));
                    // SAFETY: as `tick`.
                    let first = unsafe { self.command(again) }
                        .unwrap_or_else(|why| format!("error: {why}"));
                    format!("each tick for {ms} ms: {again} (first: {first})")
                } else {
                    "every MS LINE... | every off".to_owned()
                }
            } else {
                // SAFETY: as `tick`.
                unsafe { self.command(&line) }.unwrap_or_else(|why| format!("error: {why}"))
            };
            tracing::info!("coop: debug: {line} -> {text}");
            let _ = answer.send(text);
        }
        let now = self.net.now_ms();
        self.repeating.retain(|(_, until)| now < *until);
        for (line, _) in self.repeating.clone() {
            // SAFETY: as `tick`.
            let _ = unsafe { self.command(&line) };
        }
        if self.calm {
            // SAFETY: as `tick`.
            unsafe { self.calm_step() };
        }
        if let (Some(cam), true) = (self.cam, self.cam_on) {
            // SAFETY: as `tick`.
            unsafe {
                let _ = self.by_name("SET_CAM_ACTIVE", Args::new().cell(cam).flag(true));
                let _ = self.by_name(
                    "RENDER_SCRIPT_CAMS",
                    Args::new()
                        .flag(true)
                        .flag(false)
                        .int(0)
                        .flag(true)
                        .flag(false)
                        .int(0),
                );
            }
        }
        if let (Some(cam), true, Some((entity, offset))) = (self.cam, self.cam_on, self.cam_follow)
        {
            // SAFETY: as `tick`.
            unsafe {
                let at = self
                    .call(
                        Native::GET_ENTITY_COORDS,
                        Args::new().entity(entity).flag(false),
                    )
                    .vec3();
                let from = [at[0] + offset[0], at[1] + offset[1], at[2] + offset[2]];
                let _ = self.by_name(
                    "SET_CAM_COORD",
                    Args::new().cell(cam).vec3(from).flag(false),
                );
            }
        }
        if !self.traffic.is_empty() {
            // SAFETY: as `tick`.
            unsafe { self.traffic_step(now) };
        }
        let pending = std::mem::take(&mut self.extra_pending);
        for (holder, frames, model) in pending {
            // SAFETY: as `tick`.
            match unsafe { self.spawn_poll(&holder) } {
                Ok(Some(entity)) => {
                    tracing::info!(
                        "coop: debug: ped x{} of model {model:#018x} is in the world after {frames} frames",
                        self.extras.len()
                    );
                    // SAFETY: as `tick`.
                    unsafe { self.show(entity) };
                    self.extras.push((entity, model));
                }
                Ok(None) if frames < SPAWN_FRAMES => {
                    self.extra_pending.push((holder, frames + 1, model))
                }
                Ok(None) => {
                    std::mem::forget(holder);
                    tracing::warn!("coop: debug: ped of model {model:#018x} never came");
                }
                Err(why) => tracing::warn!("coop: debug: ped of model {model:#018x}: {why}"),
            }
        }
    }

    /// Keeps the police off the player: the wanted level is cleared and held off every
    /// frame, the ceiling and the police's blindness said again twice a second (the
    /// game's scripts set those back now and then).
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn calm_step(&mut self) {
        // SAFETY: the caller's promise.
        unsafe {
            let Some(me) = self.named("me") else { return };
            let _ = self.by_name("CLEAR_PLAYER_WANTED_LEVEL", Args::new().entity(me));
            let _ = self.by_name(
                "_SET_DISABLE_PLAYER_WANTED_LEVEL",
                Args::new().entity(me).flag(true),
            );
            if self.calm_frames % 30 == 0 {
                let _ = self.by_name("SET_MAX_WANTED_LEVEL", Args::new().int(0));
                let _ = self.by_name(
                    "SET_POLICE_IGNORE_PLAYER",
                    Args::new().entity(me).flag(true),
                );
            }
        }
        self.calm_frames = self.calm_frames.wrapping_add(1);
    }

    /// Calls a native of `natives.tsv` by name (the debug port's own commands;
    /// the layouts were tried in the game first).
    ///
    /// # Safety
    /// As [`Game::tick`], with the native's own layout.
    unsafe fn by_name(&self, name: &str, args: Args) -> Result<Ret, String> {
        let &(id, rva, ..) = self
            .all
            .get(name)
            .ok_or_else(|| format!("{name} is not in natives.tsv"))?;
        // SAFETY: the title's mapped code.
        let text = unsafe {
            std::slice::from_raw_parts(
                (self.base + self.text.0 as usize) as *const u8,
                self.text.1 as usize,
            )
        };
        if native_id_at(
            Code {
                rva: self.text.0,
                bytes: text,
            },
            rva,
            None,
        ) != Some(id)
        {
            return Err(format!(
                "{name}: the code at {rva:#x} is not the handler of {id:#x}"
            ));
        }
        // SAFETY: the caller's promise.
        Ok(unsafe { call_at(self.base + rva as usize, args) })
    }

    /// An entity by the name the debug port gives it.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn named(&self, word: &str) -> Option<EntityRef> {
        match word {
            // SAFETY: as `tick`.
            "me" => Some(unsafe { self.call(Native::PLAYER_PED_ID, Args::new()) }.entity()),
            "car" => match &self.car {
                Car::Live { entity, .. } => Some(*entity),
                _ => None,
            },
            "ghost" => match &self.ghost {
                Ghost::Live { entity, .. } => Some(*entity),
                _ => None,
            },
            // The vehicle this player is in.
            "mine" => {
                // SAFETY: as `tick`.
                let v = unsafe {
                    let me = self.call(Native::PLAYER_PED_ID, Args::new()).entity();
                    self.call(
                        Native::GET_VEHICLE_PED_IS_USING,
                        Args::new().entity(me).flag(false),
                    )
                    .entity()
                };
                (!v.is_none()).then_some(v)
            }
            _ => {
                if let Some(index) = word.strip_prefix('x').and_then(|n| n.parse::<usize>().ok()) {
                    return self.extras.get(index).map(|e| e.0);
                }
                let (a, b) = word.strip_prefix("e:")?.split_once(':')?;
                Some(EntityRef([hex(a)?, hex(b)?]))
            }
        }
    }

    /// # Safety
    /// As [`Game::tick`].
    unsafe fn describe(&self, entity: EntityRef) -> String {
        // SAFETY: as `tick`.
        unsafe {
            let pos = self
                .call(
                    Native::GET_ENTITY_COORDS,
                    Args::new().entity(entity).flag(false),
                )
                .vec3();
            let heading = self
                .call(Native::GET_ENTITY_HEADING, Args::new().entity(entity))
                .float();
            let exists = self
                .call(Native::DOES_ENTITY_EXIST, Args::new().entity(entity))
                .flag();
            let model = self
                .call(Native::GET_ENTITY_MODEL, Args::new().entity(entity))
                .u64();
            let health = self
                .call(Native::GET_ENTITY_HEALTH, Args::new().entity(entity))
                .int();
            format!(
                "e:{:x}:{:x} exists {exists} at ({:.2}, {:.2}, {:.2}) heading {heading:.3} model {model:#018x} health {health}",
                entity.0[0], entity.0[1], pos[0], pos[1], pos[2]
            )
        }
    }

    /// One line of the debug port.
    ///
    /// # Safety
    /// As [`Game::tick`]. `call` runs any native with whatever it is given:
    /// a wrong layout can crash the game. It is a development tool.
    unsafe fn command(&mut self, line: &str) -> Result<String, String> {
        let mut words = line.split_whitespace();
        let verb = words.next().unwrap_or_default();
        let rest: Vec<&str> = words.collect();
        // SAFETY (the whole body): as `tick`.
        unsafe {
            match verb {
                "help" => Ok("reload [PATH] [by NAME] (live) | build (what runs) | me | ghost | car (their vehicle; also an entity name) | vspawn HEX | extras | outfit | tasks (held tasks; in a call: t:0xHASH is a task type's token, hold keeps the task it returns) | types (the script program's type records to files) | peek 0xADDR [CELLS] | buf [FROM [COUNT]] | buf set AT VALUE... | buf clear (b:N in a call points at cell N) | calm [on|off] (no wanted level; on with the port) | zone (go to the debug zone) | zone set (it is where the player stands) | zone NAME (go to a named spot, the zone from now) | zone set NAME | zone list | cam NAME [dx dy dz [fov]] | cam NAME at x y z [fov] | cam off | puppet warp|task | where NAME | model HEX|off (the ghost's model) | spawn HEX [x y z] | \
                              delete NAME | hook SPEC... / unhook SPEC|* / hooks (SPEC: @RVA or a native; calls go to the log) | say NAME CONTEXT [VOICE] | speech [NAME] (what peds near it are saying) | voices [NAME] (the audio objects to coop/audio-objects.tsv; the ped's voice among them) | tp x y z | find TEXT | call NATIVE args... | names: me ghost x0.. e:HEX:HEX | \
                              args: int, 0xHEX, true/false, f:1.5, v:x,y,z, an entity name (2 cells), &name (pointer to its ref), \
                              out (pointer to 2 zeroed cells)"
                    .to_owned()),
                "me" => Ok(self.describe(self.named("me").ok_or("no player")?)),
                "menu" => crate::control::command_literal(&rest.join(" ")),
                "where" => {
                    let name = rest.first().ok_or("where NAME")?;
                    Ok(self.describe(self.named(name).ok_or("no such entity")?))
                }
                "ghost" => Ok(match &self.ghost {
                    Ghost::Off => "off".to_owned(),
                    Ghost::Absent { retry_ms } => format!("none (next try at {retry_ms} ms, {} failures)", self.spawn_failures),
                    Ghost::Pending { frames, model, .. } => format!("being created for {frames} frames, model {model:#018x}"),
                    Ghost::Live { entity, .. } => format!("live {}", self.describe(*entity)),
                }),
                "extras" => {
                    let mut text = format!("{} pending", self.extra_pending.len());
                    for (i, (entity, _)) in self.extras.iter().enumerate() {
                        text.push_str(&format!(" | x{i} {}", self.describe(*entity)));
                    }
                    Ok(text)
                }
                "model" => {
                    let word = rest.first().ok_or("model HEX|off")?;
                    self.model_override = if *word == "off" { None } else { Some(hex(word).ok_or("not hex")?) };
                    Ok(format!("the ghost's model is {:?} from its next update", self.model_override.map(|m| format!("{m:#018x}"))))
                }
                "traffic" => {
                    // traffic N [SPEED] | traffic off: N cars with drivers circling where the player
                    // stands (radius 20 + 8 m a car, every other one the other way), sent as crowd.
                    for t in std::mem::take(&mut self.traffic) {
                        for e in [t.driver, t.car].into_iter().flatten() {
                            self.delete(e);
                        }
                        if let Some((holder, _)) = t.waiting {
                            std::mem::forget(holder); // a running create task stays held
                        }
                    }
                    let first = rest.first().copied().ok_or("traffic N [SPEED] | traffic off")?;
                    if first == "off" {
                        return Ok("traffic off".into());
                    }
                    let n: usize = first.parse().map_err(|_| "traffic N [SPEED] | traffic off")?;
                    let speed: f32 = rest.get(1).and_then(|v| v.parse().ok()).unwrap_or(12.0);
                    let me = self.named("me").ok_or("no player")?;
                    let center = self.call(Native::GET_ENTITY_COORDS, Args::new().entity(me).flag(false)).vec3();
                    let now = self.net.now_ms();
                    for i in 0..n.min(12) {
                        self.traffic.push(TrafficCar {
                            center,
                            radius: 20.0 + 8.0 * i as f32,
                            dir: if i % 2 == 0 { 1.0 } else { -1.0 },
                            speed,
                            started_ms: now + 1_500 * i as u64,
                            car: None,
                            driver: None,
                            waiting: None,
                            now_speed: 0.0,
                            driven_ms: 0,
                            failed: false,
                        });
                    }
                    Ok(format!("{} traffic cars around ({:.1}, {:.1}) at {speed} m/s", self.traffic.len(), center[0], center[1]))
                }
                "vspawn" => {
                    // vspawn HEX: a vehicle of that model 4 m from the player; it becomes the next xN.
                    let model = hex(rest.first().ok_or("vspawn HEX")?).ok_or("not hex")?;
                    let me = self.named("me").ok_or("no player")?;
                    let mut pos = self.call(Native::GET_ENTITY_COORDS, Args::new().entity(me).flag(false)).vec3();
                    pos[0] += 4.0;
                    let holder = self.vehicle_begin(model, pos, 0.0)?;
                    self.extra_pending.push((holder, 0, model));
                    Ok(format!("asked for a vehicle of {model:#018x} at ({:.2}, {:.2}, {:.2}); it will be x{}", pos[0], pos[1], pos[2], self.extras.len()))
                }
                "world" => {
                    // world | world type HASH | world state PREV NEXT BLEND | world clear | world freeze on|off
                    let show = |game: &Self| {
                        game.read_world().map_or("unreadable".to_owned(), |w| {
                            format!("{:02}:{:02}:{:02} weather {:#010x} > {:#010x} at {:.3}", w.hour, w.minute, w.second, w.weather_prev, w.weather_next, w.blend)
                        })
                    };
                    let word = |i: usize| rest.get(i).and_then(|h| hex(h)).ok_or("a hex weather hash");
                    match rest.first().copied() {
                        None => {}
                        Some("type") => {
                            let args = Args::new().cell(word(1)?).flag(true).flag(false).flag(true).float(0.0).flag(false).flag(false);
                            self.call(Native::SET_WEATHER_TYPE, args);
                        }
                        Some("type2") => {
                            // The flags as named elsewhere: persist, override, now.
                            let flags: Vec<bool> = rest[2..].iter().map(|f| *f == "1").collect();
                            let f = |i: usize| flags.get(i).copied().unwrap_or(false);
                            let args = Args::new().cell(word(1)?).flag(f(0)).flag(f(1)).flag(f(2)).float(0.0).flag(f(3)).flag(f(4));
                            self.call(Native::SET_WEATHER_TYPE, args);
                        }
                        Some("state") => {
                            let blend = rest.get(3).and_then(|b| b.parse::<f32>().ok()).ok_or("a blend 0..1")?;
                            self.call(Native::SET_CURR_WEATHER_STATE, Args::new().cell(word(1)?).cell(word(2)?).float(blend).flag(false));
                        }
                        Some("clear") => {
                            self.call(Native::CLEAR_WEATHER_TYPE_PERSIST, Args::new());
                        }
                        Some(other) => return Err(format!("world: not {other}")),
                    }
                    Ok(show(self))
                }
                "mods" => {
                    // mods NAME | mods NAME add|remove HEX | mods NAME copy FROM | mods NAME dirt [LEVEL]
                    let name = rest.first().ok_or("mods NAME [add|remove HEX | copy FROM | dirt [LEVEL]]")?;
                    let vehicle = self.named(name).ok_or("no such entity")?;
                    match rest.get(1).copied() {
                        None => {
                            let items = self.mod_items(vehicle).ok_or("the game listed none")?;
                            Ok(format!("{} items: {}", items.len(), items.iter().map(|i| format!("{i:08x}")).collect::<Vec<_>>().join(" ")))
                        }
                        Some(op @ ("add" | "remove")) => {
                            let item = rest.get(2).and_then(|h| hex(h)).ok_or("a hex item")? as u32;
                            let native = if op == "add" { Native::ADD_MOD_ITEM_TO_VEHICLE } else { Native::REMOVE_MOD_ITEM_FROM_VEHICLE };
                            let args = Args::new().entity(vehicle).int(item as i32);
                            self.call(native, if op == "add" { args.flag(false) } else { args });
                            Ok(format!("{op} {item:08x}: now {} items", self.mod_items(vehicle).map_or(0, |i| i.len())))
                        }
                        Some("copy") => {
                            let from = self.named(rest.get(2).ok_or("copy FROM")?).ok_or("no such entity to copy from")?;
                            let items = self.mod_items(from).ok_or("the game listed none on the source")?;
                            for &item in &items {
                                self.call(Native::ADD_MOD_ITEM_TO_VEHICLE, Args::new().entity(vehicle).int(item as i32).flag(false));
                            }
                            let now = self.mod_items(vehicle).unwrap_or_default();
                            let missing = items.iter().filter(|i| !now.contains(i)).count();
                            Ok(format!("added {} items; it has {} now, {missing} of the source's missing", items.len(), now.len()))
                        }
                        Some("dirt") => {
                            if let Some(level) = rest.get(2).and_then(|l| l.parse::<f32>().ok()) {
                                self.call(Native::SET_VEHICLE_DIRT_LEVEL, Args::new().entity(vehicle).float(level));
                            }
                            Ok(format!("dirt {:.3}", self.call(Native::GET_VEHICLE_DIRT_LEVEL, Args::new().entity(vehicle)).float()))
                        }
                        Some(other) => Err(format!("mods: not {other}")),
                    }
                }
                "car" => Ok(match &self.car {
                    Car::Absent { retry_ms } => format!("no vehicle (next try not before {retry_ms} ms), own {:x?}", self.own_car),
                    Car::Pending { frames, model, .. } => format!("vehicle of {model:#018x} being created for {frames} frames"),
                    Car::Live { entity, .. } => {
                        let (mean, worst, frames) = self.car_ctl.errors.take();
                        let steer = self.call(Native::GET_VEHICLE_STEERING_ANGLE, Args::new().entity(*entity)).float();
                        format!(
                            "live {} | off by {mean:.2} m mean {worst:.2} m worst over {frames} frames, placed outright {} | driving tasks {} | steering {steer:.3} | seated {:x?} | made {} | own {:x?}",
                            self.describe(*entity),
                            self.car_ctl.snaps,
                            self.car_ctl.tasks,
                            self.seated,
                            self.cars,
                            self.own_car
                        )
                    }
                }),
                "spawn" => {
                    let model = hex(rest.first().ok_or("spawn HEX [x y z]")?).ok_or("not hex")?;
                    let me = self.named("me").ok_or("no player")?;
                    let mut pos = self.call(Native::GET_ENTITY_COORDS, Args::new().entity(me).flag(false)).vec3();
                    if rest.len() >= 4 {
                        for i in 0..3 {
                            pos[i] = rest[1 + i].parse().map_err(|_| "not a number")?;
                        }
                    } else {
                        pos[0] += 2.0;
                    }
                    let holder = self.spawn_begin(model, pos, 0.0)?;
                    self.extra_pending.push((holder, 0, model));
                    Ok(format!("asked for a ped of {model:#018x} at ({:.2}, {:.2}, {:.2}); it will be x{}", pos[0], pos[1], pos[2], self.extras.len()))
                }
                "cam" => {
                    if rest.first() == Some(&"off") && self.cam.is_some() {
                        self.release_cam();
                        return Ok("the game's own camera".to_owned());
                    }
                    if rest.first() == Some(&"off") {
                        self.cam_follow = None;
                        self.cam_on = false;
                        self.by_name("RENDER_SCRIPT_CAMS", Args::new().flag(false).flag(false).int(0).flag(true).flag(false).int(0))?;
                        return Ok("the game's own camera".to_owned());
                    }
                    // cam NAME [dx dy dz [fov]] follows the entity from that offset;
                    // cam NAME at x y z [fov] watches it from a fixed place.
                    let entity = self.named(rest.first().ok_or("cam NAME [dx dy dz [fov]] | cam NAME at x y z [fov] | cam off")?).ok_or("no such entity")?;
                    let fixed = rest.get(1) == Some(&"at");
                    let numbers: Vec<f32> = rest[if fixed { 2 } else { 1 }..].iter().filter_map(|n| n.parse().ok()).collect();
                    let place = if numbers.len() >= 3 { [numbers[0], numbers[1], numbers[2]] } else { [0.0, -5.0, 1.5] };
                    let fov = numbers.get(3).copied().unwrap_or(45.0);
                    let cam = match self.cam {
                        Some(cam) => cam,
                        None => {
                            // JOAAT of DEFAULT_SCRIPTED_CAMERA.
                            let cam = self.by_name("CREATE_CAMERA", Args::new().cell(0x0192_86A9).flag(true))?.u64();
                            self.cam = Some(cam);
                            cam
                        }
                    };
                    let at = self.call(Native::GET_ENTITY_COORDS, Args::new().entity(entity).flag(false)).vec3();
                    let from = if fixed { place } else { [at[0] + place[0], at[1] + place[1], at[2] + place[2]] };
                    self.cam_follow = (!fixed).then_some((entity, place));
                    self.cam_on = true;
                    self.by_name("SET_CAM_COORD", Args::new().cell(cam).vec3(from).flag(false))?;
                    self.by_name("POINT_CAM_AT_ENTITY", Args::new().cell(cam).entity(entity).vec3([0.0; 3]).flag(true))?;
                    self.by_name("SET_CAM_FOV", Args::new().cell(cam).float(fov))?;
                    self.by_name("SET_CAM_ACTIVE", Args::new().cell(cam).flag(true))?;
                    self.by_name("RENDER_SCRIPT_CAMS", Args::new().flag(true).flag(false).int(0).flag(true).flag(false).int(0))?;
                    Ok(format!("camera {cam:#x} at ({:.1}, {:.1}, {:.1}) looks at the entity, fov {fov}", from[0], from[1], from[2]))
                }
                "puppet" => {
                    self.config.puppet = match rest.first().copied() {
                        Some("warp") => crate::config::Puppet::Warp,
                        Some("task") => crate::config::Puppet::Task,
                        _ => return Err("puppet warp|task".into()),
                    };
                    Ok(format!("the ghost is moved by {:?}", self.config.puppet))
                }
                "delete" => {
                    let entity = self.named(rest.first().ok_or("delete NAME")?).ok_or("no such entity")?;
                    self.delete(entity);
                    // DELETE_PED leaves a vehicle be.
                    if self.call(Native::DOES_ENTITY_EXIST, Args::new().entity(entity)).flag() {
                        self.delete_vehicle(entity);
                    }
                    Ok("deleted".to_owned())
                }
                "tasks" => {
                    // Each held task: its status byte (5 is done), error cell and three
                    // result cells; a finished one is let go.
                    let block = title_tls_block().ok_or("no title TLS block on this thread")?;
                    let heap = peek_u64(block + 0x1470).filter(|&h| h != 0).ok_or("no script heap on this thread")? as usize;
                    let slots = peek_u64(heap + 0x1610).ok_or("script heap unreadable")? as usize;
                    let stride = peek_u32(heap + 0x161C).ok_or("script heap unreadable")? as usize;
                    let mut lines = Vec::new();
                    let held = std::mem::take(&mut self.held);
                    for (mut holder, name) in held {
                        let handle = holder[0] as u32;
                        let slot = peek_u64(slots + ((handle >> 4) & 0xFF_FFFF) as usize * stride).unwrap_or(0);
                        let task = (slot & 0x00FF_FFFF_FFFF_FFFF) as usize;
                        let mut bytes = [0u8; 0x40];
                        if task == 0 || !peek_bytes(task, &mut bytes) {
                            lines.push(format!("{name}: unreadable"));
                            self.held.push((holder, name));
                            continue;
                        }
                        let cell = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or_default());
                        let status = bytes[0x12];
                        lines.push(format!("{name}: status {status} error {:#x} result {:#x} {:#x} {:#x}", cell(0x20), cell(0x28), cell(0x30), cell(0x38)));
                        if status == 5 {
                            let unpin: unsafe extern "C" fn(*mut u64) = std::mem::transmute(self.unpin);
                            unpin(holder.as_mut_ptr());
                        } else {
                            self.held.push((holder, name));
                        }
                    }
                    Ok(if lines.is_empty() { "no held tasks".to_owned() } else { lines.join("; ") })
                }
                "types" => {
                    // The calling script program's type records, raw, for reading offline:
                    // types-N.bin per range and types.txt (range, module, first token, end).
                    let program = self.current_program()?;
                    let folder = crate::dir().ok_or("no folder for it")?;
                    let count = peek_u32(program + 0x144).ok_or("program type table unreadable")?;
                    let ranges = peek_u64(program + 0x148).ok_or("program type table unreadable")? as usize;
                    let mut index = format!("program {program:#x}\n");
                    for i in 0..count.min(64) as usize {
                        let mut entry = [0u8; 24];
                        if !peek_bytes(ranges + i * 24, &mut entry) {
                            continue;
                        }
                        let module = u64::from_le_bytes(entry[0..8].try_into().unwrap_or_default()) as usize;
                        let first = u32::from_le_bytes(entry[16..20].try_into().unwrap_or_default());
                        let end = u32::from_le_bytes(entry[20..24].try_into().unwrap_or_default());
                        let Some(types) = peek_u64(module + 0x30).map(|v| v as usize) else { continue };
                        if end < first || end - first > 1_000_000 {
                            continue;
                        }
                        let mut bytes = vec![0u8; (end - first) as usize * 136];
                        for (k, chunk) in bytes.chunks_mut(136 * 256).enumerate() {
                            let _ = peek_bytes(types + k * 136 * 256, chunk);
                        }
                        std::fs::write(folder.join(format!("types-{i}.bin")), &bytes).map_err(|e| e.to_string())?;
                        index += &format!("{i} module {module:#x} types {types:#x} first {first} end {end}\n");
                    }
                    std::fs::write(folder.join("types.txt"), &index).map_err(|e| e.to_string())?;
                    Ok(index.replace('\n', "; "))
                }
                "voices" => {
                    // voices [NAME]: the audio metadata objects (manager 0: chunks at +0x58,
                    // u16 count +0x60, 0xF8 each; chunk +0x10 data, +0x38 groups, +0x40 group
                    // table, +0xF1 == 1 hashed; a group is 16 control bytes then 16 entries of
                    // 16: hash u32, value u64 at +4; read from 0x4E7E150/0x4E7E420) to
                    // coop/audio-objects.tsv: hash, chunk, value, the byte at data+(value as u32).
                    // With NAME: also which of them the ped's voice object (GET_AMBIENT_VOICE_NAME_HASH)
                    // points at, in its first 0x100 bytes.
                    let (objects, rows, kinds, count) = self.audio_objects()?;
                    let path = crate::dir().ok_or("no folder")?.join("audio-objects.tsv");
                    std::fs::write(&path, rows).map_err(|e| e.to_string())?;
                    let mut kinds: Vec<_> = kinds.into_iter().collect();
                    kinds.sort();
                    let mut out = format!("{} objects in {count} chunks to {}; types {kinds:x?}", objects.len(), path.display());
                    // voices NAME...: each ped's voice, read as the game sets it (0x4C04000):
                    // CPed (0x526E340 on the entity ref), its component 8 (0xA60AF0, speech),
                    // that component's virtual +0x48 (the voice slot), the slot's +0x20 (the
                    // voice object, one of the table's).
                    for name in &rest {
                        let ped = self.named(name).ok_or("no such ped")?;
                        let (cped, comp, slot, voice) = self.voice_object(ped);
                        let hash = objects.get(&voice).map_or("not in the table".to_owned(), |h| format!("{h:#010x}"));
                        out += &format!(" | {name}: ped {cped:#x} speech {comp:#x} slot {slot:#x} voice {voice:#x} = {hash}");
                    }
                    Ok(out)
                }
                "hook" => {
                    // hook SPEC...: @RVA (any function of the title) or a native's name; logs each call.
                    let all = all_natives();
                    let out: Vec<String> = rest.iter().map(|spec| crate::trace::add(spec, &all).unwrap_or_else(|e| format!("{spec}: {e}"))).collect();
                    Ok(out.join(" | "))
                }
                "unhook" => {
                    // unhook SPEC... (or *)
                    let all = all_natives();
                    let out: Vec<String> = rest.iter().map(|spec| crate::trace::remove(spec, &all).unwrap_or_else(|e| format!("{spec}: {e}"))).collect();
                    Ok(out.join(" | "))
                }
                "hooks" => Ok(crate::trace::list()),
                "say" => {
                    // say NAME CONTEXT [VOICE]: the line through co-op's own path (say), as a copy says it.
                    let ped = self.named(rest.first().copied().ok_or("say NAME CONTEXT [VOICE]")?).ok_or("no such ped")?;
                    let num = |t: Option<&&str>| t.and_then(|t| u32::from_str_radix(t.trim_start_matches("0x"), 16).ok());
                    let context = num(rest.get(1)).ok_or("say NAME CONTEXT [VOICE]")?;
                    let voice = num(rest.get(2)).unwrap_or(0);
                    let said = self.say(ped, context, voice, 0);
                    let mine = self.voice_hash(ped);
                    Ok(format!("said {said}; voice now {mine:#x}"))
                }
                "speech" => {
                    // speech [NAME]: what the peds within speech::RADIUS_M of that ped (default
                    // the player) are saying: e:NAME, distance, playing context, last played, voice.
                    let ped = self.named(rest.first().copied().unwrap_or("me")).ok_or("no such ped")?;
                    let from = self.call(Native::GET_ENTITY_COORDS, Args::new().entity(ped).flag(false)).vec3();
                    let mut lines = Vec::new();
                    for p in std::iter::once(ped).chain(self.nearby(ped, false)) {
                        let d = puppet::distance(from, self.call(Native::GET_ENTITY_COORDS, Args::new().entity(p).flag(false)).vec3());
                        if d > crate::speech::RADIUS_M {
                            continue;
                        }
                        let read = |n| self.call(n, Args::new().entity(p)).u64() as u32;
                        lines.push(format!(
                            "e:{:x}:{:x} {d:.0} m playing {:#x} last {:#x} voice {:#x}",
                            p.0[0],
                            p.0[1],
                            read(Native::_GET_PLAYING_SPEECH_CONTEXT),
                            read(Native::_GET_LAST_PLAYED_SPEECH_FOR_PED),
                            read(Native::GET_AMBIENT_VOICE_NAME_HASH)
                        ));
                    }
                    Ok(lines.join(" | "))
                }
                "near" => {
                    // near [NAME]: what the game lists near that ped (default the player):
                    // counts, distances from it (min, median, max) and how long the scan took.
                    let ped = self.named(rest.first().copied().unwrap_or("me")).ok_or("no such ped")?;
                    let from = self.call(Native::GET_ENTITY_COORDS, Args::new().entity(ped).flag(false)).vec3();
                    let mut lines = Vec::new();
                    for vehicles in [true, false] {
                        let started = Instant::now();
                        let list = self.nearby(ped, vehicles);
                        let us = started.elapsed().as_secs_f64() * 1e6;
                        let mut far: Vec<f32> = list
                            .iter()
                            .map(|&e| puppet::distance(from, self.call(Native::GET_ENTITY_COORDS, Args::new().entity(e).flag(false)).vec3()))
                            .collect();
                        far.sort_by(f32::total_cmp);
                        let at = |i: usize| far.get(i).copied().unwrap_or(0.0);
                        lines.push(format!(
                            "{}: {} in {us:.0} us, {:.0}/{:.0}/{:.0} m",
                            if vehicles { "vehicles" } else { "peds" },
                            list.len(),
                            at(0),
                            at(far.len() / 2),
                            far.last().copied().unwrap_or(0.0)
                        ));
                    }
                    Ok(lines.join(" | "))
                }
                "bench" => {
                    // bench N: microseconds per call of what one traffic copy costs a frame,
                    // each called N times on the other player's car and ped.
                    let n: u32 = rest.first().and_then(|n| n.parse().ok()).filter(|&n| (1..=1000).contains(&n)).ok_or("bench N (1..1000)")?;
                    let car = self.named("car").ok_or("no car of the other player")?;
                    let ped = self.named("ghost").ok_or("no ghost")?;
                    let me = self.named("me").ok_or("no player")?;
                    let at = self.call(Native::GET_ENTITY_COORDS, Args::new().entity(car).flag(false)).vec3();
                    let vel = self.call(Native::GET_ENTITY_SPEED_VECTOR, Args::new().entity(car).flag(false)).vec3();
                    let mut lines = Vec::new();
                    let mut time = |name: &str, f: &mut dyn FnMut()| {
                        let started = Instant::now();
                        for _ in 0..n {
                            f();
                        }
                        lines.push(format!("{name} {:.2}", started.elapsed().as_secs_f64() * 1e6 / f64::from(n)));
                    };
                    time("coords", &mut || {
                        self.call(Native::GET_ENTITY_COORDS, Args::new().entity(car).flag(false));
                    });
                    time("speed", &mut || {
                        self.call(Native::GET_ENTITY_SPEED_VECTOR, Args::new().entity(car).flag(false));
                    });
                    time("heading", &mut || {
                        self.call(Native::GET_ENTITY_HEADING, Args::new().entity(car));
                    });
                    time("set_velocity", &mut || {
                        self.call(Native::SET_ENTITY_VELOCITY, Args::new().entity(car).vec3(vel));
                    });
                    time("drive_task", &mut || {
                        let args = Args::new().entity(ped).entity(car).vec3(at).float(0.0).float(2.0).cell(0).flag(false);
                        self.call(Native::TASK_VEHICLE_DRIVE_STRAIGHT_TO_POINT, args);
                    });
                    time("exists", &mut || {
                        self.call(Native::DOES_ENTITY_EXIST, Args::new().entity(car));
                    });
                    time("model", &mut || {
                        self.call(Native::GET_ENTITY_MODEL, Args::new().entity(car));
                    });
                    time("near_vehicles", &mut || {
                        self.nearby(me, true);
                    });
                    time("near_peds", &mut || {
                        self.nearby(me, false);
                    });
                    Ok(format!("us per call over {n}: {}", lines.join(", ")))
                }
                "peek" => {
                    // peek ADDR [CELLS]: memory as 8-byte cells, read safely.
                    let at = hex(rest.first().ok_or("peek 0xADDR [CELLS]")?).ok_or("not hex")? as usize;
                    let count: usize = rest.get(1).and_then(|n| n.parse().ok()).unwrap_or(8).min(64);
                    let cells: Vec<String> = (0..count).map(|i| peek_u64(at + i * 8).map_or("?".to_owned(), |v| format!("{v:x}"))).collect();
                    Ok(cells.join(" "))
                }
                "buf" => {
                    // buf [FROM [COUNT]] shows cells; buf set AT VALUE... fills them; buf clear.
                    match rest.first().copied() {
                        Some("clear") => {
                            self.buf.fill(0);
                            Ok("cleared".to_owned())
                        }
                        Some("set") => {
                            let at: usize = rest.get(1).and_then(|n| n.parse().ok()).ok_or("buf set AT VALUE...")?;
                            for (i, word) in rest[2..].iter().enumerate() {
                                let value = if let Some(v) = word.strip_prefix("f:") {
                                    u64::from(v.parse::<f32>().map_err(|_| "f:NUMBER")?.to_bits())
                                } else if word.starts_with("0x") {
                                    hex(word).ok_or("not hex")?
                                } else {
                                    word.parse::<i64>().map_err(|_| "a number")? as u64
                                };
                                *self.buf.get_mut(at + i).ok_or("past the end (256 cells)")? = value;
                            }
                            Ok(format!("{} cells set from {at}", rest.len().saturating_sub(2)))
                        }
                        _ => {
                            let from: usize = rest.first().and_then(|n| n.parse().ok()).unwrap_or(0);
                            let count: usize = rest.get(1).and_then(|n| n.parse().ok()).unwrap_or(32);
                            let cells = self.buf.get(from..(from + count).min(256)).ok_or("buf [FROM [COUNT]]")?;
                            Ok(format!("from {from}: {cells:x?}"))
                        }
                    }
                }
                "outfit" => {
                    // What the player wears as it is sent, and how the copy's dressing stands.
                    let own = self.net.shared().outfit_out;
                    let theirs = self.net.shared().outfit_in;
                    let items = |o: Option<Outfit>| o.map_or("none".to_owned(), |o| format!("{} items {:x?}", o.count, o.items()));
                    Ok(format!(
                        "own: {} | theirs: {} | the copy wears theirs: {} | dressing: {}",
                        items(own),
                        theirs.map_or("none".to_owned(), |o| format!("{} items", o.count)),
                        theirs.is_some() && self.outfit_worn.map(|(_, o)| o) == theirs,
                        self.dress.as_ref().map_or("no".to_owned(), |d| format!("{} for {} frames", if d.adding { "putting on" } else { "loading" }, d.frames))
                    ))
                }
                "crowd" => Ok(format!(
                    "{} | sent {} (numbered {}) | heard {}, copies {} ({} live, {} being made), made {}, failed {}, vanished {}, removed of ours {}, orphans {} | us: clearing {:.0}, copies {:.0}, worst tick with a copy made {:.0}, without {:.0} | last clear (listed/ours/player's, removed in all): vehicles {:?}, peds {:?}",
                    if self.crowd_sharing { "shared" } else { "not shared" },
                    self.crowd_sent,
                    self.crowd_ids.len(),
                    self.heards.by_id.len(),
                    self.copies.len(),
                    self.copies.values().filter(|c| matches!(c.body, Made::Live(_))).count(),
                    self.copies.values().filter(|c| c.pending()).count(),
                    self.crowd_made,
                    self.crowd_failed,
                    self.crowd_vanished,
                    self.crowd_cleared,
                    self.crowd_orphans.len(),
                    self.crowd_us[0],
                    self.crowd_us[1],
                    self.crowd_worst_us[0],
                    self.crowd_worst_us[1],
                    self.crowd_clear_last[0],
                    self.crowd_clear_last[1],
                )),
                // copies: each live crowd copy's id and where it is (for coop-peer --traffic).
                "copies" => {
                    let mut out = Vec::new();
                    for (id, copy) in &self.copies {
                        if let Made::Live(e) = copy.body {
                            let p = self.call(Native::GET_ENTITY_COORDS, Args::new().entity(e).flag(false)).vec3();
                            let h = self.call(Native::GET_ENTITY_HEADING, Args::new().entity(e)).float();
                            out.push(format!("{id} {:.2} {:.2} {:.2} {h:.3}", p[0], p[1], p[2]));
                        }
                    }
                    Ok(out.join(";"))
                }
                "quiet" => {
                    // quiet [on|off]: spawn no crowd here (every density 0 each frame).
                    match rest.first().copied() {
                        Some("on") => self.quiet = true,
                        Some("off") => {
                            self.quiet = false;
                            self.crowd_back();
                        }
                        _ => {}
                    }
                    Ok(format!("quiet {}", if self.quiet { "on" } else { "off" }))
                }
                "clear" => {
                    // clear peds|cars [MAX]: removes up to MAX (default 1) of the crowd the
                    // game lists near the player, nearest first, never a player, its car or ours.
                    let vehicles = match rest.first().copied() {
                        Some("peds") => false,
                        Some("cars") => true,
                        _ => return Err("clear peds|cars [MAX]".into()),
                    };
                    let max: usize = rest.get(1).and_then(|n| n.parse().ok()).unwrap_or(1);
                    let me = self.named("me").ok_or("no player")?;
                    let own = self.call(Native::GET_VEHICLE_PED_IS_USING, Args::new().entity(me)).entity();
                    let ours: Vec<EntityRef> = ["car", "ghost"].iter().filter_map(|w| self.named(w)).chain(self.extras.iter().map(|e| e.0)).collect();
                    let mut done = Vec::new();
                    for e in self.nearby(me, vehicles) {
                        if done.len() >= max {
                            break;
                        }
                        if e == own || ours.contains(&e) || (!vehicles && self.call(Native::IS_PED_A_PLAYER, Args::new().entity(e)).flag()) {
                            continue;
                        }
                        let kind = self.call(Native::GET_ENTITY_POPULATION_TYPE, Args::new().entity(e)).int();
                        let started = Instant::now();
                        self.remove_ambient(e, vehicles);
                        let gone = !self.call(Native::DOES_ENTITY_EXIST, Args::new().entity(e)).flag();
                        done.push(format!("pop {kind} {} in {:.0} us", if gone { "gone" } else { "STAYED" }, started.elapsed().as_secs_f64() * 1e6));
                    }
                    Ok(format!("{} removed: {}", done.len(), done.join(", ")))
                }
                // reload [PATH] [by NAME]: co-op tidies the world, then the program loads it
                // again (JAXE_COOP_LIVE=on) from the DLL at PATH (else the usual one beside
                // jaxe.exe); hosting or joined as now. NAME is who asked (shown by `build`).
                "reload" => {
                    if !crate::host::live() {
                        return Err("co-op is built in: start the game with JAXE_COOP_LIVE=on to reload it".into());
                    }
                    let (path, by) = match rest.as_slice() {
                        ["by", by, ..] => ("", *by),
                        [path, "by", by, ..] => (*path, *by),
                        [path] => (*path, ""),
                        [] => ("", ""),
                        _ => return Err("reload [PATH] [by NAME]".into()),
                    };
                    if !path.is_empty() && !std::path::Path::new(path).is_file() {
                        return Err(format!("no DLL at {path}"));
                    }
                    *switch::RELOAD_FROM.lock().unwrap_or_else(|e| e.into_inner()) = (path.to_owned(), by.to_owned());
                    switch::RELOAD_ASKED.store(true, Ordering::Release);
                    let from = if path.is_empty() { "its DLL" } else { path };
                    Ok(format!("reload: co-op tidies the world, then loads again from {from}"))
                }
                // build: what runs now (built in, or which DLL, its hash, when built and loaded, by whom).
                "build" => Ok(crate::host::loaded()),
                // hd [on|off]: crowd vehicle copies' high detail asked for early and held near.
                "hd" => {
                    match rest.first().copied() {
                        Some("on") => self.crowd_hd = true,
                        Some("off") => self.crowd_hd = false,
                        None => {}
                        Some(_) => return Err("hd [on|off]".into()),
                    }
                    let forced = self.copies.values().filter(|c| c.hd_forced).count();
                    Ok(format!("hd {} | copies held at high detail: {forced}", if self.crowd_hd { "on" } else { "off" }))
                }
                "calm" => {
                    let me = self.named("me").ok_or("no player")?;
                    match rest.first().copied() {
                        Some("on") => self.calm = true,
                        Some("off") => {
                            self.calm = false;
                            self.by_name("_SET_DISABLE_PLAYER_WANTED_LEVEL", Args::new().entity(me).flag(false))?;
                            self.by_name("SET_POLICE_IGNORE_PLAYER", Args::new().entity(me).flag(false))?;
                            self.by_name("SET_MAX_WANTED_LEVEL", Args::new().int(5))?;
                        }
                        None => {}
                        Some(_) => return Err("calm [on|off]".into()),
                    }
                    let level = self.by_name("GET_PLAYER_WANTED_LEVEL", Args::new().entity(me))?.u64() as u32;
                    Ok(format!("calm {}, wanted level {level}", if self.calm { "on: the police leave the player be" } else { "off" }))
                }
                "zone" => {
                    let me = self.named("me").ok_or("no player")?;
                    // Named spots: `debug-spot.txt.NAME` beside the current one. `zone NAME` goes
                    // there and makes it the current spot (kept for the next start too);
                    // `zone set NAME` keeps where the player stands under that name; `zone list`.
                    let folder = crate::dir().ok_or("no folder for it")?;
                    let named_path = |name: &str| folder.join(format!("debug-spot.txt.{name}"));
                    match rest.first().copied() {
                        Some("list") => {
                            let mut names: Vec<String> = std::fs::read_dir(&folder)
                                .map_err(|e| e.to_string())?
                                .flatten()
                                .filter_map(|e| e.file_name().to_str()?.strip_prefix("debug-spot.txt.").map(str::to_owned))
                                .collect();
                            names.sort();
                            return Ok(names.join(" "));
                        }
                        Some("set") if rest.len() >= 2 => {
                            let pos = self.call(Native::GET_ENTITY_COORDS, Args::new().entity(me).flag(false)).vec3();
                            let path = named_path(rest[1]);
                            std::fs::write(&path, format!("{} {} {}
", pos[0], pos[1], pos[2])).map_err(|e| format!("{}: {e}", path.display()))?;
                            return Ok(format!("spot {} is ({:.2}, {:.2}, {:.2})", rest[1], pos[0], pos[1], pos[2]));
                        }
                        Some(name) if name != "set" => {
                            let text = std::fs::read_to_string(named_path(name)).map_err(|_| format!("no spot {name} (zone list)"))?;
                            let v: Vec<f32> = text.split_whitespace().filter_map(|w| w.parse().ok()).collect();
                            let spot: [f32; 3] = v.get(..3).and_then(|v| v.try_into().ok()).ok_or("not x y z")?;
                            std::fs::write(folder.join("debug-spot.txt"), &text).map_err(|e| e.to_string())?;
                            self.spot = Some(spot);
                            let args = Args::new().entity(me).vec3(spot).flag(false).flag(false).flag(false).float(-1.0);
                            self.call(Native::SET_ENTITY_COORDS_NO_OFFSET, args);
                            return Ok(self.describe(me));
                        }
                        _ => {}
                    }
                    if rest.first() == Some(&"set") {
                        let pos = self.call(Native::GET_ENTITY_COORDS, Args::new().entity(me).flag(false)).vec3();
                        let path = folder.join("debug-spot.txt");
                        std::fs::write(&path, format!("{} {} {}\n", pos[0], pos[1], pos[2])).map_err(|e| format!("{}: {e}", path.display()))?;
                        self.spot = Some(pos);
                        return Ok(format!("the debug zone is ({:.2}, {:.2}, {:.2}), kept in {}", pos[0], pos[1], pos[2], path.display()));
                    }
                    let spot = self.spot.ok_or("no debug zone yet: stand there and send `zone set`")?;
                    let args = Args::new().entity(me).vec3(spot).flag(false).flag(false).flag(false).float(-1.0);
                    self.call(Native::SET_ENTITY_COORDS_NO_OFFSET, args);
                    Ok(self.describe(me))
                }
                "tp" => {
                    if rest.len() < 3 {
                        return Err("tp x y z".into());
                    }
                    let mut pos = [0f32; 3];
                    for i in 0..3 {
                        pos[i] = rest[i].parse().map_err(|_| "not a number")?;
                    }
                    let me = self.named("me").ok_or("no player")?;
                    let args = Args::new().entity(me).vec3(pos).flag(false).flag(false).flag(false).float(-1.0);
                    self.call(Native::SET_ENTITY_COORDS_NO_OFFSET, args);
                    Ok(self.describe(me))
                }
                "find" => {
                    let text = rest.first().ok_or("find TEXT")?.to_ascii_uppercase();
                    let mut found: Vec<String> =
                        self.all.iter().filter(|(name, _)| name.contains(&text)).map(|(name, n)| format!("{name}({})->{}", n.2, n.3)).collect();
                    found.sort();
                    let more = found.len().saturating_sub(60);
                    found.truncate(60);
                    Ok(format!("{}{}", found.join(" "), if more != 0 { format!(" ... and {more} more") } else { String::new() }))
                }
                "call" => {
                    // Unnamed natives are `_0x` and the id: the x stays small.
                    let name = rest.first().ok_or("call NATIVE args...")?.to_ascii_uppercase().replacen("_0X", "_0x", 1);
                    let (id, rva, params, _) = self.all.get(&name).cloned().ok_or("no such native (find TEXT lists them)")?;
                    // The handler at that address must carry the id the table gives it.
                    // SAFETY: the title's mapped code.
                    let text = std::slice::from_raw_parts((self.base + self.text.0 as usize) as *const u8, self.text.1 as usize);
                    if native_id_at(Code { rva: self.text.0, bytes: text }, rva, None) != Some(id) {
                        return Err(format!("{name}: the code at {rva:#x} is not the handler of {id:#x}"));
                    }
                    let mut scratch = Box::new([0u64; 16]);
                    let mut used = 0usize;
                    let mut args = Args::new();
                    let mut cells = 0usize;
                    let mut dump = None;
                    let mut hold = false;
                    for word in &rest[1..] {
                        // hold (not an argument): the call returns a task; it is held, as
                        // the game's scripts hold theirs, and `tasks` shows how it goes.
                        if *word == "hold" {
                            hold = true;
                            continue;
                        }
                        // dump:N (not an argument): after the call, the memory the address
                        // in buf cell N points at, from 4 cells before it (same tick: the
                        // script heap takes arrays back at the next wait).
                        if let Some(n) = word.strip_prefix("dump:") {
                            dump = Some(n.parse::<usize>().ok().filter(|&n| n < 256).ok_or("dump:0..255")?);
                            continue;
                        }
                        let before = args.cells().len();
                        args = if let Some(v) = word.strip_prefix("f:") {
                            args.float(v.parse().map_err(|_| "f:NUMBER")?)
                        } else if let Some(v) = word.strip_prefix("v:") {
                            let mut pos = [0f32; 3];
                            let mut parts = v.split(',');
                            for p in &mut pos {
                                *p = parts.next().and_then(|n| n.parse().ok()).ok_or("v:x,y,z")?;
                            }
                            args.vec3(pos)
                        } else if let Some(h) = word.strip_prefix("t:") {
                            let wanted = hex(h).ok_or("t:0xHASH")?;
                            let program = self.current_program()?;
                            args.cell(u64::from(self.token_for(program, wanted)?))
                        } else if let Some(n) = word.strip_prefix("b:") {
                            let n: usize = n.parse().ok().filter(|&n| n < 256).ok_or("b:0..255")?;
                            args.cell(self.buf.as_mut_ptr().add(n) as u64)
                        } else if *word == "out" {
                            used += 2;
                            args.cell(scratch.as_mut_ptr().add(used - 2) as u64)
                        } else if let Some(name) = word.strip_prefix('&') {
                            let entity = self.named(name).ok_or("no such entity")?;
                            scratch[used] = entity.0[0];
                            scratch[used + 1] = entity.0[1];
                            used += 2;
                            args.cell(scratch.as_mut_ptr().add(used - 2) as u64)
                        } else if *word == "true" || *word == "false" {
                            args.flag(*word == "true")
                        } else if word.starts_with("0x") {
                            args.cell(hex(word).ok_or("not hex")?)
                        } else if let Ok(n) = word.parse::<i32>() {
                            args.int(n)
                        } else {
                            args.entity(self.named(word).ok_or_else(|| format!("{word}: not an argument"))?)
                        };
                        cells += args.cells().len() - before;
                        if cells > 14 || used > 12 {
                            return Err("too many arguments".into());
                        }
                    }
                    let ret = call_at(self.base + rva as usize, args);
                    let floats: Vec<String> = ret.0.iter().map(|c| format!("{:.3}", f32::from_bits(*c as u32))).collect();
                    let v = ret.vec3();
                    if hold {
                        let task = ret.u64() as usize;
                        let mut head = [0u8; 0x40];
                        if !peek_bytes(task, &mut head) {
                            return Err(format!("{name} gave no task ({task:#x})"));
                        }
                        let mut holder = Box::new([0u64; 4]);
                        let pin: unsafe extern "C" fn(*mut u64, usize) = std::mem::transmute(self.pin);
                        pin(holder.as_mut_ptr(), task);
                        self.held.push((holder, name.clone()));
                    }
                    let dumped = dump.map_or(String::new(), |n| {
                        let at = (self.buf[n] as usize).wrapping_sub(32);
                        let cells: Vec<String> = (0..36).map(|i| peek_u64(at.wrapping_add(i * 8)).map_or("?".to_owned(), |v| format!("{v:x}"))).collect();
                        format!(" | dump from {at:#x}: {}", cells.join(" "))
                    });
                    Ok(format!(
                        "{name}({params}) at {rva:#x}: ret {:#x} {:#x} {:#x} {:#x} | low floats {} | as vector ({:.2}, {:.2}, {:.2}) | out {:x?}{dumped}",
                        ret.0[0], ret.0[1], ret.0[2], ret.0[3], floats.join(" "), v[0], v[1], v[2], &scratch[..used]
                    ))
                }
                other => Err(format!("{other:?} is not a command (help lists them)")),
            }
        }
    }

    // -----------------------------------------------------------------------
    // The log
    // -----------------------------------------------------------------------

    /// The first tick with a player in the world: every reading once, so one
    /// run shows which natives answer sensibly.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn report_first(&mut self, frame: i32, thread: i64, local: Option<&PlayerState>) {
        let Some(p) = local else { return };
        // SAFETY: as `tick`.
        let world = unsafe { self.read_world() }.unwrap_or_default();
        let program = unsafe { self.current_program() };
        tracing::info!(
            "coop: first tick: frame {frame}, script thread {thread}, player at ({:.2}, {:.2}, {:.2}) heading {:.3} rad, \
             velocity ({:.2}, {:.2}, {:.2}), model {:#018x}, move state {}, health {}, clock {:02}:{:02}:{:02}, \
             weather {:#010x} > {:#010x} at {:.2}, script program {}",
            p.pos[0],
            p.pos[1],
            p.pos[2],
            p.heading,
            p.vel[0],
            p.vel[1],
            p.vel[2],
            p.model,
            p.move_state,
            p.health,
            world.hour,
            world.minute,
            world.second,
            world.weather_prev,
            world.weather_next,
            world.blend,
            match program {
                Ok(program) => format!("{program:#x}"),
                Err(why) => format!("not found ({why})"),
            }
        );
        println!("coop           in the world: its tick runs (script thread {thread})");
    }

    /// The debug camera (`cam`) let go: the game's own camera again, and the scripted one
    /// destroyed (before a reload too: the next copy knows nothing of it).
    ///
    /// # Safety
    /// On the game's thread, as `tick`.
    pub(super) unsafe fn release_cam(&mut self) {
        self.cam_follow = None;
        self.cam_on = false;
        if let Some(cam) = self.cam.take() {
            // SAFETY: the caller's promise.
            unsafe {
                let _ = self.by_name("SET_CAM_ACTIVE", Args::new().cell(cam).flag(false));
                let _ = self.by_name(
                    "RENDER_SCRIPT_CAMS",
                    Args::new()
                        .flag(false)
                        .flag(false)
                        .int(0)
                        .flag(true)
                        .flag(false)
                        .int(0),
                );
                let _ = self.by_name("DESTROY_CAM", Args::new().cell(cam).flag(false));
            }
        }
    }

    /// This player put two metres beside the other one (the menu's Teleport).
    ///
    /// # Safety
    /// The game's thread, at its tick.
    unsafe fn meet_step(&mut self, other: Option<&Sample>) {
        let Some(other) = other else {
            crate::control::say("teleport: the other player is not here".into());
            return;
        };
        // SAFETY: the caller's promise; this player's own ped.
        let Some(me) = (unsafe { self.named("me") }) else {
            return;
        };
        let pos = [other.pos[0] + 2.0, other.pos[1], other.pos[2]];
        let args = Args::new()
            .entity(me)
            .vec3(pos)
            .flag(false)
            .flag(false)
            .flag(false)
            .float(-1.0);
        // SAFETY: as above.
        unsafe { self.call(Native::SET_ENTITY_COORDS_NO_OFFSET, args) };
        tracing::info!(?pos, "coop: went to the other player");
    }

    /// Where the other player's name goes on the screen this frame, for the layer that draws it.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn tag_step(&mut self, local: Option<&PlayerState>) {
        let tag = match (&self.ghost, local) {
            (Ghost::Live { entity, .. }, Some(local))
                if self.natives.has(Native::GET_SCREEN_COORD_FROM_WORLD_COORD) =>
            {
                // SAFETY: as `tick`; the native writes a float through each pointer.
                unsafe {
                    let at = self
                        .call(
                            Native::GET_ENTITY_COORDS,
                            Args::new().entity(*entity).flag(false),
                        )
                        .vec3();
                    let over = [at[0], at[1], at[2] + TAG_OVER_M];
                    let (mut x, mut y) = (0u64, 0u64);
                    let args = Args::new()
                        .vec3(over)
                        .cell(&raw mut x as u64)
                        .cell(&raw mut y as u64);
                    let on_screen = self
                        .call(Native::GET_SCREEN_COORD_FROM_WORLD_COORD, args)
                        .flag();
                    let (x, y) = (f32::from_bits(x as u32), f32::from_bits(y as u32));
                    (on_screen && (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then(|| {
                        crate::ui::Tag {
                            name: self.peer_name.clone(),
                            x,
                            y,
                            distance_m: puppet::distance(at, local.pos),
                        }
                    })
                }
            }
            _ => None,
        };
        crate::ui::set_tag(tag);
    }

    /// Once a second: what this game shows, read back from it, for the other side, the
    /// numbers file and the screen; and what the two sides' numbers show to be wrong.
    ///
    /// # Safety
    /// As [`Game::tick`].
    unsafe fn measure(
        &mut self,
        now: u64,
        connected: bool,
        local: Option<&PlayerState>,
        sample: Option<&Sample>,
    ) {
        use crate::report::{F, Report};
        let seconds = self.measured.elapsed().as_secs_f64().max(0.001);
        self.measured = Instant::now();
        self.measures += 1;
        if self.measures == 1 {
            self.recorder = crate::stats::Recorder::open(if self.config.role == Role::Host {
                "host"
            } else {
                "guest"
            });
            tracing::info!(file = ?self.recorder.path, "coop: numbers file");
            self.recorder.line(
                "start",
                &format!(
                    "\"role\":{},\"name\":{}",
                    crate::stats::quote(&format!("{:?}", self.config.role).to_lowercase()),
                    crate::stats::quote(&self.config.name)
                ),
            );
        }
        let mut r = Report {
            t_ms: now as u32,
            ..Report::default()
        };
        // SAFETY: as `tick`.
        if let Some(w) = unsafe { self.read_world() } {
            r.set(
                F::ClockS,
                i64::from(w.hour) * 3600 + i64::from(w.minute) * 60 + i64::from(w.second),
            );
            r.set(F::WeatherPrev, i64::from(w.weather_prev as i32));
            r.set(F::WeatherNext, i64::from(w.weather_next as i32));
            r.set(F::BlendPermille, (w.blend * 1000.0) as i64);
        }
        r.set(
            F::TicksX10,
            ((self.ticks - self.second_ticks) as f64 / seconds * 10.0) as i64,
        );
        let frames = if self.second_frame < 0 {
            0
        } else {
            self.last_frame.wrapping_sub(self.second_frame)
        };
        r.set(F::FramesX10, (f64::from(frames) / seconds * 10.0) as i64);
        (self.second_ticks, self.second_frame) = (self.ticks, self.last_frame);
        r.set(
            F::TickWorstUs,
            i64::from(std::mem::take(&mut self.tick_worst_us)),
        );
        r.set(F::InWorld, i64::from(local.is_some()));
        r.set(
            F::InVehicle,
            i64::from(local.is_some_and(|l| l.move_state == MOVE_VEHICLE)),
        );
        let apart = match (local, sample) {
            (Some(l), Some(s)) if connected && s.age_ms < crate::session::TIMEOUT_MS => {
                puppet::distance(l.pos, s.pos) as i64
            }
            _ => -1,
        };
        r.set(F::ApartM, apart);
        let cm = |metres: f32| (metres * 100.0) as i64;
        let (mean, worst, _) = self.ped_ctl.errors.take_second();
        if matches!(self.ghost, Ghost::Live { .. }) {
            r.set(F::GhostLive, 1);
            r.set(F::GhostMeanCm, cm(mean));
            r.set(F::GhostWorstCm, cm(worst));
        }
        let (mean, worst, _) = self.car_ctl.errors.take_second();
        if matches!(self.car, Car::Live { .. }) {
            r.set(F::CarLive, 1);
            r.set(F::CarMeanCm, cm(mean));
            r.set(F::CarWorstCm, cm(worst));
            r.set(
                F::CarSnaps,
                i64::from(self.car_ctl.snaps.wrapping_sub(self.second_snaps)),
            );
        }
        self.second_snaps = self.car_ctl.snaps;
        r.set(F::Sharing, i64::from(self.crowd_sharing));
        if self.config.role == Role::Host {
            r.set(
                F::CrowdHeard,
                if self.crowd_sharing {
                    i64::from(self.crowd_last_sent)
                } else {
                    0
                },
            );
        } else {
            let (mut live, mut off, mut sum, mut measured, mut worst_all) =
                (0i64, 0i64, 0f64, 0u32, 0f32);
            let (mut looks, mut outfits) = ([0i64; 3], [0i64; 3]);
            let mut far_off: Vec<(f32, String)> = Vec::new();
            let me = local.map(|l| l.pos);
            for (id, copy) in &mut self.copies {
                let (mean, worst, n) = if copy.vehicle {
                    copy.car.errors.take_second()
                } else {
                    copy.ped.errors.take_second()
                };
                if !matches!(copy.body, Made::Live(_)) {
                    continue;
                }
                live += 1;
                if n > 0 {
                    measured += 1;
                    sum += f64::from(mean);
                    worst_all = worst_all.max(worst);
                    off += i64::from(mean > 1.0);
                    if mean > 1.0 {
                        let s = self.heards.by_id.get(id).and_then(|h| h.buffer.sample(now));
                        let speed = s
                            .as_ref()
                            .map_or(-1.0, |s| s.vel.iter().map(|v| v * v).sum::<f32>().sqrt());
                        let (apart, up) = s.as_ref().map_or((-1.0, 0.0), |s| {
                            me.map_or((-1.0, 0.0), |me| {
                                (puppet::distance(me, s.pos), s.pos[2] - me[2])
                            })
                        });
                        far_off.push((
                            mean,
                            format!(
                                "{{\"id\":{id},\"kind\":\"{}\",\"model\":\"{:#x}\",\"mean_m\":{mean:.1},\"worst_m\":{worst:.1},\"samples\":{n},\"from\":\"{}\",\"age_ms\":{},\"speed\":{speed:.1},\"mode\":\"{}\",\"driver\":{},\"from_me_m\":{apart:.0},\"above_me_m\":{up:.1}}}",
                                if copy.vehicle { "vehicle" } else { "ped" },
                                copy.model,
                                copy.origin,
                                now.saturating_sub(copy.live_ms),
                                s.as_ref().map_or("none".to_owned(), |s| format!("{:?}", s.mode)),
                                copy.vehicle && copy.seated,
                            ),
                        ));
                    }
                }
                if copy.vehicle {
                    if self
                        .crowd_looks
                        .get(id)
                        .is_some_and(|l| l.model == copy.model)
                    {
                        looks[0] += 1;
                        looks[1] += i64::from(copy.look.done && copy.look.ok);
                        looks[2] += i64::from(copy.look.done && !copy.look.ok);
                    }
                } else if let Some(o) = self.crowd_outfits.get(id).filter(|o| o.model == copy.model)
                {
                    outfits[0] += 1;
                    let gave_up =
                        copy.worn != Some(o.outfit) && copy.dress_tries >= CROWD_DRESS_TRIES;
                    outfits[1] +=
                        i64::from(copy.worn == Some(o.outfit) && copy.outfit_ok == Some(true));
                    outfits[2] += i64::from(
                        gave_up || (copy.worn == Some(o.outfit) && copy.outfit_ok == Some(false)),
                    );
                }
            }
            far_off.sort_by(|a, b| b.0.total_cmp(&a.0));
            self.far_off = far_off
                .into_iter()
                .take(6)
                .map(|(_, s)| s)
                .collect::<Vec<_>>()
                .join(",");
            r.set(F::CrowdHeard, self.heards.by_id.len() as i64);
            r.set(F::CrowdLive, live);
            r.set(F::CrowdWithin1m, live - off);
            r.set(
                F::CrowdMeanCm,
                if measured == 0 {
                    0
                } else {
                    cm((sum / f64::from(measured)) as f32)
                },
            );
            r.set(F::CrowdWorstCm, cm(worst_all));
            r.set(F::CrowdMade, i64::from(self.crowd_made));
            r.set(F::CrowdFailed, i64::from(self.crowd_failed));
            for (f, v) in [F::LooksKnown, F::LooksRight, F::LooksWrong]
                .into_iter()
                .zip(looks)
            {
                r.set(f, v);
            }
            for (f, v) in [F::OutfitsKnown, F::OutfitsRight, F::OutfitsWrong]
                .into_iter()
                .zip(outfits)
            {
                r.set(f, v);
            }
            r.set(F::PoolParked, self.pool.len() as i64);
            r.set(F::PoolReused, self.pool.reused as i64);
            r.set(F::Adopted, self.crowd_adopted as i64);
        }
        let (name, rtt, stats, peer) = {
            let shared = self.net.shared();
            (
                shared.peer_name.clone(),
                shared.rtt_ms,
                shared.stats,
                shared.report_in,
            )
        };
        // Loss over this second: of what the other side sent, what did not come.
        let (received, lost) = (
            stats.received - self.second_net.0.min(stats.received),
            stats.lost.saturating_sub(self.second_net.1),
        );
        self.second_net = (stats.received, stats.lost);
        let lost_permille = if received + lost == 0 {
            0
        } else {
            lost * 1000 / (received + lost)
        };
        r.set(F::LostPermille, lost_permille as i64);
        r.set(F::RttMs, rtt.map_or(-1, i64::from));
        self.net.shared().report_out = Some(r);
        self.peer_name = name;
        // The other side's newest, if it is of the last few seconds: its clock run on to now.
        let peer = peer
            .filter(|&(at, _)| connected && now.saturating_sub(at) < 3000)
            .map(|(at, mut p)| {
                let run_on = (self.host_clock.rate() * now.saturating_sub(at) as f64) as i32;
                p.set(
                    F::ClockS,
                    i64::from((p.get(F::ClockS) + run_on).rem_euclid(86_400)),
                );
                p
            });
        let checks = peer
            .map(|p| crate::report::checks(self.config.role, &r, &p))
            .unwrap_or_default();
        // Said when a check turns wrong or right again, and all of them every fifth second.
        let wrong: Vec<String> = checks
            .iter()
            .filter(|c| !c.ok)
            .map(|c| c.name.clone())
            .collect();
        for c in checks
            .iter()
            .filter(|c| !c.ok && !self.wrong.contains(&c.name))
        {
            tracing::warn!("coop: check: {} WRONG ({})", c.name, c.detail);
            self.recorder
                .event("check wrong", &format!("{}: {}", c.name, c.detail));
        }
        for name in self.wrong.iter().filter(|n| !wrong.contains(n)) {
            tracing::info!("coop: check: {name} ok again");
            self.recorder.event("check ok again", name);
        }
        self.wrong = wrong;
        if self.measures % 5 == 0 && !checks.is_empty() {
            if self.wrong.is_empty() {
                tracing::info!("coop: checks: {}", crate::report::line(&checks));
            } else {
                tracing::warn!("coop: checks: {}", crate::report::line(&checks));
            }
        }
        let quote = crate::stats::quote;
        let checks_json: Vec<String> = checks
            .iter()
            .map(|c| {
                format!(
                    "{{\"name\":{},\"ok\":{},\"detail\":{}}}",
                    quote(&c.name),
                    c.ok,
                    quote(&c.detail)
                )
            })
            .collect();
        self.recorder.line(
            "second",
            &format!(
                "\"connected\":{connected},\"peer\":{},\"own\":{{{}}},\"other\":{},\"checks\":[{}],\"far_off\":[{}],\"net\":{{\"sent\":{},\"received\":{},\"lost\":{},\"late\":{},\"bytes_sent\":{},\"bytes_received\":{},\"waiting\":{},\"by_type\":{}}}",
                quote(&self.peer_name),
                r.json(),
                peer.map_or("null".to_owned(), |p| format!("{{{}}}", p.json())),
                checks_json.join(","),
                self.far_off,
                stats.sent,
                stats.received,
                stats.lost,
                stats.late,
                stats.bytes_sent,
                stats.bytes_received,
                stats.reliable_waiting,
                quote(&stats.by_type()),
            ),
        );
        let mut checks = checks;
        if self.follow.held {
            let why = if self.follow.reason & FLAG_CUTSCENE != 0 {
                "in a cutscene"
            } else if self.follow.reason & FLAG_SWITCH != 0 {
                "switching character"
            } else {
                "faded out"
            };
            checks.insert(
                0,
                crate::ui::Check {
                    name: "mission".into(),
                    ok: true,
                    detail: format!("the host is {why}: you wait"),
                },
            );
        }
        crate::ui::set_status(Some(crate::ui::Status {
            role: if self.config.role == Role::Host {
                "host"
            } else {
                "guest"
            },
            connected,
            peer: self.peer_name.clone(),
            rtt_ms: rtt,
            loss_percent: lost_permille as f32 / 10.0,
            sharing: self.crowd_sharing,
            crowd: if self.config.role == Role::Host {
                self.crowd_last_sent
            } else {
                self.copies.len() as u32
            },
            apart_m: (apart >= 0).then_some(apart as f32),
            ticks_per_s: r.get(F::TicksX10) as f32 / 10.0,
            checks,
        }));
    }

    fn report(&mut self, local: Option<&PlayerState>, sample: Option<&Sample>, thread: i64) {
        let seconds = self.reported.elapsed().as_secs_f64();
        let rate = (self.ticks - self.reported_ticks) as f64 / seconds.max(0.001);
        // Ticks of the game's frames since the last report, and the frames any script called on.
        let frames = format!(
            "{} ticks in {} frames, some script called on {}",
            self.ticks - self.reported_ticks,
            if self.reported_frame < 0 {
                0
            } else {
                self.last_frame.wrapping_sub(self.reported_frame)
            },
            self.any_frames - self.reported_any
        );
        self.reported_frame = self.last_frame;
        self.reported_any = self.any_frames;
        self.reported = Instant::now();
        self.reported_ticks = self.ticks;
        let (connected, name, rtt, stats) = {
            let shared = self.net.shared();
            (
                shared.connected,
                shared.peer_name.clone(),
                shared.rtt_ms,
                shared.stats,
            )
        };
        let me = local.map_or("not in the world".to_owned(), |p| {
            format!(
                "({:.1}, {:.1}, {:.1}) move {}",
                p.pos[0], p.pos[1], p.pos[2], p.move_state
            )
        });
        let (mean, worst, samples) = self.ped_ctl.errors.take();
        let ghost = match &self.ghost {
            Ghost::Off => "off".to_owned(),
            Ghost::Absent { .. } => "none".to_owned(),
            Ghost::Pending { frames, .. } => format!("being created ({frames} frames)"),
            Ghost::Live { .. } => format!(
                "live, off by {mean:.2} m mean {worst:.2} m worst over {samples} frames, placed {} walked {} stood {} turned {}, {}",
                self.ped_ctl.placed,
                self.ped_ctl.walked,
                self.ped_ctl.stood,
                self.ped_ctl.turned,
                sample.map_or("no update".to_owned(), |s| format!(
                    "{:?} {} ms old",
                    s.mode, s.age_ms
                )),
            ),
        };
        self.ped_ctl.placed = 0;
        self.ped_ctl.walked = 0;
        self.ped_ctl.stood = 0;
        self.ped_ctl.turned = 0;
        let car = match &self.car {
            Car::Absent { .. } => "none".to_owned(),
            Car::Pending { frames, .. } => format!("being made ({frames} frames)"),
            Car::Live { .. } => {
                let c = &mut self.car_ctl;
                let (mean, worst, frames) = c.errors.take();
                let out = format!(
                    "live, off by {mean:.2} m mean {worst:.2} m worst over {frames} frames, nudged {} frames, placed outright {} far {} stuck, \
                     driving tasks {}, driven with their controls {} frames, braking {}, seated {}",
                    c.nudged,
                    c.snaps_far,
                    c.snaps_stuck,
                    c.tasks,
                    c.inputs,
                    c.braking,
                    self.seated.is_some()
                );
                (c.nudged, c.snaps_far, c.snaps_stuck, c.tasks, c.inputs) = (0, 0, 0, 0, 0);
                out
            }
        };
        let crowd = format!(
            "{} | heard {}, copies {} ({} live), made {}, vanished {}, removed of ours {} (last pass vehicles {:?} peds {:?}), still cars set in place {}, drivers stand-in {} made true {}, cars with a driver to have {} seated {} | looks heard {} put on {} ({} items changed) | outfits heard {} dressed {} failed {} not wearable {} | pool {} parked, {} reused, {} let go, {} of our own crowd kept | sent until heard: {} waiting, {} heard, {} sent again, {} given up | crowd entries sent (first, keyframe, place, heading, speed, mode) {:?} held back {}, own zone: left out {} spared {} | happenings (shot, hit, ragdoll, in, out) sent {:?} played {:?}, played late {}, too late {}, not played {}",
            if self.crowd_sharing { "shared" } else { "own" },
            self.heards.by_id.len(),
            self.copies.len(),
            self.copies
                .values()
                .filter(|c| matches!(c.body, Made::Live(_)))
                .count(),
            self.crowd_made,
            self.crowd_vanished,
            self.crowd_cleared,
            self.crowd_clear_last[0],
            self.crowd_clear_last[1],
            self.copies
                .values()
                .map(|c| c.car.snaps_settled)
                .sum::<u32>(),
            self.drivers_stand_in,
            self.drivers_made_true,
            self.copies
                .values()
                .filter(|c| c.vehicle && c.driver_model != 0 && matches!(c.body, Made::Live(_)))
                .count(),
            self.copies
                .values()
                .filter(|c| c.vehicle && c.seated && matches!(c.body, Made::Live(_)))
                .count(),
            self.crowd_looks.len() + usize::from(self.car_look.is_some()),
            self.looks_applied,
            self.look_items_changed,
            self.crowd_outfits.len(),
            self.crowd_dressed,
            self.crowd_dress_failed,
            self.outfits_unwearable,
            self.pool.len(),
            self.pool.reused,
            self.pool.dropped,
            self.crowd_adopted,
            stats.reliable_waiting,
            stats.reliable_acked,
            stats.reliable_resent,
            stats.reliable_gave_up,
            self.crowd_why,
            self.crowd_held,
            self.own_left_out,
            self.own_spared,
            &self.happen.sent[1..],
            &self.happen.played[1..],
            self.happen.late_applied,
            self.happen.stale,
            self.happen.failed,
        );
        let clock_off = {
            let (mean, worst, _) = self.clock_off.take();
            format!("{mean:.0} s mean {worst:.0} s worst")
        };
        tracing::info!(
            "coop: {} | sent {} received {} lost {} late {} stale {} foreign {} malformed {} send failed {} | by type sent/received: {} | me {me} | ghost {ghost} (created {}) | \
             car {car} | crowd {crowd} | clock sets {} (off by {clock_off}) weather sets {} | {rate:.1} ticks/s in thread {thread} ({frames}), elections {} | us mean/worst: {}",
            if connected {
                format!(
                    "connected to {name:?}, rtt {} ms",
                    rtt.map_or("?".into(), |r| r.to_string())
                )
            } else {
                "not connected".to_owned()
            },
            stats.sent,
            stats.received,
            stats.lost,
            stats.late,
            stats.stale,
            stats.foreign,
            stats.malformed,
            crate::net::SEND_FAILED.load(std::sync::atomic::Ordering::Relaxed),
            stats.by_type(),
            self.spawns,
            self.clock_sets,
            self.weather_sets,
            self.election.elections,
            self.timing.take()
        );
    }
}

fn hex(text: &str) -> Option<u64> {
    u64::from_str_radix(text.trim_start_matches("0x"), 16).ok()
}

/// `natives.tsv` of co-op's folder (id, RVA, name, parameters, result, ...):
/// every native known by name, for the debug port.
fn all_natives() -> HashMap<String, (u64, u32, String, String)> {
    let mut all = HashMap::new();
    let Some(path) = crate::dir().map(|d| d.join("natives.tsv")) else {
        return all;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        tracing::warn!("coop: debug: no {} (call knows no native)", path.display());
        return all;
    };
    for line in text.lines().skip(1) {
        let mut cols = line.split('\t');
        let (Some(id), Some(rva), Some(name)) = (
            cols.next().and_then(hex),
            cols.next().and_then(hex),
            cols.next(),
        ) else {
            continue;
        };
        if rva != 0 && !name.is_empty() {
            all.insert(
                name.to_owned(),
                (
                    id,
                    rva as u32,
                    cols.next().unwrap_or_default().to_owned(),
                    cols.next().unwrap_or_default().to_owned(),
                ),
            );
        }
    }
    all
}

/// The debug zone, from `debug-spot.txt` of co-op's folder: `x y z`.
fn read_spot() -> Option<[f32; 3]> {
    let text = std::fs::read_to_string(crate::dir()?.join("debug-spot.txt")).ok()?;
    let mut numbers = text.split_whitespace().map(str::parse::<f32>);
    let spot = [
        numbers.next()?.ok()?,
        numbers.next()?.ok()?,
        numbers.next()?.ok()?,
    ];
    spot.iter().all(|v| v.is_finite()).then_some(spot)
}

/// How often the scene flags are read (ms).
const SCENE_READ_MS: u64 = 250;
/// The host moving this far between two updates is a jump: the guest is brought along.
const FOLLOW_JUMP_M: f32 = 200.0;
/// After a scene or a jump, a guest farther than this from the host is put beside it.
const FOLLOW_NEAR_M: f32 = 60.0;

/// Guest: how following the host's missions stands.
#[derive(Default)]
struct Follow {
    /// Held still while the host is in a scene.
    held: bool,
    /// The host's flags when the hold began.
    reason: u8,
    /// To be put beside the host at the next chance.
    beside: bool,
    /// The host's newest reported position, to see jumps.
    last_host: Option<[f32; 3]>,
    /// Times put beside the host.
    moved: u32,
}

/// A crowd vehicle's velocity to send: the game's, unless the vehicle moved far less (or
/// more) than it says since the last read: a car whose velocity a script set, braked hard
/// or stopped by a wall reads the velocity last set while it stands (seen in the game: a
/// car stopped dead read 12 m/s, its copy ran on 10 m and was placed outright). Then the
/// velocity measured from the places.
fn moved_velocity(
    said: [f32; 3],
    pos: [f32; 3],
    last: Option<([f32; 3], u64)>,
    now: u64,
) -> [f32; 3] {
    let Some((was, read)) = last else { return said };
    let dt = now.saturating_sub(read);
    if !(50..=400).contains(&dt) {
        return said;
    }
    let dt = dt as f32 / 1000.0;
    let moved = [
        (pos[0] - was[0]) / dt,
        (pos[1] - was[1]) / dt,
        (pos[2] - was[2]) / dt,
    ];
    let flat = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1]).sqrt();
    if (flat(said) - flat(moved)).abs() > 3.0 {
        moved
    } else {
        said
    }
}

#[cfg(test)]
mod moved_velocity_tests {
    use super::moved_velocity;

    #[test]
    fn a_car_that_stood_while_saying_it_moved_sends_what_it_did() {
        let v = moved_velocity(
            [12.0, 0.0, 0.0],
            [10.05, 0.0, 0.0],
            Some(([10.0, 0.0, 0.0], 1000)),
            1100,
        );
        assert!(v[0] < 1.0, "{v:?}");
        let v = moved_velocity(
            [12.0, 0.0, 0.0],
            [11.2, 0.0, 0.0],
            Some(([10.0, 0.0, 0.0], 1000)),
            1100,
        );
        assert_eq!(v, [12.0, 0.0, 0.0]);
        assert_eq!(
            moved_velocity([5.0, 0.0, 0.0], [10.0; 3], None, 1100),
            [5.0, 0.0, 0.0]
        );
    }
}
