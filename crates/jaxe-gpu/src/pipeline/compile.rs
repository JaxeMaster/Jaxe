//! A worker can translate, look up a cache entry, or enter the driver. Limit
//! the last operation separately, even for an explicitly sized pool. Never
//! wait here with the pipeline queue locked, or inside the SEH trampoline.
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

// Limit active work independently of the size of the selected worker pool.
pub(super) const MAX_IN_FLIGHT: usize = 32;
pub(super) const AMD_CALLS: usize = 8;

// Use both physical and Windows commit headroom. Allow roughly 512 MiB
// per concurrent compile after a 2 GiB reserve. Always let one job finish,
// even if available memory never recovers until the queue drains.
fn budget(available: Option<u64>) -> usize {
    available.map_or(8, |bytes| {
        (bytes.saturating_sub(2 << 30) / (512 << 20)).clamp(1, MAX_IN_FLIGHT as u64) as usize
    })
}

struct State {
    active: usize,
    limit: usize,
    sampled: Option<Instant>,
}

struct Gate {
    state: Mutex<State>,
    ready: Condvar,
}

impl Gate {
    const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                active: 0,
                limit: 0,
                sampled: None,
            }),
            ready: Condvar::new(),
        }
    }

    fn activity(&self) -> String {
        match self.state.try_lock() {
            Ok(state) if state.limit != 0 => format!("driver calls {}/{}", state.active, state.limit),
            Ok(_) => "driver idle".into(),
            Err(_) => "driver count unavailable".into(),
        }
    }

    fn enter(
        &self,
        stage: &'static str,
        ceiling: usize,
        memory: impl Fn() -> Option<u64>,
    ) -> Permit<'_> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if state
                .sampled
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(250))
            {
                let free = memory();
                let limit = budget(free).min(ceiling);
                if limit != state.limit {
                    if limit > state.limit {
                        self.ready.notify_all();
                    }
                    tracing::info!(
                        stage, limit, ceiling, available_mib = ?free.map(|n| n >> 20),
                        "pipeline compiler concurrency changed"
                    );
                    state.limit = limit;
                }
                state.sampled = Some(Instant::now());
            }
            if state.active < state.limit {
                state.active += 1;
                return Permit(self);
            }
            state = self
                .ready
                .wait_timeout(state, Duration::from_millis(250))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

pub(super) struct Permit<'a>(&'a Gate);
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.active -= 1;
        self.0.ready.notify_one();
    }
}

static DRIVER: Gate = Gate::new();

pub(super) fn driver_activity() -> String {
    DRIVER.activity()
}

fn driver_limit(amd: bool, serial: bool) -> usize {
    match (amd, serial) {
        (true, true) => 1,
        (true, false) => AMD_CALLS,
        (false, _) => MAX_IN_FLIGHT,
    }
}

pub(super) fn serial_amd() -> bool {
    static SERIAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SERIAL.get_or_init(|| {
        super::make::amd_driver()
            && std::env::var("JAXE_AMD_SERIAL_COMPILER").is_ok_and(|s| s.trim() == "1")
    })
}

pub(super) fn driver() -> Permit<'static> {
    let ceiling = driver_limit(super::make::amd_driver(), serial_amd());
    DRIVER.enter("driver", ceiling, super::make::available_for_compile)
}

// Separate from driver calls so waiting for a translation can never
// consume the last driver permit or block completion of that translation.
pub(super) fn translation() -> Permit<'static> {
    static TRANSLATE: Gate = Gate::new();
    TRANSLATE.enter(
        "translation",
        MAX_IN_FLIGHT,
        super::make::available_for_compile,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn low_headroom_preserves_forward_progress() {
        assert_eq!(budget(None), 8);
        assert_eq!(budget(Some(0)), 1);
        assert_eq!(budget(Some(4 << 30)), 4);
        assert_eq!(budget(Some(32 << 30)), MAX_IN_FLIGHT);
        let gate = Gate::new();
        drop(gate.enter("test", 8, || Some(0)));
        let mut state = gate.state.lock().unwrap();
        assert_eq!(state.limit, 1);
        state.sampled = None;
        drop(state);
        drop(gate.enter("test", 8, || Some(32 << 30)));
        assert_eq!(gate.state.lock().unwrap().limit, 8);
    }

    #[test]
    fn driver_activity_reports_the_effective_limit_without_waiting() {
        let gate = Gate::new();
        assert_eq!(gate.activity(), "driver idle");
        let permit = gate.enter("test", 8, || Some(4 << 30));
        assert_eq!(gate.activity(), "driver calls 1/4");
        drop(permit);
        assert_eq!(gate.activity(), "driver calls 0/4");
        let _busy = gate.state.lock().unwrap();
        assert_eq!(gate.activity(), "driver count unavailable");
    }

    #[test]
    fn twenty_four_workers_respect_the_driver_limit_and_drain() {
        assert_eq!(driver_limit(false, true), MAX_IN_FLIGHT);
        exercise_limit(driver_limit(true, false), AMD_CALLS);
        exercise_limit(driver_limit(true, true), 1);
    }

    fn exercise_limit(limit: usize, expected: usize) {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let gate = Gate::new();
        let count = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let barrier = std::sync::Barrier::new(24);
        std::thread::scope(|s| {
            for _ in 0..24 {
                s.spawn(|| {
                    barrier.wait();
                    let _permit = gate.enter("test", limit, || Some(64 << 30));
                    peak.fetch_max(count.fetch_add(1, SeqCst) + 1, SeqCst);
                    std::thread::sleep(Duration::from_millis(3));
                    count.fetch_sub(1, SeqCst);
                });
            }
        });
        assert!((1..=expected).contains(&peak.load(SeqCst)));
        assert_eq!(gate.state.lock().unwrap().active, 0);
    }
}
