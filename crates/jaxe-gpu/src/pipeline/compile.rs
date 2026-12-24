//! A worker can translate, look up a cache entry, or enter the driver. Limit
//! the last operation separately, even for an explicitly sized pool. Never
//! wait here with the pipeline queue locked, or inside the SEH trampoline.
use std::cell::Cell;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

// Limit active work independently of the size of the selected worker pool.
pub(super) const MAX_IN_FLIGHT: usize = 32;
pub(super) const AMD_CALLS: usize = 8;

// The reserve `budget` leaves, open to pipelines a title thread waits for. With one permit left (2.9 GiB of commit) a
// worker's mesh pipelines held it for 6 s each, and dispatches whose own load takes 12 ms stood behind them: 4 and
// 12 s freezes. Not on AMD: not measured there.
const RESERVE: u64 = 2 << 30;

thread_local! {
    static AWAITED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `make` on a title thread that waits for what it makes.
pub(super) fn awaited_here(make: impl FnOnce()) {
    AWAITED.set(true);
    make();
    AWAITED.set(false);
}

// Use both physical and Windows commit headroom. Allow roughly 512 MiB
// per concurrent compile after a 2 GiB reserve. Always let one job finish,
// even if available memory never recovers until the queue drains.
fn budget(available: Option<u64>) -> usize {
    available.map_or(8, |bytes| {
        (bytes.saturating_sub(RESERVE) / (512 << 20)).clamp(1, MAX_IN_FLIGHT as u64) as usize
    })
}

struct State {
    active: usize,
    limit: usize,
    awaited: usize,
    sampled: Option<Instant>,
}

impl State {
    fn admits(&self) -> bool {
        self.active < self.limit
            || (self.active < self.awaited && (AWAITED.get() || super::inherit::awaited()))
    }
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
                awaited: 0,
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
        reserve: u64,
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
                state.awaited = budget(free.map(|bytes| bytes + reserve)).min(ceiling);
                state.sampled = Some(Instant::now());
            }
            if state.admits() {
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

pub(super) fn driver() -> Permit<'static> {
    let (ceiling, reserve) = if super::make::amd_host() {
        (AMD_CALLS, 0)
    } else {
        (MAX_IN_FLIGHT, RESERVE)
    };
    DRIVER.enter("driver", ceiling, reserve, super::make::available_for_compile)
}

// Separate from driver calls so waiting for a translation can never
// consume the last driver permit or block completion of that translation.
pub(super) fn translation() -> Permit<'static> {
    static TRANSLATE: Gate = Gate::new();
    TRANSLATE.enter(
        "translation",
        MAX_IN_FLIGHT,
        if super::make::amd_host() { 0 } else { RESERVE },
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
        drop(gate.enter("test", 8, 0, || Some(0)));
        let mut state = gate.state.lock().unwrap();
        assert_eq!(state.limit, 1);
        state.sampled = None;
        drop(state);
        drop(gate.enter("test", 8, 0, || Some(32 << 30)));
        assert_eq!(gate.state.lock().unwrap().limit, 8);
    }

    #[test]
    fn an_awaited_pipeline_may_use_the_reserve_but_never_passes_the_ceiling() {
        let admits = |ceiling, reserve, free: u64| {
            let gate = Gate::new();
            let _worker = gate.enter("test", ceiling, reserve, || Some(free));
            let mut admitted = [gate.state.lock().unwrap().admits(), false];
            awaited_here(|| admitted[1] = gate.state.lock().unwrap().admits());
            admitted
        };
        assert_eq!(admits(8, RESERVE, 1 << 30), [false, true]);
        assert_eq!(admits(8, 0, 1 << 30), [false, false]);
        assert_eq!(admits(1, RESERVE, 1 << 30), [false, false]);
        assert_eq!(admits(8, RESERVE, 512 << 20), [false, false]);
    }

    #[test]
    fn driver_activity_reports_the_effective_limit_without_waiting() {
        let gate = Gate::new();
        assert_eq!(gate.activity(), "driver idle");
        let permit = gate.enter("test", 8, 0, || Some(4 << 30));
        assert_eq!(gate.activity(), "driver calls 1/4");
        drop(permit);
        assert_eq!(gate.activity(), "driver calls 0/4");
        let _busy = gate.state.lock().unwrap();
        assert_eq!(gate.activity(), "driver count unavailable");
    }

    #[test]
    fn twenty_four_workers_respect_the_driver_limit_and_drain() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let gate = Gate::new();
        let count = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let barrier = std::sync::Barrier::new(24);
        std::thread::scope(|s| {
            for _ in 0..24 {
                s.spawn(|| {
                    barrier.wait();
                    let _permit = gate.enter("test", AMD_CALLS, 0, || Some(64 << 30));
                    peak.fetch_max(count.fetch_add(1, SeqCst) + 1, SeqCst);
                    std::thread::sleep(Duration::from_millis(3));
                    count.fetch_sub(1, SeqCst);
                });
            }
        });
        assert!((1..=8).contains(&peak.load(SeqCst)));
        assert_eq!(gate.state.lock().unwrap().active, 0);
    }
}
