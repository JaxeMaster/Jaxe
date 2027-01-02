//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. Ours is a clock started by the first interval set, ticking
//! once per interval; the token is the frame number. Each event kind
//! (origin, vblank, flip) happens once per tick, so two waits for the same
//! kind never end on the same tick: the title polls the origin
//! with "token on time-out" (starting its next frame at once) and is paced
//! by a blocking wait for the flip before each present.
//!
//! shortcut: event offsets are ignored (every event is at the tick); tie
//! the clock to presentation if a title paces by them.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
const FLIP: u32 = 2;
mod adaptive;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH: Duration = Duration::from_micros(16_667);

/// Opt-in skip of `std::thread::sleep(Duration::ZERO)` in [`wait`]
/// (`JAXE_FRAME_SKIP_ZERO_SLEEP=1`, off by default).
/// When the last frame began, for even pacing ([`even_pacing`]).
static LAST_BEGIN: Mutex<Option<Instant>> = Mutex::new(None);

/// `JAXE_EVEN_PACING=1`: frames begin at least one interval apart, never
/// sooner to catch up (see [`wait`]). Off unless set; the launcher sets it
/// with frame generation. Ported from a fork of this layer (GPL-3.0-or-later).
fn even_pacing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_EVEN_PACING").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("frame pacing: even (a frame begins at least one interval after the last, never sooner to catch up)");
        }
        on
    })
}

fn skip_zero_sleep() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = matches!(
            std::env::var("JAXE_FRAME_SKIP_ZERO_SLEEP")
                .ok()
                .as_deref()
                .map(str::trim),
            Some("1" | "on" | "ON" | "true" | "TRUE")
        );
        if on {
            tracing::info!(
                "frame wait: skipping zero-duration sleeps (JAXE_FRAME_SKIP_ZERO_SLEEP)"
            );
        }
        on
    })
}

struct Clock {
    start: Instant,
    interval: Duration,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);
static FRAME: AtomicU64 = AtomicU64::new(0);

fn clock() -> std::sync::MutexGuard<'static, Option<Clock>> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Device method: a frame every `length` microseconds. The period is how
/// many intervals a frame may take to reach the display (pipeline depth),
/// not part of the rate.
pub(crate) extern "system" fn set_interval(
    _: This,
    _output: This,
    length: u32,
    _period: u32,
    _flags: u32,
) -> HRESULT {
    let asked = match length {
        0 => SIXTIETH,
        us => Duration::from_micros(u64::from(us)),
    };
    // The title makes its interval a whole fraction of the display (60 / 40 rounds to 1: a 40 cap ran at 60, only
    // 30 worked). The cap asked for (JAXE_FRAME_RATE) is the shortest a frame may take; 0 (no cap) leaves it alone.
    // 0 (no cap, "Uncapped"): the title's own interval (1/60) would still hold frames to 60, so frames may begin
    // a millisecond apart: as fast as the PC runs.
    let interval = match cap_interval() {
        Cap::None => asked,
        Cap::Uncapped => UNCAPPED,
        // The title's fastest (1/60, its cap of 120 rounded to the display) gives way to a faster cap (75, 90, 120
        // ran at 60); a slower interval it asks for itself (30) stays.
        Cap::Rate(cap) if asked <= SIXTIETH => cap,
        Cap::Rate(cap) => asked.max(cap),
    };
    tracing::info!(?asked, ?interval, "frame interval: asked by the title");
    // A new interval starts from now, after the last tick handed out.
    let first = LAST
        .iter()
        .map(|t| t.load(Ordering::Relaxed))
        .max()
        .unwrap_or(0);
    *clock() = Some(Clock {
        start: Instant::now(),
        interval,
        first,
    });
    S_OK
}

/// The shortest frame interval when uncapped (1000 a second).
const UNCAPPED: Duration = Duration::from_millis(1);

/// The cap the player picked (the F10 line, the launcher's through the settings file, or `JAXE_FRAME_RATE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cap {
    /// None set: the title's own interval.
    None,
    /// 0: no cap at all.
    Uncapped,
    /// 1 to 1000 a second: the shortest a frame may take.
    Rate(Duration),
}

/// The cap the settings ask for (the F10 menu's frame-rate line, or the launcher's through the settings file), frames
/// a second, 0 for none; [`AS_SWITCH`] leaves `JAXE_FRAME_RATE`'s. The title asks for its interval again at each
/// apply of its settings, which a change of the line makes.
static ASKED_CAP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(AS_SWITCH);
const AS_SWITCH: u32 = u32::MAX;

/// Asks for a frame-rate cap (frames a second, 0 none; `None`: as `JAXE_FRAME_RATE` says), from any thread.
pub fn ask_cap(rate: Option<u32>) {
    ASKED_CAP.store(rate.unwrap_or(AS_SWITCH).min(AS_SWITCH), Ordering::Relaxed);
}

fn cap_interval() -> Cap {
    static CAP: OnceLock<Cap> = OnceLock::new();
    match ASKED_CAP.load(Ordering::Relaxed) {
        AS_SWITCH => {
            *CAP.get_or_init(|| cap_from(std::env::var("JAXE_FRAME_RATE").ok().as_deref()))
        }
        rate => cap_from(Some(rate.to_string().as_str())),
    }
}

fn cap_from(v: Option<&str>) -> Cap {
    match v.and_then(|v| v.trim().parse::<u32>().ok()) {
        Some(0) => Cap::Uncapped,
        Some(r @ 1..=1000) => Cap::Rate(Duration::from_secs_f64(1.0 / f64::from(r))),
        _ => Cap::None,
    }
}

#[cfg(test)]
mod cap_tests {
    use super::*;

    #[test]
    fn cap_is_the_shortest_frame() {
        assert_eq!(cap_from(None), Cap::None);
        assert_eq!(cap_from(Some("0")), Cap::Uncapped);
        assert_eq!(cap_from(Some("x")), Cap::None);
        let Cap::Rate(forty) = cap_from(Some("40")) else {
            panic!()
        };
        assert_eq!(forty, Duration::from_millis(25));
        // 40 over the title's 60 interval: 25 ms; 30 keeps the title's 33.3 ms.
        assert_eq!(Duration::from_micros(16_667).max(forty), forty);
        let Cap::Rate(thirty) = cap_from(Some("30")) else {
            panic!()
        };
        assert!(
            thirty.as_micros() == 33_333 && Duration::from_micros(33_333).max(thirty) == thirty
        );
    }
}

/// `JAXE_BACKGROUND_FPS=<5..60>`: while another program has the focus, frames begin at most this often, so the
/// card and the processor rest (the game is not paused: sound and the world keep going). Off unless set.
fn background_fps() -> Option<Duration> {
    static V: OnceLock<Option<Duration>> = OnceLock::new();
    *V.get_or_init(|| {
        let n: u32 = std::env::var("JAXE_BACKGROUND_FPS").ok()?.trim().parse().ok()?;
        (5..=60).contains(&n).then(|| {
            tracing::info!(n, "frame rate while in the background: {n} at most (JAXE_BACKGROUND_FPS)");
            Duration::from_secs_f64(1.0 / f64::from(n))
        })
    })
}

pub(crate) fn foreground() -> bool {
    // SAFETY: plain queries of the desktop's foreground window and its owning process.
    unsafe {
        let w = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        let mut pid = 0u32;
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(w, Some(&mut pid));
        pid == std::process::id()
    }
}

/// Whether a window of this process has the focus (checked at most every quarter second).
fn focused() -> bool {
    use std::sync::atomic::{AtomicBool, AtomicU64};
    static AT: AtomicU64 = AtomicU64::new(0);
    static ON: AtomicBool = AtomicBool::new(true);
    static T0: OnceLock<Instant> = OnceLock::new();
    let now = T0.get_or_init(Instant::now).elapsed().as_millis() as u64;
    if now.saturating_sub(AT.load(Ordering::Relaxed)) >= 250 {
        AT.store(now, Ordering::Relaxed);
        let mine = foreground();
        ON.store(mine, Ordering::Relaxed);
    }
    ON.load(Ordering::Relaxed)
}

static PHASE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn phase_caps() -> &'static [u32; 3] {
    static CAPS: OnceLock<[u32; 3]> = OnceLock::new();
    CAPS.get_or_init(|| {
        let cap = |key| {
            std::env::var(key)
                .map_or(Some(60), |v| v.trim().parse::<u32>().ok())
                .filter(|v| (5..=240).contains(v))
                .unwrap_or(0)
        };
        [0, cap("JAXE_PAUSE_FPS"), cap("JAXE_LOADING_FPS")]
    })
}

pub fn needs_phase() -> bool {
    *phase_caps() != [0; 3]
}

pub fn set_phase(paused: bool, loading: bool) {
    PHASE.store(
        if loading { 2 } else { u32::from(paused) },
        Ordering::Relaxed,
    );
}

fn phase_gap(fps: u32, background: Option<Duration>) -> Option<Duration> {
    background.max((fps != 0).then(|| Duration::from_secs_f64(1.0 / f64::from(fps))))
}

#[test]
fn phase_caps_preserve_stricter_background_and_uncapped_play() {
    assert_eq!(phase_gap(0, None), None);
    assert_eq!(phase_gap(20, None), Some(Duration::from_millis(50)));
    assert_eq!(
        phase_gap(60, Some(Duration::from_millis(50))),
        Some(Duration::from_millis(50))
    );
}

/// Apply the stricter active limit once, at the beginning of a real frame.
fn background_hold() {
    static PREV: Mutex<Option<Instant>> = Mutex::new(None);
    let background = background_fps();
    let fps = phase_caps()[PHASE.load(Ordering::Relaxed) as usize];
    if fps == 0 && background.is_none() {
        return;
    }
    let gap = phase_gap(fps, background.filter(|_| !focused()));
    let mut prev = PREV.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(gap) = gap {
        if let Some(p) = *prev {
            let left = (p + gap).saturating_duration_since(Instant::now());
            if !left.is_zero() {
                pace_sleep(left.min(Duration::from_millis(250)));
            }
        }
    }
    *prev = Some(Instant::now());
}

/// The clock's interval now (a sixtieth before the title set one).
fn clock_interval() -> Duration {
    clock().as_ref().map_or(SIXTIETH, |c| c.interval)
}

/// Read the live title interval and any stricter phase or background cap for F1.
/// Skip the estimate while the title updates its clock. Never delay a present.
pub(crate) fn pacing_interval() -> Option<Duration> {
    let interval = CLOCK.try_lock().ok()?.as_ref()?.interval;
    let fps = phase_caps()[PHASE.load(Ordering::Relaxed) as usize];
    let gap = phase_gap(fps, background_fps().filter(|_| !foreground()));
    Some(interval.max(gap.unwrap_or_default()))
}

/// Device method: events are scheduled at every tick.
pub(crate) extern "system" fn schedule(
    _: This,
    _kind: u32,
    _offset: u32,
    _list: *const u8,
    _flags: u32,
) -> HRESULT {
    S_OK
}

/// Frames begun so far (frame waits that ended).
pub fn current() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// Per event kind (origin, vblank, flip and later kinds): the last tick a
/// wait for it ended on.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[(kind as usize).min(LAST.len() - 1)]
}

/// The next tick after now and after the last one a wait for `kind` ended
/// on (an event happens once per tick: a wait woken a little early must not
/// let the next one end on the same tick), and how long until it.
fn next_tick(kind: u32) -> (u64, Duration, Instant) {
    let mut clock = clock();
    let c = clock.get_or_insert_with(|| Clock {
        start: Instant::now(),
        interval: SIXTIETH,
        first: 0,
    });
    let sampled = Instant::now();
    let elapsed = sampled.saturating_duration_since(c.start).as_nanos();
    let interval = c.interval.as_nanos().max(1);
    let tick =
        (c.first + (elapsed / interval + 1) as u64).max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - c.first) * interval;
    (
        tick,
        Duration::from_nanos(at.saturating_sub(elapsed) as u64),
        sampled,
    )
}

// A thread can be preempted between sampling the clock and entering
// the timer. A relative sleep would then wait the same interval twice.
fn remaining_tick(wait: Duration, elapsed: Duration) -> Duration {
    wait.saturating_sub(elapsed)
}

fn use_frame_deadline() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("JAXE_FRAME_DEADLINE").as_deref() == Ok("1"))
}

#[test]
fn frame_wait_charges_setup_time_and_never_wraps_after_preemption() {
    let ms = Duration::from_millis;
    assert_eq!(remaining_tick(ms(12), ms(0)), ms(12));
    assert_eq!(remaining_tick(ms(12), ms(5)), ms(7));
    assert_eq!(remaining_tick(ms(12), ms(20)), Duration::ZERO);
}

/// Thread-local high-resolution waitable timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`),
/// falling back to `std::thread::sleep` if unsupported.
struct WaitTimer(windows_sys::Win32::Foundation::HANDLE);

impl WaitTimer {
    fn new() -> Option<Self> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Threading::{
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, TIMER_ALL_ACCESS,
        };
        // SAFETY: anonymous high-resolution timer with default security attributes.
        let handle = unsafe {
            CreateWaitableTimerExW(
                std::ptr::null(),
                std::ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS,
            )
        };
        (!handle.is_null() && handle != INVALID_HANDLE_VALUE).then_some(Self(handle))
    }

    fn wait(&self, duration: Duration) -> bool {
        use windows_sys::Win32::System::Threading::{
            INFINITE, SetWaitableTimer, WaitForSingleObject,
        };
        // Negative 100 ns units = relative due time.
        let ticks = i64::try_from((duration.as_nanos() / 100).max(1)).unwrap_or(i64::MAX);
        let due = -ticks;
        // SAFETY: `self.0` is a valid waitable timer handle and `due` lives through the call.
        unsafe {
            if SetWaitableTimer(self.0, &due, 0, None, std::ptr::null(), 0) == 0 {
                return false;
            }
            WaitForSingleObject(self.0, INFINITE) == 0
        }
    }
}

impl Drop for WaitTimer {
    fn drop(&mut self) {
        // SAFETY: `self.0` is owned by this wrapper.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// Sleeps until `duration` has elapsed using a thread-local high-resolution waitable timer
/// plus a brief sub-0.5 ms spin tail so pacing is not quantized to the 1-15 ms system timer.
/// `std::thread::sleep` parks on the OS timer, whose wake-up is a timer-interrupt boundary: a
/// 4.67 ms wait can become 5-15 ms, so up to 10 ms of dead time lands on every frame.
fn pace_sleep(duration: Duration) {
    if duration.is_zero() {
        return;
    }
    const SPIN_TAIL: Duration = Duration::from_micros(350);
    let Some(deadline) = Instant::now().checked_add(duration) else {
        std::thread::sleep(duration);
        return;
    };
    let coarse = duration.saturating_sub(SPIN_TAIL);
    if !coarse.is_zero() {
        thread_local! {
            static TIMER: Option<WaitTimer> = WaitTimer::new();
        }
        let waited = TIMER.with(|t| t.as_ref().is_some_and(|timer| timer.wait(coarse)));
        if !waited {
            let fallback = duration.saturating_sub(Duration::from_millis(1));
            if !fallback.is_zero() {
                std::thread::sleep(fallback);
            }
        }
    }
    while Instant::now() < deadline {
        std::hint::spin_loop();
    }
}

/// Device method: blocks until the next tick (or the time-out); an origin
/// wait then hands out the new frame's token. Other events keep the token
/// the title passes. Ticks are absolute (start plus whole intervals), so
/// lateness never accumulates.
pub(crate) extern "system" fn wait(
    _: This,
    kind: u32,
    timeout_ms: u32,
    _list: *const u8,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    title_role!("title: waits for frame events");
    let _zones = crate::submitzones::enter(crate::submitzones::Place::FrameWait);
    let origin = kind == ORIGIN;
    let (mut tick, mut wait, mut sampled) = next_tick(kind);
    let limit = Duration::from_millis(u64::from(timeout_ms));
    // A poll: its time is up before the clock's next tick can come.
    let _timed = crate::framewaits::call(if limit < clock_interval() {
        crate::framewaits::Call::EventPoll
    } else {
        crate::framewaits::Call::EventWait
    });
    // A blocking wait for an event that has happened since the last wait
    // for it ended (a frame took longer than a tick) ends at once, on the
    // tick that passed: sleeping on to the next one cost 17 ms of every
    // 730 ms frame (one run: "2.0 frame waits sleeping 16.8 ms"). Polls (a
    // time-out shorter than a tick) answer as before.
    // XeLL paces the live XeSS chain. Do not add a second minimum
    // interval on a switch from another generator. Keep the title cap.
    let even = origin && even_pacing() && limit >= clock_interval()
        && !(crate::xefg::active() && crate::xefg::continuity_guard());
    if even {
        // Even pacing: a frame begins one interval after the last one began,
        // or at once if it is late, but never sooner. On the grid a late frame
        // is followed by one begun at once to catch up, which frame
        // generation shows as a judder.
        let begun = *LAST_BEGIN.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        sampled = now;
        wait = begun.map_or(Duration::ZERO, |b| {
            (b + clock_interval()).saturating_duration_since(now)
        });
    } else if limit >= wait && tick > last(kind).load(Ordering::Relaxed) + 1 {
        tick -= 1;
        wait = Duration::ZERO;
    }
    // Only successful blocking flips train the controller. An extra hold
    // must fit in the original timeout and cannot stack with origin pacing.
    let adaptive = kind == FLIP && limit >= clock_interval() && wait <= limit;
    let extra = if adaptive { adaptive::hold(wait, limit) } else { Duration::ZERO };
    let before = (!extra.is_zero()).then(Instant::now);
    wait += extra;
    // Keep timeout classification and the original tick. Deduct elapsed
    // time only from the sleep, including any adaptive hold.
    let requested = wait.min(limit);
    let sleep_for = if use_frame_deadline() {
        remaining_tick(requested, sampled.elapsed())
    } else {
        requested
    };
    crate::framewaits::slept(sleep_for.as_micros() as u64);
    // Opt-in skip of `Sleep(0)` yields when a wait duration is already zero
    // (late frames and zero-timeout origin polls).
    let skip_zero = skip_zero_sleep();
    let hr = if wait > limit {
        if !skip_zero || !sleep_for.is_zero() {
            pace_sleep(sleep_for);
        }
        TIMEOUT
    } else {
        if !skip_zero || !sleep_for.is_zero() {
            pace_sleep(sleep_for);
        }
        last(kind).fetch_max(tick, Ordering::Relaxed);
        if adaptive {
            let now = Instant::now();
            adaptive::completed(now);
            if let Some(start) = before {
                let base = if use_frame_deadline() {
                    remaining_tick(wait - extra, start.saturating_duration_since(sampled))
                } else {
                    wait - extra
                };
                let elapsed = now.saturating_duration_since(start).saturating_sub(base);
                crate::work::HELD_US.fetch_add(elapsed.as_micros() as u64, Ordering::Relaxed);
            }
        }
        if even {
            // Kept on the even schedule when on time, moved to now when late.
            let now = Instant::now();
            let mut begun = LAST_BEGIN.lock().unwrap_or_else(|e| e.into_inner());
            let target = begun.map_or(now, |b| b + clock_interval());
            *begun = Some(
                if now.saturating_duration_since(target) < Duration::from_millis(2) {
                    target
                } else {
                    now
                },
            );
        }
        S_OK
    };
    #[cfg(feature = "diagnostics")]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait.min(limit).as_micros() as u64);
    }
    if origin && hr == S_OK {
        background_hold();
    }
    // A frame begun on a time-out takes no tick: its flip still does.
    if origin && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        // Tokens count frames (consecutive), not ticks.
        let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        // The title's frame as it begins one: the origin event's new token.
        jaxe_tracy::frame_mark_named!("title frame (origin event)");
        crate::host::tick();
        crate::stall::start();
        crate::reflex::submit_begin();
        if !token.is_null() {
            // SAFETY: checked non-null; the title passes its token.
            unsafe { token.write(frame) };
        }
    }
    #[cfg(feature = "diagnostics")]
    tracing::trace!(
        kind,
        timeout_ms,
        flags,
        hr,
        tick,
        wait_us = wait.as_micros() as u64,
        frame = current(),
        "frame wait: returned"
    );
    hr
}

/// Device method: no statistics are kept, so none are returned.
pub(crate) extern "system" fn statistics(
    _: This,
    _token: u64,
    _kinds: u32,
    count: *mut u32,
    _out: *mut u8,
) -> HRESULT {
    if !count.is_null() {
        // SAFETY: checked non-null.
        unsafe { count.write(0) };
    }
    S_OK
}
