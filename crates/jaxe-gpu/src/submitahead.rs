//! Launcher setting `JAXE_SUBMIT_AHEAD=1`: offloads the title's queue submissions and
//! subsequent queue `Signal`/`Wait` calls onto a dedicated layer thread
//! (`jaxe-submit-ahead`), preserving strict call order while letting the
//! title's `ExecuteCommandLists` return as soon as host-side command lists are
//! detached.
//!
//! Ported from LarpCity PR #5706 (`JAXE_SUBMIT_AHEAD`, GPL-3.0-or-later) and
//! adapted via iceboerg00/larp-amd to ZonX 539c2dc (waiting list,
//! `Releaser::Queue` pass accounting).
//!
//! What runs where:
//! - On the title's thread, at `ExecuteCommandLists`: what touches the title's
//!   lists (`crate::list::detach`, `detach_parts` from the first list cut at a
//!   memory-value wait, and frame-generation's note of an upscaler dispatch).
//!   The title may reset its lists immediately once the call returns: the
//!   detached host sides (`crate::list::Detached`: its `HostList`, upload
//!   memory and draw state) are owned by the queued call, exactly as with a
//!   submission a waiting queue holds (`Held::Run`, "the title may reset the
//!   list meanwhile").
//! - On `jaxe-submit-ahead`, in the order of the title's calls across all
//!   queues: submission preparation and host `ExecuteCommandLists`
//!   (`crate::queue::Ahead::run`), plus any queue `Signal` or `Wait` made while
//!   queued calls are still pending.
//!
//! Drain points ([`drain`]) where the title thread waits until every call
//! queued so far has executed: `PresentX`, final queue `Release`, blocking
//! `SetEventOnCompletion` with no event handle, and a null-queue
//! `ExecuteCommandLists`. (Upstream also drains on queue `Suspend`; this tree
//! has no queue suspend method, so there is no such drain point here.)
//! Fences still signal when their flights land after the worker submits them,
//! so title fence waits remain ordered.
//!
//! Lease lifetimes are thread-independent: [`keep_small`](crate::host)'s
//! `(lease, list)` holds and `Deferred::copies_held` travel with the
//! detached lists and are kept until the flight the worker's `execute_late`
//! starts lands, whichever thread started it. `cardzones::frame()` runs on
//! the title's present after the present drain, so no detached list can race
//! it.
//!
//! Disabled automatically when `JAXE_GPU_TIMING` is enabled (no late flights).
//! Logs a periodic summary line alongside the frame line ([`line`]).

use crate::queue_trace;
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Instant;

/// Maximum queued calls before the title thread waits for room (counted).
const MOST_QUEUED: usize = 64;

/// Whether an opt-in switch value enables the feature (`1`, `on`, `true`).
fn opted_value(v: &str) -> bool {
    let v = v.trim();
    v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true")
}

/// Unset follows parallel submission. An explicit setting wins.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !std::env::var("JAXE_SUBMIT_AHEAD").map_or_else(
            |_| jaxe_core::config::frame_feature("JAXE_PARALLEL_SUBMIT"),
            |v| opted_value(&v),
        ) {
            return false;
        }
        if !crate::host::late() {
            tracing::warn!("submit ahead (JAXE_SUBMIT_AHEAD): requires late submission, and JAXE_GPU_TIMING is set; off");
            return false;
        }
        tracing::info!(
            "submit ahead (JAXE_SUBMIT_AHEAD=1): title queue calls run in order on jaxe-submit-ahead; \
             ExecuteCommandLists returns once host lists are detached"
        );
        true
    })
}

/// A call queued for `jaxe-submit-ahead`.
enum Work {
    /// A detached title submission.
    Lists(crate::queue::Ahead),
    /// A queue `Signal` or `Wait`.
    Call(Box<dyn FnOnce() + Send>),
}

/// Pending calls in FIFO order, plus monotonic pushed/done counters.
struct Line {
    queue: VecDeque<(Work, Instant)>,
    pushed: u64,
    done: u64,
    // Drain snapshots are monotonic under LINE. Equal targets share a wake.
    drains: VecDeque<u64>,
    room: usize,
}

impl Line {
    fn drain_target(&mut self, target: u64) {
        if self.drains.back() != Some(&target) {
            self.drains.push_back(target);
        }
    }

    fn should_wake(&mut self) -> bool {
        let reached = self.drains.front().is_some_and(|&n| n <= self.done);
        if reached {
            self.drains.pop_front();
        }
        reached || (self.room != 0 && self.queue.len() < MOST_QUEUED)
    }
}

static LINE: Mutex<Line> = Mutex::new(Line {
    queue: VecDeque::new(),
    pushed: 0,
    done: 0,
    drains: VecDeque::new(),
    room: 0,
});
/// Signalled when work is pushed to [`LINE`].
static GIVEN: Condvar = Condvar::new();
/// Signalled when the worker completes work (wakes drains and full-queue waiters).
static RAN: Condvar = Condvar::new();
/// Lock-free mirror of [`Line::pushed`] and [`Line::done`] for [`busy`] (updated under [`LINE`]).
static PUSHED: AtomicU64 = AtomicU64::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// True on the `jaxe-submit-ahead` worker thread.
    static WORKER: Cell<bool> = const { Cell::new(false) };
}

fn lock() -> std::sync::MutexGuard<'static, Line> {
    LINE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether any queued calls have not yet finished running. False when off.
pub(crate) fn busy() -> bool {
    on() && DONE.load(SeqCst) != PUSHED.load(SeqCst)
}

/// Reason the title thread drained the worker ([`drain`]).
#[derive(Clone, Copy)]
pub(crate) enum Drain {
    Present = 0,
    Fence = 1,
    Release = 2,
    Other = 3,
}

// Per-interval telemetry counters.
const CALLS: usize = 0;
const LISTS: usize = 1;
const OTHER: usize = 2;
const TAKE_US: usize = 3;
const RUN_US: usize = 4;
const DELAY_US: usize = 5;
const DELAY_MOST_US: usize = 6;
const QUEUED_MOST: usize = 7;
const FULL: usize = 8;
const FULL_US: usize = 9;
const RUNS: usize = 10;
/// Drains that waited, and their microseconds, by [`Drain`] (2 slots each).
const DRAINS: usize = 11;
/// Runs begun more than [`LATE_US`] after enqueue.
const LATE: usize = DRAINS + 8;
const N: usize = LATE + 1;

/// Threshold (8 ms, half a 60 FPS frame) past which a queued run is counted late ([`LATE`]).
const LATE_US: u64 = 8_000;

static STATS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

fn add(i: usize, n: u64) {
    STATS[i].fetch_add(n, Relaxed);
}

/// Spawns `jaxe-submit-ahead` once; returns false if spawning failed (calls run inline).
pub(crate) fn started() -> bool {
    static STARTED: OnceLock<bool> = OnceLock::new();
    *STARTED.get_or_init(|| match std::thread::Builder::new().name("jaxe-submit-ahead".into()).spawn(worker) {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!(error = %e, "submit ahead (JAXE_SUBMIT_AHEAD): failed to spawn worker thread; running inline");
            false
        }
    })
}

/// Enqueues `work` in FIFO order behind previously queued calls.
fn push(work: Work) {
    if !started() {
        run(work, Vec::new());
        return;
    }
    let mut line = lock();
    if line.queue.len() >= MOST_QUEUED {
        let began = Instant::now();
        line.room += 1;
        while line.queue.len() >= MOST_QUEUED {
            line = RAN.wait(line).unwrap_or_else(|e| e.into_inner());
        }
        line.room -= 1;
        queue_trace::elapsed("queue_full", began, 0);
        add(FULL, 1);
        add(FULL_US, began.elapsed().as_micros() as u64);
    }
    #[cfg(feature = "diagnostics")]
    let _enqueue = if matches!(&work, Work::Lists(_)) {
        crate::mip_trace::span(crate::mip_trace::Kind::Enqueue, line.pushed + 1)
    } else {
        None
    };
    let signal = line.queue.is_empty() || !crate::native_trials::options().submit;
    let at = Instant::now();
    line.queue.push_back((work, at));
    line.pushed += 1;
    #[cfg(feature = "bench")]
    let sequence = line.pushed;
    queue_trace::enqueue(at, line.pushed);
    PUSHED.store(line.pushed, SeqCst);
    STATS[QUEUED_MOST].fetch_max(line.queue.len() as u64, Relaxed);
    drop(line);
    if signal { GIVEN.notify_one(); }
    // Sample after releasing the FIFO lock. The timestamp is the actual push.
    #[cfg(feature = "bench")]
    crate::producer_trace::emit("enqueue", at, 0, sequence, true);
}

/// Enqueues a detached title submission (taken starting at `began`).
pub(crate) fn push_lists(ahead: crate::queue::Ahead, began: Instant) {
    add(CALLS, 1);
    add(LISTS, ahead.lists() as u64);
    push(Work::Lists(ahead));
    add(TAKE_US, began.elapsed().as_micros() as u64);
}

/// Enqueues a queue `Signal` or `Wait` behind pending calls ([`busy`]).
pub(crate) fn push_call(call: impl FnOnce() + Send + 'static) {
    add(OTHER, 1);
    push(Work::Call(Box::new(call)));
}

/// Waits until every call enqueued before this point has run.
/// No-op on the worker thread itself or when the switch is off.
pub(crate) fn drain(why: Drain) {
    if !busy() || WORKER.get() {
        return;
    }
    wait_all(why);
}

static BLOCKED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
fn wait_all(why: Drain) {
    let began = Instant::now();
    let mut line = lock();
    let target = line.pushed;
    if line.done >= target {
        return;
    }
    // Always track a waiting target, even during startup before trial selection.
    line.drain_target(target);
    BLOCKED.fetch_add(1, Relaxed);
    while line.done < target {
        line = RAN.wait(line).unwrap_or_else(|e| e.into_inner());
    }
    BLOCKED.fetch_sub(1, Relaxed);
    drop(line);
    let site = match why {
        Drain::Present => "present_drain",
        Drain::Fence => "fence_drain",
        Drain::Release => "release_drain",
        Drain::Other => "other_drain",
    };
    queue_trace::elapsed(site, began, target);
    add(DRAINS + 2 * why as usize, 1);
    add(
        DRAINS + 2 * why as usize + 1,
        began.elapsed().as_micros() as u64,
    );
}

fn run(work: Work, inputs: Vec<crate::host::CardInputs>) {
    match work {
        Work::Lists(ahead) => ahead.run(inputs),
        Work::Call(call) => call(),
    }
}

fn dequeue() -> (Work, Instant) {
    let mut line = lock();
    loop {
        if let Some(entry) = line.queue.pop_front() {
            return entry;
        }
        line = GIVEN.wait(line).unwrap_or_else(|e| e.into_inner());
    }
}

type Prepared = (Work, Instant, Vec<crate::host::CardInputs>);

fn prepare_one((work, at): (Work, Instant)) -> Prepared {
    let start = queue_trace::begin();
    let inputs = match &work {
        Work::Lists(ahead) => ahead.prepare(),
        Work::Call(_) => Vec::new(),
    };
    if let Some(start) = start {
        queue_trace::elapsed("prepare_lists", start, 0);
    }
    (work, at, inputs)
}

// A rendezvous gives exactly one batch of lookahead. Neither popping nor
// handing over an entry counts as completion for drain, Release or Present.
fn preparer() -> Option<std::sync::mpsc::Receiver<Prepared>> {
    static ON: OnceLock<bool> = OnceLock::new();
    if !crate::perf_flags::automatic(&ON, "JAXE_PREPARE_AHEAD") {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(0);
    std::thread::Builder::new().name("jaxe-prepare".into()).spawn(move || {
        WORKER.set(true);
        crate::host::frame_thread();
        while tx.send(prepare_one(dequeue())).is_ok() {}
    }).map_err(|e| tracing::warn!(%e, "using single submission worker")).ok()?;
    Some(rx)
}

/// Worker loop for `jaxe-submit-ahead`: executes queued calls in strict FIFO order.
fn worker() {
    WORKER.set(true);
    crate::host::frame_thread();
    crate::perf_flags::submit_priority();
    let prepared = preparer();
    loop {
        let receiving = queue_trace::begin();
        let (work, at, inputs) = if let Some(rx) = &prepared {
            rx.recv().unwrap_or_else(|_| crate::host::fail(format_args!("preparation worker stopped")))
        } else {
            let (work, at) = dequeue();
            (work, at, Vec::new())
        };
        #[cfg(feature = "diagnostics")]
        let _worker = if matches!(&work, Work::Lists(_)) {
            crate::mip_trace::span(crate::mip_trace::Kind::Worker, DONE.load(SeqCst) + 1)
        } else {
            None
        };
        let delay = at.elapsed().as_micros() as u64;
        if let Some(start) = receiving {
            let seq = DONE.load(Relaxed) + 1;
            let end = Instant::now();
            // Separate lack of queued input from preparation and worker wakeup.
            queue_trace::span("await_enqueue", start, at, seq);
            queue_trace::span("receive", start.max(at), end, seq);
        }
        add(RUNS, 1);
        add(DELAY_US, delay);
        STATS[DELAY_MOST_US].fetch_max(delay, Relaxed);
        if delay > LATE_US {
            add(LATE, 1);
        }
        let began = Instant::now();
        // A caller draining command lists should not queue behind unrelated
        // normal-priority tasks. Keep FIFO order and restore the worker priority.
        use windows::Win32::System::Threading::{
            GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY,
            THREAD_PRIORITY_ABOVE_NORMAL,
        };
        let boosted = if crate::frame_work::enabled() && BLOCKED.load(Relaxed) != 0 {
            // SAFETY: this is the current submission thread, never a borrowed handle.
            unsafe {
                let t = GetCurrentThread();
                let priority = GetThreadPriority(t);
                if priority < THREAD_PRIORITY_ABOVE_NORMAL.0
                    && SetThreadPriority(t, THREAD_PRIORITY_ABOVE_NORMAL).is_ok()
                {
                    crate::frame_work::note(crate::frame_work::Urgent);
                    Some(priority)
                } else {
                    None
                }
            }
        } else {
            None
        };
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(work, inputs))).is_err() {
            // Mirror the title-thread FFI boundary where unwinding is impossible.
            tracing::error!(
                "submit ahead (JAXE_SUBMIT_AHEAD): a queued title call panicked on jaxe-submit-ahead; aborting"
            );
            std::process::abort();
        }
        if let Some(old) = boosted {
            // SAFETY: restore the priority read on this thread before the job.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(old));
            }
        }
        add(RUN_US, began.elapsed().as_micros() as u64);
        if let Some(end) = queue_trace::begin() {
            queue_trace::span("worker_run", began, end, DONE.load(Relaxed) + 1);
        }
        let wake = {
            let mut line = lock();
            line.done += 1;
            DONE.store(line.done, SeqCst);
            line.should_wake() || !crate::native_trials::options().submit
        };
        if wake {
            if let Some(now) = queue_trace::begin()
                && BLOCKED.load(Relaxed) != 0
            {
                queue_trace::completion(now, DONE.load(Relaxed));
            }
            RAN.notify_all();
        } else if BLOCKED.load(Relaxed) != 0 {
            crate::native_trials::WAKE_SAVED.fetch_add(1, Relaxed);
        }
    }
}

/// Logs per-frame `JAXE_SUBMIT_AHEAD` telemetry alongside the periodic frame line.
pub(crate) fn line(frames: f64) {
    if !on() || frames <= 0.0 {
        return;
    }
    let s: [u64; N] = std::array::from_fn(|i| STATS[i].swap(0, Relaxed));
    let per = |v: u64| v as f64 / frames;
    let ms = |us: u64| us as f64 / 1e3 / frames;
    let runs = s[RUNS].max(1);
    let drain = |d: Drain| {
        (
            per(s[DRAINS + 2 * d as usize]),
            ms(s[DRAINS + 2 * d as usize + 1]),
        )
    };
    let (present, fence, release, other) = (
        drain(Drain::Present),
        drain(Drain::Fence),
        drain(Drain::Release),
        drain(Drain::Other),
    );
    tracing::info!(
        "submit ahead (JAXE_SUBMIT_AHEAD), a frame over {frames:.0} frames: {:.1} title submissions ({:.1} lists) \
         and {:.1} signals and waits behind them; on the title's threads {:.3} ms taking the lists, {:.3} ms waiting \
         at present ({:.1}), {:.3} at a fence ({:.1}), {:.3} at queue release ({:.1}), {:.3} elsewhere ({:.1}), \
         {:.3} for room in a full line ({:.1}); on jaxe-submit-ahead {:.3} ms running them, begun {:.3} ms after \
         enqueue on average and {:.3} at most, {} runs over 8 ms late; at most {} calls waiting",
        per(s[CALLS]),
        per(s[LISTS]),
        per(s[OTHER]),
        ms(s[TAKE_US]),
        present.1,
        present.0,
        fence.1,
        fence.0,
        release.1,
        release.0,
        other.1,
        other.0,
        ms(s[FULL_US]),
        per(s[FULL]),
        ms(s[RUN_US]),
        s[DELAY_US] as f64 / 1e3 / runs as f64,
        s[DELAY_MOST_US] as f64 / 1e3,
        s[LATE],
        s[QUEUED_MOST],
    );
}

#[cfg(test)]
mod tests {
    use super::{Drain, Work, opted_value, push, wait_all};
    use std::sync::{Arc, Mutex};

    #[test]
    fn opt_in_parsing_accepts_expected_values() {
        assert!(opted_value("1"));
        assert!(opted_value(" 1 "));
        assert!(opted_value("on"));
        assert!(opted_value("ON"));
        assert!(opted_value("true"));
        assert!(!opted_value("0"));
        assert!(!opted_value("off"));
        assert!(!opted_value("false"));
        assert!(!opted_value(""));
        assert!(!opted_value("2"));
    }

    #[test]
    fn wake_at_each_distinct_snapshot_and_when_a_full_queue_has_space() {
        let mut line = super::Line {
            queue: Default::default(), pushed: 9, done: 0,
            drains: Default::default(), room: 0,
        };
        for target in [4, 4, 7] { line.drain_target(target); }
        for n in 1..=9 {
            line.done = n;
            assert_eq!(line.should_wake(), matches!(n, 4 | 7));
        }
        line.room = 1;
        assert!(line.should_wake());
        line.queue.extend((0..super::MOST_QUEUED).map(|_| {
            (Work::Call(Box::new(|| {})), std::time::Instant::now())
        }));
        assert!(!line.should_wake());
        line.queue.pop_front();
        assert!(line.should_wake());
    }

    #[test]
    #[ignore = "isolated native submission worker"]
    fn native_submission_drains_wait_for_their_own_snapshot() {
        crate::native_trials::start();
        assert!(crate::native_trials::options().submit);
        let (release, stalled) = std::sync::mpsc::channel();
        push(Work::Call(Box::new(move || stalled.recv().unwrap())));
        let (release2, stalled2) = std::sync::mpsc::channel();
        let before = super::lock().pushed;
        let (ack, done) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            wait_all(Drain::Other);
            ack.send(()).unwrap();
        });
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while super::lock().drains.front() != Some(&before) {
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
        push(Work::Call(Box::new(move || stalled2.recv().unwrap())));
        release.send(()).unwrap();
        done.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        release2.send(()).unwrap();
        waiter.join().unwrap();
        wait_all(Drain::Other);
        calls_run_in_order_and_a_drain_waits_for_them();
    }

    /// Calls run in strict FIFO order even past a full line, and `wait_all` waits for completion.
    #[test]
    fn calls_run_in_order_and_a_drain_waits_for_them() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        for i in 0..200u32 {
            let seen = Arc::clone(&seen);
            push(Work::Call(Box::new(move || {
                if i % 50 == 0 {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                seen.lock().unwrap().push(i);
            })));
        }
        wait_all(Drain::Other);
        assert_eq!(*seen.lock().unwrap(), (0..200).collect::<Vec<_>>());
    }
}
