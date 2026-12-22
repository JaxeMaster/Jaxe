use jaxe_core::hud::{KEY, Level};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

const F9: u8 = 0x78;

static LEVEL: AtomicU8 = AtomicU8::new(Level::Off as u8);
static WAS_DOWN: AtomicBool = AtomicBool::new(false);
static FG_CAPTURE_WAS_DOWN: AtomicBool = AtomicBool::new(false);
static FG_CAPTURE_TOGGLES: AtomicU8 = AtomicU8::new(0);
static FLIGHT: Mutex<Option<Flight>> = Mutex::new(None);

struct Flight {
    previous: Level,
    now: fn() -> u64,
    changes: Vec<(u64, Level)>,
}

pub fn start(at: Level, keep: fn(Level)) {
    let _ = ON_PRESS.set(keep);
    set(at);
}

pub fn set(at: Level) -> bool {
    change(|_| at).1
}

fn change(next: impl FnOnce(Level) -> Level) -> (Level, bool) {
    let mut flight = FLIGHT.lock().unwrap_or_else(|error| error.into_inner());
    let prior = level();
    let at = next(prior);
    if at != prior {
        LEVEL.store(at as u8, Ordering::Relaxed);
        if let Some(flight) = flight.as_mut() {
            flight.changes.push(((flight.now)(), at));
        }
    }
    (at, flight.is_none())
}

pub fn start_flight(now: fn() -> u64, initial: Level) {
    let mut flight = FLIGHT.lock().unwrap_or_else(|error| error.into_inner());
    let previous = level();
    LEVEL.store(initial as u8, Ordering::Relaxed);
    *flight = Some(Flight {
        previous,
        now,
        changes: vec![(now(), initial)],
    });
}

pub fn finish_flight() -> Vec<(u64, Level)> {
    let mut flight = FLIGHT.lock().unwrap_or_else(|error| error.into_inner());
    let Some(flight) = flight.take() else { return Vec::new() };
    LEVEL.store(flight.previous as u8, Ordering::Relaxed);
    flight.changes
}

pub fn level() -> Level {
    Level::ALL[usize::from(LEVEL.load(Ordering::Relaxed)) % Level::ALL.len()]
}

static ON_PRESS: OnceLock<fn(Level)> = OnceLock::new();
static ON_CAPTURE: OnceLock<fn()> = OnceLock::new();

pub fn on_capture(capture: fn()) {
    let _ = ON_CAPTURE.set(capture);
}

pub fn status() -> jaxe_gpu::hud::Status {
    jaxe_gpu::hud::Status {
        level: level(),
        capture_toggles: FG_CAPTURE_TOGGLES.load(Ordering::Relaxed),
    }
}

pub fn poll_keys(down: &[u8]) {
    poll(down, ON_PRESS.get().copied());
}

pub fn step(delta: i32) -> Level {
    step_with(delta, ON_PRESS.get().copied())
}

fn step_with(delta: i32, keep: Option<fn(Level)>) -> Level {
    let (now, players) = change(|level| {
        let next = (level as i64 + i64::from(delta)).rem_euclid(Level::ALL.len() as i64) as usize;
        Level::ALL[next]
    });
    tracing::info!(level = ?now, "performance HUD");
    if players && let Some(keep) = keep {
        keep(now);
    }
    now
}

fn poll(down: &[u8], keep: Option<fn(Level)>) {
    let shift = down.iter().any(|key| matches!(key, 0x10 | 0xa0 | 0xa1));
    let fg_down = shift && down.contains(&F9);
    if !FG_CAPTURE_WAS_DOWN.swap(fg_down, Ordering::Relaxed) && fg_down {
        let n = FG_CAPTURE_TOGGLES.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        tracing::info!(toggles = n, "Frame generation capture hotkey (Shift+F9)");
    }
    let is_down = down.contains(&KEY);
    if !WAS_DOWN.swap(is_down, Ordering::Relaxed) && is_down {
        if shift && let Some(capture) = ON_CAPTURE.get() {
            capture();
            return;
        }
        // From the largest panel down to the frame rate alone, then hidden.
        step_with(-1, keep);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static KEPT: Mutex<Vec<Level>> = Mutex::new(Vec::new());

    fn keep(level: Level) {
        KEPT.lock().unwrap().push(level);
    }

    #[test]
    fn each_press_steps_down_from_the_full_panel_wraps_and_is_kept_outside_a_flight() {
        let start = level();
        set(Level::Off);
        let steps = [Level::Full, Level::Frame, Level::Fps, Level::Mini, Level::Off];
        for expected in steps {
            poll(&[KEY], Some(keep));
            poll(&[KEY], Some(keep));
            poll(&[], Some(keep));
            assert_eq!(level(), expected);
        }
        assert_eq!(*KEPT.lock().unwrap(), steps, "each press outside a flight is kept once");
        assert!(set(Level::Full), "a level set outside a flight is the player's");
        start_flight(|| 42, Level::Mini);
        assert_eq!(level(), Level::Mini);
        poll(&[KEY], Some(keep));
        poll(&[], Some(keep));
        assert_eq!(KEPT.lock().unwrap().len(), steps.len(), "a press in a flight is not kept");
        assert!(!set(Level::Fps), "a level set in a flight is the flight's");
        assert_eq!(finish_flight(), [(42, Level::Mini), (42, Level::Off), (42, Level::Fps)]);
        assert_eq!(level(), Level::Full);
        assert_eq!(step_with(-1, None), Level::Frame);
        set(Level::Off);
        assert_eq!(step_with(-1, None), Level::Full);
        set(start);
    }
}
