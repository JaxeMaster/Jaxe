//! Optional diagnostic runs only. Count CPU cycles on the thread doing
//! the work. Neither blocked time nor the GPU is charged to that thread.
//! Samples are cumulative. Never store entity pointers or callback addresses.

use super::{Queue, Runtime, dispatch};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThread() -> *mut std::ffi::c_void;
    fn QueryThreadCycleTime(thread: *mut std::ffi::c_void, cycles: *mut u64) -> i32;
}

fn now() -> Option<u64> {
    let mut cycles = 0;
    // SAFETY: pseudo-handle for this thread and one writable u64.
    let ok = unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    (ok != 0).then_some(cycles)
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static FAILURES: AtomicU64 = AtomicU64::new(0);

pub(super) fn init() {
    if std::env::var("JAXE_FAST_SIM_TRACE").as_deref() == Ok("1") {
        tracing::info!("fast simulation: diagnostic cycle sampling enabled, exclude from scoring");
        ENABLED.store(true, Relaxed);
    }
}

pub(super) fn enabled() -> bool {
    ENABLED.load(Relaxed)
}

struct Counter {
    calls: AtomicU64,
    cycles: AtomicU64,
}

impl Counter {
    const fn new() -> Self {
        Self {
            calls: AtomicU64::new(0),
            cycles: AtomicU64::new(0),
        }
    }

    fn finish(&self, before: Option<u64>) {
        let after = now();
        if let Some(delta) = before.zip(after).and_then(|(a, b)| b.checked_sub(a)) {
            self.cycles.fetch_add(delta, Relaxed);
            self.calls.fetch_add(1, Relaxed);
        } else {
            FAILURES.fetch_add(1, Relaxed);
        }
    }

    fn snapshot(&self) -> (u64, u64) {
        (self.calls.load(Relaxed), self.cycles.load(Relaxed))
    }
}

// Vary the sampling interval to avoid locking onto a recurring batch or
// frame phase. The first call on each thread supplies a short-run sample.
fn sample(state: &'static std::thread::LocalKey<Cell<u32>>, mask: u32) -> bool {
    if !ENABLED.load(Relaxed) {
        return false;
    }
    state.with(|rng| {
        let old = rng.get();
        let mut x = if old == 0 { 0x862b_40f3 } else { old };
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        rng.set(x);
        old == 0 || x & mask == 0
    })
}

pub(super) fn sample_batch() -> bool {
    thread_local! { static STATE: Cell<u32> = const { Cell::new(0) }; }
    sample(&STATE, 63)
}

static WORK: [Counter; 3] = [const { Counter::new() }; 3];
static CONTROL: Counter = Counter::new();

#[cfg(test)]
pub(super) fn worker_counts() -> [u64; 4] {
    [&WORK[0], &WORK[1], &WORK[2], &CONTROL].map(|c| c.snapshot().0)
}

// SAFETY: same ownership and lifetime as dispatch::claimed. Read the
// entity kind before the callback as it can release the entity.
pub(super) unsafe fn batch(rt: &Runtime, batch: &Queue) -> u32 {
    static BATCHES: AtomicU64 = AtomicU64::new(0);
    static FALLBACK: AtomicU64 = AtomicU64::new(0);
    CONTROL.finish(now());
    let next = unsafe {
        dispatch::claimed(rt, batch, |call| {
            let bin = match call.entity.add(0x30).read() {
                3 => &WORK[0],
                2 => &WORK[1],
                _ => &WORK[2],
            };
            let start = now();
            call.invoke();
            bin.finish(start);
        })
    };
    if next < batch.end {
        FALLBACK.fetch_add(u64::from(batch.end - next), Relaxed);
    }
    let batches = BATCHES.fetch_add(1, Relaxed) + 1;
    if batches == 1 || batches % 1024 == 0 {
        tracing::info!(
            batches, ped = ?WORK[0].snapshot(), vehicle = ?WORK[1].snapshot(),
            other = ?WORK[2].snapshot(), control = ?CONTROL.snapshot(),
            native_suffix_items = FALLBACK.load(Relaxed),
            failures = FAILURES.load(Relaxed),
            "fast simulation: worker samples (calls, thread cycles)"
        );
    }
    next
}

pub(super) struct Timer(Option<u64>);
static PREPARE: Counter = Counter::new();
static ASSIGN: Counter = Counter::new();

pub(super) fn assignment() -> Option<Timer> {
    thread_local! { static STATE: Cell<u32> = const { Cell::new(0) }; }
    sample(&STATE, 15).then(|| Timer(now()))
}

impl Timer {
    pub(super) fn prepared(self) -> Self {
        PREPARE.finish(self.0);
        Self(now())
    }

    pub(super) fn assigned(self) {
        static PASSES: AtomicU64 = AtomicU64::new(0);
        ASSIGN.finish(self.0);
        let passes = PASSES.fetch_add(1, Relaxed) + 1;
        if passes == 1 || passes % 128 == 0 {
            tracing::info!(
                passes, prepare = ?PREPARE.snapshot(), native = ?ASSIGN.snapshot(),
                failures = FAILURES.load(Relaxed),
                "fast simulation: assignment samples (calls, thread cycles)"
            );
        }
    }
}

#[test]
fn timing_an_assignment_counts_both_phases_and_handles_a_missing_clock() {
    let before = (PREPARE.snapshot().0, ASSIGN.snapshot().0);
    Timer(now()).prepared().assigned();
    assert!(PREPARE.snapshot().0 > before.0);
    assert!(ASSIGN.snapshot().0 > before.1);
    let empty = Counter::new();
    empty.finish(None);
    assert_eq!(empty.snapshot(), (0, 0));
}
