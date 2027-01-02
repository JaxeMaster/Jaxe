//! Command queues. Submitted lists run on the host GPU and are waited for,
//! so fence signals complete at once.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::object::{self, E_INVALIDARG, HRESULT, Iid, Object, QUEUE, S_OK, Table, This, guid};
use crate::resource::PAGEABLE_IIDS;

const QUEUE_IIDS: [Iid; 4] = [
    guid(
        0x0ec870a6,
        0x5d7e,
        0x4c22,
        [0x8c, 0xfc, 0x5b, 0xaa, 0xe0, 0x76, 0x16, 0xed],
    ),
    PAGEABLE_IIDS[0],
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct QueueDesc {
    kind: u32,
    priority: i32,
    flags: u32,
    nodes: u32,
}

/// The title reads the list type right after the header.
#[repr(C)]
struct Queue {
    object: Object,
    kind: u32,
    desc: QueueDesc,
    /// What the queue was given after a wait for a fence that had not been
    /// reached, in order; it runs when the fence gets there.
    held: std::sync::Mutex<Vec<Held>>,
    /// A submission held back to be merged with the next one on this queue
    /// ([`flush_pending`], `JAXE_MERGE_SUBMISSIONS`): the lists' host sides,
    /// their order, the host queue they go to, when they were held, and how
    /// many title submissions were merged into it.
    pending: std::sync::Mutex<Option<Pending>>,
}

/// A submission held back for merging with the next on the same queue.
struct Pending {
    taken: Vec<crate::list::Detached>,
    order: Vec<usize>,
    host_queue: usize,
    at: std::time::Instant,
    /// How many title ExecuteCommandLists calls were merged into this.
    merged: u32,
}

/// `JAXE_MERGE_SUBMISSIONS=0` turns the merging of consecutive one-list
/// submissions on the same queue off (on by default).
fn merge_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("JAXE_MERGE_SUBMISSIONS")
            .is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false" | "no"))
    })
}

/// How long a held submission may wait for the next one to merge with.
/// `JAXE_MERGE_WINDOW_US` overrides the default of 30 microseconds.
fn merge_window() -> std::time::Duration {
    static WINDOW: std::sync::OnceLock<std::time::Duration> = std::sync::OnceLock::new();
    *WINDOW.get_or_init(|| {
        let us = std::env::var("JAXE_MERGE_WINDOW_US")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(30)
            .min(100_000);
        std::time::Duration::from_micros(us)
    })
}

/// `JAXE_MERGE_CUT_FIRST=0` keeps the first (wait-free) part of a cut
/// submission out of the pending merge buffer, as before (on by default:
/// all flush points already order it against the held tail).
fn merge_cut_first() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("JAXE_MERGE_CUT_FIRST")
            .is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false" | "no"))
    })
}

/// Submissions held for merging, and how many title submissions they merged,
/// since the last frame-rate line.
static MERGE_HELD: AtomicU64 = AtomicU64::new(0);
static MERGE_MERGED: AtomicU64 = AtomicU64::new(0);
static MERGE_FLUSHED: AtomicU64 = AtomicU64::new(0);
/// How often the merge window expired without a merge (the next submission
/// came too late, or a flush forced it out).
static MERGE_EXPIRED: AtomicU64 = AtomicU64::new(0);

/// `JAXE_SUBMIT_STATS=1`: detailed submission/merge diagnostics counters.
fn submit_stats_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("JAXE_SUBMIT_STATS").is_ok_and(|v| {
            matches!(v.trim(), "1" | "on" | "true" | "yes")
        })
    })
}

/// Detailed submission counters, gated by [`submit_stats_on`].
/// Since the last frame-rate line:
///   0: total submit_cut calls (title ExecuteCommandLists reaching the queue)
///   1: submissions merged into an existing pending
///   2: new pending created (could not merge with existing)
///   3: submissions that went the unmergeable path (had cuts, or merging off)
///   4: pending flushed before a signal
///   5: pending flushed before a wait
///   6: pending flushed at a present
///   7: pending flushed because next submission could not merge with it
///   8: cut submissions whose first (wait-free) part entered pending/merged
static SUBMIT_STATS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// For the frame-rate line: detailed submission counters since the last
/// one, zeroed. Only populated when `JAXE_SUBMIT_STATS=1`.
pub(crate) fn submit_stats() -> [u64; 9] {
    SUBMIT_STATS.each_ref().map(|c| c.swap(0, Ordering::Relaxed))
}

/// Why a pending submission is being flushed (for the submit-stats counters).
#[derive(Clone, Copy)]
enum FlushWhy {
    /// The next submission on this queue could not merge with it.
    NewSubmission,
    /// A signal is being made on this queue.
    Signal,
    /// A wait is being placed on this queue.
    Wait,
    /// A present is flushing all queues.
    Present,
    /// Released from held (a fence was reached).
    Released,
}

impl FlushWhy {
    /// Index into `SUBMIT_STATS` for this flush reason.
    fn index(self) -> usize {
        match self {
            FlushWhy::Signal => 4,
            FlushWhy::Wait => 5,
            FlushWhy::Present => 6,
            FlushWhy::NewSubmission | FlushWhy::Released => 7,
        }
    }
}

/// Sends a queue's held-back submission (`pending`) to the host, if it has
/// one. Called before anything that must come after it (a signal, a wait, a
/// present, a submission that cannot merge with it).
fn flush_pending(this: This) {
    flush_pending_why(this, FlushWhy::Released);
}

fn flush_pending_why(this: This, why: FlushWhy) {
    if !merge_on() || this.is_null() {
        return;
    }
    if let Some(p) = take_pending(&queue(this).pending, &PENDING_QUEUES, this as usize) {
        flush_taken(p, why);
    }
}

// submit_cut publishes a batch under pending, then the registry. Use that
// same order here, and keep the slot locked until its old listing is gone.
// Otherwise a replacement can inherit the old listing and then lose it.
fn take_pending<T>(
    slot: &std::sync::Mutex<Option<T>>,
    registry: &std::sync::Mutex<Vec<usize>>,
    address: usize,
) -> Option<T> {
    let mut slot = lock(slot);
    let batch = slot.take()?;
    lock(registry).retain(|&q| q != address);
    Some(batch)
}

#[test]
fn pending_flush_unlists_only_the_taken_batch() {
    use std::sync::Mutex;
    let slot = Mutex::new(Some(10));
    let registry = Mutex::new(vec![1, 2]);
    assert_eq!(take_pending(&slot, &registry, 1), Some(10));
    assert_eq!(*lock(&registry), vec![2]);
    assert_eq!(take_pending(&slot, &registry, 1), None);
    *lock(&slot) = Some(20);
    lock(&registry).push(1);
    assert_eq!(take_pending(&slot, &registry, 1), Some(20));
    assert_eq!(*lock(&registry), vec![2]);
}

/// Runs a pending submission already taken off its queue.
fn flush_taken(p: Pending, why: FlushWhy) {
    MERGE_FLUSHED.fetch_add(1, Ordering::Relaxed);
    if submit_stats_on() {
        SUBMIT_STATS[why.index()].fetch_add(1, Ordering::Relaxed);
    }
    if p.merged > 1 {
        MERGE_MERGED.fetch_add(p.merged as u64, Ordering::Relaxed);
    }
    if p.merged == 1 && p.at.elapsed() >= merge_window() {
        MERGE_EXPIRED.fetch_add(1, Ordering::Relaxed);
    }
    let Some(host) = crate::host::host() else {
        crate::list::recycle(p.taken, &p.order);
        return;
    };
    if crate::host::late() {
        host.execute_late(p.taken, p.order, p.host_queue, [0; 2]);
    } else {
        let runs: Vec<&crate::host::HostList> = p.order.iter().map(|&i| p.taken[i].host()).collect();
        host.execute(&runs);
        crate::list::recycle(p.taken, &p.order);
    }
}

/// Flushes every queue's held-back submission. Called at a present.
fn flush_all_pending() {
    if !merge_on() {
        return;
    }
    // Pending queues are tracked in PENDING_QUEUES; flush each. A queue is
    // taken off that list (with RELEASING held) when it is freed, so every
    // address here is a live queue.
    let pend = lock(&PENDING_QUEUES).clone();
    for &q in pend.iter() {
        // Take the pending submission while RELEASING is held and the queue is still listed: a queue
        // freed since the clone (release() unlists it under RELEASING) is skipped, never touched.
        let p = {
            let _one = releasing(Releaser::Present);
            // RELEASING keeps a listed queue alive through take_pending.
            // Drop the registry guard before waiting for its pending slot.
            if !lock(&PENDING_QUEUES).contains(&q) {
                continue;
            }
            take_pending(&queue(q as This).pending, &PENDING_QUEUES, q)
        };
        if let Some(p) = p {
            flush_taken(p, FlushWhy::Present);
        }
    }
}

/// The queues that hold a pending submission (their addresses), so a
/// present can flush them all.
static PENDING_QUEUES: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());
const _: () = assert!(std::mem::offset_of!(Queue, kind) == 0x10);

/// One thing a waiting queue holds back.
enum Held {
    /// The queue keeps the fence alive until it reaches the value.
    Wait(crate::fence::FenceRef, u64),
    /// A list of the next submission waits for a memory value.
    Value(crate::list::ValueWait),
    /// A submission: the lists' host sides, taken from the title's lists
    /// (which it may reset meanwhile), and the order they run in; and per
    /// host queue (`crate::queues`) the fence value from which the card has
    /// run what came before the bottom-of-pipe write that met a wait before
    /// it ([`value_met`]; 0: none).
    Run(Vec<crate::list::Detached>, Vec<usize>, [u64; 2]),
    /// A signal of the queue's, due after what it holds before it.
    Signal(crate::fence::FenceRef, u64),
}

/// The queues that hold something (their addresses). A queue is taken off
/// it and freed with this lock and [`RELEASING`] held ([`release`]): who
/// reads a queue through it holds one of the two.
static WAITING: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());
/// Fast-path mirror of `!WAITING.is_empty()`, always updated under [`WAITING`]
/// with `SeqCst` so an empty [`release_held`] returns with a single load instead of
/// locking [`WAITING`] (which is taken on every present).
static WAITING_NONEMPTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// One pass of [`release_held`] at a time. A queue's own submissions keep
/// their order without it: a pass holds the queue's `held` lock from
/// taking a submission off its front until the submission is sent, so a
/// second pass cannot send the one behind it first. What it orders is the
/// pass's last word, [`STANDS_AT_VALUE`]: each pass says whether a queue
/// is left standing at an unmet memory value, and with two passes at once
/// an older pass's "no" could land after a newer pass's "yes", and the
/// watcher ([`watch_values`]) would sleep while a queue stands at the gate.
/// It is held for the whole pass, waits for the card included, and is not
/// narrowed: every wait for the card inside a pass is also under the host's
/// submission lock (a submission sent or waited for, a settle for a value
/// wait), which any caller that could send work needs as well, so a
/// narrower lock would free no one to send. It also keeps a queue from
/// being freed while a pass reads it from its copy of [`WAITING`]
/// ([`release`]).
static RELEASING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Who waits to take [`RELEASING`] ([`RELEASE_WAITED`]'s places).
#[derive(Clone, Copy)]
pub(crate) enum Releaser {
    /// The title's queue calls: a submission, a wait, the release of a
    /// queue.
    Queue = 0,
    /// The title's present.
    Present = 1,
    /// A fence set at once by a signal (`crate::fence`): the title's
    /// signal on the fence, or a queue's that nothing holds back.
    Fence = 2,
    /// The thread that looks at the queues after a landing
    /// (`crate::host`).
    Helper = 3,
    /// The thread that watches the memory value a queue stands at
    /// ([`watch_values`]).
    Watcher = 4,
}

/// Since the last frame-rate line: microseconds spent waiting to take
/// [`RELEASING`], by [`Releaser`].
static RELEASE_WAITED: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// [`RELEASING`], taken for `by`, its wait counted.
fn releasing(by: Releaser) -> std::sync::MutexGuard<'static, ()> {
    let waiting = std::time::Instant::now();
    let one = lock(&RELEASING);
    RELEASE_WAITED[by as usize].fetch_add(waiting.elapsed().as_micros() as u64, Ordering::Relaxed);
    one
}

/// For the frame-rate line: [`RELEASE_WAITED`] since the last one, and
/// zeroed.
pub(crate) fn release_waited() -> [u64; 5] {
    RELEASE_WAITED
        .each_ref()
        .map(|w| w.swap(0, Ordering::Relaxed))
}

/// For the frame-rate line: the merge counters since the last one, zeroed:
/// `(held for merging, title submissions merged into a sent flight, flights
/// sent from the pending buffer, window expired without a merge)`.
pub(crate) fn merge_stats() -> [u64; 4] {
    [
        MERGE_HELD.swap(0, Ordering::Relaxed),
        MERGE_MERGED.swap(0, Ordering::Relaxed),
        MERGE_FLUSHED.swap(0, Ordering::Relaxed),
        MERGE_EXPIRED.swap(0, Ordering::Relaxed),
    ]
}

/// Whether a queue stands at a wait for a memory value that is not met
/// ([`release_held`] says so each time it has looked), and the word for the
/// thread that watches such memory ([`watch_values`]).
static STANDS_AT_VALUE: (std::sync::Mutex<bool>, std::sync::Condvar) =
    (std::sync::Mutex::new(false), std::sync::Condvar::new());

/// How often the memory of a value wait a queue stands at is read.
const VALUE_WATCH: std::time::Duration = std::time::Duration::from_micros(100);

// A CPU gate can be cleared again before release_held gets the queue.
// Consume only the observed front wait while its identity is protected.
// A real memory hit supplies no extra GPU fence dependency (see value_met).
fn observe_gate(held: &mut Vec<Held>) -> bool {
    let Some(Held::Value(wait)) = held.first() else {
        return false;
    };
    let Some(value) = wait.now() else {
        // Leave the normal unreadable-memory policy to release_held.
        return true;
    };
    if !wait.holds_for(value) {
        return false;
    }
    held.remove(0);
    true
}

#[test]
fn observed_gate_does_not_rearm_or_consume_the_next_wait() {
    let mut word = 0u32;
    let gate = crate::list::ValueWait::test_gate(&word);
    let mut held = vec![Held::Value(gate), Held::Value(gate), Held::Run(vec![], vec![], [3, 5])];
    assert!(!observe_gate(&mut held));
    word = 1;
    std::hint::black_box(&word);
    assert!(observe_gate(&mut held));
    word = 0;
    std::hint::black_box(&word);
    assert!(!observe_gate(&mut held));
    assert!(matches!(held.as_slice(), [Held::Value(_), Held::Run(_, _, [3, 5])]));
}

/// The thread that reads the memory value a queue stands at, while one
/// does, and has the queues looked at once it is met.
///
/// A queue's wait for a memory value is the card's on the console: the
/// card goes on when the value is there, whoever stored it. The title
/// stores one such value with its CPU, with no call of ours behind the
/// store: its CPU gate word, by a job that nothing on its CPU waits for.
/// Everything else that
/// looks at the queues is a call of the title's or a landing of ours
/// ([`release_held`]'s callers), and the title need not make one: its
/// render thread, in a synchronous texture read-back, submits and then
/// spins on its fence's memory, the signal of which the queue holds behind
/// the gate's wait. With the store after the last look, no frame followed
/// (five runs, the first frame of the world at a cap of
/// 60).
fn watch_values() {
    crate::host::frame_thread();
    loop {
        {
            let mut stands = lock(&STANDS_AT_VALUE.0);
            while !*stands {
                let _noted = crate::stall::doing(crate::stall::Doing::Idle, 0);
                stands = STANDS_AT_VALUE
                    .1
                    .wait(stands)
                    .unwrap_or_else(|e| e.into_inner());
            }
        }
        std::thread::sleep(VALUE_WATCH);
        // Without a wait for a lock a looker holds: it looks itself.
        let met = WAITING.try_lock().is_ok_and(|waiting| {
            let mut progress = false;
            for &q in waiting.iter() {
                // SAFETY: release needs WAITING before it can free the queue.
                let held = unsafe { &(*(q as *const Queue)).held };
                if let Ok(mut held) = held.try_lock() {
                    progress |= observe_gate(&mut held);
                }
            }
            progress
        });
        if met {
            static SEEN: AtomicU64 = AtomicU64::new(0);
            let seen = SEEN.fetch_add(1, Ordering::Relaxed) + 1;
            if seen <= 4 || seen.is_power_of_two() {
                tracing::debug!(
                    times = seen,
                    "queues: a memory value a queue stood at was stored with no call behind it; the queues are looked at"
                );
            }
            release_held(false, Releaser::Watcher);
        }
    }
}

/// Says whether a queue stands at an unmet wait for a memory value
/// ([`STANDS_AT_VALUE`]), and starts the thread that watches for it.
fn stands_at_value(stands: bool) {
    let mut now = lock(&STANDS_AT_VALUE.0);
    if *now == stands {
        return;
    }
    *now = stands;
    drop(now);
    if stands {
        static WATCHER: std::sync::Once = std::sync::Once::new();
        WATCHER.call_once(|| {
            if let Err(e) = std::thread::Builder::new().name("jaxe-value-wait".into()).spawn(watch_values) {
                tracing::warn!(error = %e, "queues: no thread to watch the memory values they wait for");
            }
        });
        STANDS_AT_VALUE.1.notify_one();
    }
}

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

// Queues wait for fences, and a list is cut into host lists at its waits
// for memory values (`crate::list::cut`): a queue runs a submission part by
// part ([`submit_cut`]), standing at each wait until the value is in
// memory, with everything recorded before the wait run and its
// bottom-of-pipe writes done, as on the console.
//
// Holding a submission whole made the title's queues wait for each other:
// a graphics submission was held for a value a compute list writes, and
// that compute list for a value an earlier list of the same graphics
// submission writes. Nothing moved until the present forced it, and the
// title reached its present only after waiting about 2.5 s, every frame
// (four runs: 2.4-2.9 s from the last submission to the present call,
// 13-32 ms before waits were honoured; the frame's main graphics
// submissions, 88 lists, ran forced, the compute lists before them).
// Held list by list a wait still held its whole list: the title's lists
// are chains of jobs, each behind a wait for a value another queue's list
// writes in the middle of its own chain (one frame: a compute
// list of 433 commands with 13 waits; graphics lists of the form "341
// dispatches, wait, draws"), so two lists each waited for a write behind
// the other's wait and only the present moved them, in the wrong order.
//
// A present runs what queues still hold: a wait is not kept across frames.

/// `JAXE_SUBMIT_AHEAD` (`crate::submitahead`): detached title submission sent on the layer thread.
/// Ported from LarpCity PR #5706 (GPL-3.0-or-later), adapted via larp-amd for ZonX.
pub(crate) struct Ahead {
    queue: usize,
    to: usize,
    head: Vec<(Vec<crate::list::Detached>, Vec<usize>)>,
    tail: crate::list::Parts,
    remaining: Option<std::sync::mpsc::Receiver<Ahead>>,
    lists: usize,
}

// SAFETY: detached host command lists are Send, and the queue stays live until `release`,
// which drains `submitahead` first.
unsafe impl Send for Ahead {}

impl Ahead {
    fn push(this: This, lists: &[This], began: std::time::Instant) {
        let cut = lists
            .iter()
            .position(|&l| crate::list::cut_list(l))
            .unwrap_or(lists.len());
        let to = crate::queues::for_kind(queue(this).kind);
        let mut head = Vec::new();
        if cut > 0 {
            let bounds = crate::host::sendprep::split_points(&lists[..cut]);
            let mut groups = bounds
                .windows(2)
                .map(|w| crate::list::detach(&lists[w[0]..w[1]]));
            static PARALLEL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if cut == lists.len()
                && bounds.len() > 2
                && *PARALLEL
                    .get_or_init(|| jaxe_core::config::frame_feature("JAXE_PARALLEL_SUBMIT"))
                && crate::submitahead::started()
            {
                // A single FIFO entry owns every group. No other queue call or
                // release_held can overtake its tail while it is being detached.
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                head.push(groups.next().unwrap());
                crate::dlssfg::submitted(lists);
                crate::submitahead::push_lists(
                    Ahead {
                        queue: this as usize,
                        to,
                        head,
                        tail: Vec::new(),
                        remaining: Some(rx),
                        lists: lists.len(),
                    },
                    began,
                );
                let rest = Ahead {
                    queue: this as usize,
                    to,
                    head: groups.collect(),
                    tail: Vec::new(),
                    remaining: None,
                    lists: 0,
                };
                if tx.send(rest).is_err() {
                    crate::host::fail(format_args!("submission worker stopped before tail"));
                }
                static FIRST: std::sync::Once = std::sync::Once::new();
                FIRST.call_once(|| tracing::info!("parallel preparation of submission tail"));
                return;
            }
            head.extend(groups);
        }
        let tail = if cut < lists.len() {
            crate::list::detach_parts(&lists[cut..])
        } else {
            Vec::new()
        };
        crate::dlssfg::submitted(lists);
        crate::submitahead::push_lists(
            Ahead {
                queue: this as usize,
                to,
                head,
                tail,
                remaining: None,
                lists: lists.len(),
            },
            began,
        );
    }

    pub(crate) fn lists(&self) -> usize {
        self.lists
    }

    pub(crate) fn prepare(&self) -> Vec<crate::host::CardInputs> {
        self.head.iter().map(|(lists, order)| {
            crate::host::prepare_card_inputs(lists, order)
        }).collect()
    }

    pub(crate) fn run(self, prepared: Vec<crate::host::CardInputs>) {
        let this = self.queue as This;
        let Some(host) = crate::host::host() else {
            return;
        };
        let immediate = lock(&queue(this).held).is_empty();
        let (now, mut behind) = if immediate {
            (self.head, Vec::new())
        } else {
            (Vec::new(), self.head)
        };
        let mut prepared = prepared.into_iter();
        for (taken, order) in now {
            host.execute_prepared(taken, order, self.to, [0; 2], prepared.next());
        }
        if let Some(rx) = self.remaining {
            let Ok(rest) = rx.recv() else {
                crate::host::fail(format_args!("submission tail preparation aborted"));
            };
            if immediate {
                for (taken, order) in rest.head {
                    host.execute_late(taken, order, self.to, [0; 2]);
                }
            } else {
                behind.extend(rest.head);
            }
        }
        let mut pushed = false;
        {
            let mut held = lock(&queue(this).held);
            for (taken, order) in behind {
                held.push(Held::Run(taken, order, [0; 2]));
                pushed = true;
            }
            for (waits, taken, order) in self.tail {
                held.extend(waits.into_iter().map(Held::Value));
                held.push(Held::Run(taken, order, [0; 2]));
                pushed = true;
            }
        }
        if pushed {
            waiting_add(this as usize);
        }
        release_held(false, Releaser::Queue);
    }
}

fn waiting_add(addr: usize) {
    let mut waiting = lock(&WAITING);
    if !waiting.contains(&addr) {
        waiting.push(addr);
    }
    WAITING_NONEMPTY.store(true, Ordering::SeqCst);
}

/// A submission to a queue whose lists are cut at their waits.
/// The lists before the first one that waits run at once if the queue
/// holds nothing; the rest goes behind what the queue holds, part by part
/// (`crate::list::detach_parts`): the waits of a part, then its host
/// lists. [`release_held`] runs the queue's line as far as the values are
/// there, now and whenever a submission has run.
fn submit_cut(this: This, lists: &[This]) {
    // With submit-ahead, the worker owns submission order. Bypass the
    // synchronous path's pending merge so it cannot delay an earlier list.
    if crate::submitahead::on() {
        let began = std::time::Instant::now();
        Ahead::push(this, lists, began);
        return;
    }

    let Some(host) = crate::host::host() else {
        return;
    };
    let stats = submit_stats_on();
    if stats {
        SUBMIT_STATS[0].fetch_add(1, Ordering::Relaxed);
    }
    let first = if lock(&queue(this).held).is_empty() {
        lists
            .iter()
            .position(|&l| crate::list::cut_list(l))
            .unwrap_or(lists.len())
    } else {
        0
    };
    #[cfg(feature = "diagnostics")]
    crate::capture::op(this as usize, || {
        let named: Vec<String> = lists
            .iter()
            .map(|&l| match crate::list::host_list(l) {
                Some(h) => format!("{:#x}", std::ptr::from_ref(h) as usize),
                None => format!("title {l:?}"),
            })
            .collect();
        format!(
            "SUBMIT queue kind {:?} held {} lists {named:?} (the first {first} go ahead, the rest part by part)",
            Some(queue(this).kind),
            first < lists.len()
        )
    });
    if first > 0 && crate::host::late() {
        // Sent to the card and not waited for: their host sides are taken
        // from the title's lists (which it may reset before they have run)
        // and come back, with their tables' slots, when they are settled.
        // (`JAXE_SEND_AS_PREPARED`: in groups, each once prepared.)
        let to = crate::queues::for_kind(queue(this).kind);
        // `JAXE_MERGE_SUBMISSIONS`: hold this submission back briefly to
        // merge it with the next one on this queue into one host
        // submission (one ExecuteCommandLists instead of two, cutting the
        // driver gap between them). With `JAXE_MERGE_CUT_FIRST` (on by
        // default) the first part of a cut submission merges too: every
        // flush point (signal, wait, present, non-mergeable submission,
        // held release) already orders it before what follows, and the
        // held tail is untouched below.
        if merge_on() && (first == lists.len() || merge_cut_first()) {
            let (taken, order) = crate::list::detach(&lists[..first]);
            if stats && first < lists.len() {
                SUBMIT_STATS[8].fetch_add(1, Ordering::Relaxed);
            }
            let mut pending = lock(&queue(this).pending);
            let mergeable = pending
                .as_ref()
                .is_some_and(|p| {
                    p.host_queue == to
                        && p.at.elapsed() < merge_window()
                        && p.taken.iter().all(|t| !t.host().ends_at_write())
                        && order.iter().all(|&i| !taken[i].host().ends_at_write())
                });
            if mergeable {
                // Append the new lists to the pending submission.
                let p = pending.as_mut().unwrap();
                let base = p.taken.len();
                p.taken.extend(taken);
                p.order.extend(order.into_iter().map(|i| i + base));
                p.merged += 1;
                MERGE_HELD.fetch_add(1, Ordering::Relaxed);
                if stats {
                    SUBMIT_STATS[1].fetch_add(1, Ordering::Relaxed);
                }
            } else {
                // Cannot merge: send the old pending first, then hold this one.
                // The pending lock stays held across the send: submissions on
                // one queue are ordered by it, and execute_late does not call
                // back into the queue.
                if let Some(old) = pending.take() {
                    lock(&PENDING_QUEUES).retain(|&q| q != this as usize);
                    MERGE_FLUSHED.fetch_add(1, Ordering::Relaxed);
                    if stats {
                        SUBMIT_STATS[7].fetch_add(1, Ordering::Relaxed);
                    }
                    if old.merged > 1 {
                        MERGE_MERGED.fetch_add(old.merged as u64, Ordering::Relaxed);
                    }
                    if old.merged == 1 && old.at.elapsed() >= merge_window() {
                        MERGE_EXPIRED.fetch_add(1, Ordering::Relaxed);
                    }
                    host.execute_late(old.taken, old.order, old.host_queue, [0; 2]);
                }
                *pending = Some(Pending {
                    taken,
                    order,
                    host_queue: to,
                    at: std::time::Instant::now(),
                    merged: 1,
                });
                if stats {
                    SUBMIT_STATS[2].fetch_add(1, Ordering::Relaxed);
                }
                let mut pq = lock(&PENDING_QUEUES);
                if !pq.contains(&(this as usize)) {
                    pq.push(this as usize);
                }
            }
        } else if !crate::host::sendprep::execute(host, &lists[..first], to, this as usize) {
            // Not mergeable (merging off, or `JAXE_MERGE_CUT_FIRST=0` with
            // cuts present): any pending must go first so ordering holds.
            if stats {
                SUBMIT_STATS[3].fetch_add(1, Ordering::Relaxed);
            }
            flush_pending_why(this, FlushWhy::NewSubmission);
            let (taken, order) = crate::list::detach(&lists[..first]);
            host.execute_late(taken, order, to, [0; 2]);
        }
    } else if first > 0 {
        let now: Vec<_> = lists[..first]
            .iter()
            .flat_map(|&l| crate::list::host_lists_of(l))
            .collect();
        host.execute(&now);
        // They have run: their descriptor tables' slots are free again, as
        // on the path without cuts ([`execute`]). This path replaced that
        // one without the call, so the lists that run at once kept their
        // slots until the title's reset and the ring ran out as before
        // (one run: 3,143 of 15,942 tables refused in one frame).
        crate::list::tables_done(&lists[..first]);
    }
    // An upscaler dispatch among them is the one the next present's frame
    // generation goes by, whether its list runs now or is held at a wait:
    // the present runs what the queues still hold before it shows anything.
    crate::dlssfg::submitted(lists);
    if first < lists.len() {
        let parts = crate::list::detach_parts(&lists[first..]);
        static SEEN: AtomicU64 = AtomicU64::new(0);
        if SEEN.fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::debug!(
                kind = queue(this).kind,
                lists = lists.len(),
                run_at_once = first,
                parts = parts.len(),
                waits = parts.iter().map(|p| p.0.len()).sum::<usize>(),
                "queues: a submission is given to its queue part by part (its lists wait for memory values)"
            );
        }
        {
            let mut held = lock(&queue(this).held);
            for (waits, taken, order) in parts {
                held.extend(waits.into_iter().map(Held::Value));
                held.push(Held::Run(taken, order, [0; 2]));
            }
        }
        waiting_add(this as usize);
    }
    // What ran may be what another queue waits for, and what was just
    // given to the queue may be free to run already.
    release_held(false, Releaser::Queue);
}

/// Adds `what()` to what the queue holds, if it holds anything (it waits
/// for a fence): whether it was added.
fn hold(this: This, what: impl FnOnce() -> Held) -> bool {
    if this.is_null() {
        return false;
    }
    let mut held = lock(&queue(this).held);
    if held.is_empty() {
        return false;
    }
    held.push(what());
    true
}

/// Runs what waiting queues hold as far as their fences have been reached
/// (`all`: all of it), each queue's in the order it was given. Called
/// where a fence may have moved: after a signal and after a submission (a
/// list's bottom-of-pipe write may be into a fence), never from inside
/// one. `by` says who calls, for the count of waits to take
/// [`RELEASING`].
pub(crate) fn release_held(all: bool, by: Releaser) {
    if !WAITING_NONEMPTY.load(Ordering::SeqCst) {
        return;
    }
    let _zones = crate::submitzones::enter(crate::submitzones::Place::Release);
    let _one = releasing(by);
    // Whether a queue is left standing at a memory value: the last pass
    // over the queues says (it moves nothing).
    let mut at_value;
    loop {
        at_value = false;
        let queues = lock(&WAITING).clone();
        let mut moved = false;
        for q in queues {
            // SAFETY: a live queue: one is freed and taken off the list
            // only with `RELEASING` held, which this pass holds
            // ([`release`]).
            let held = unsafe { &(*(q as *const Queue)).held };
            let mut held = lock(held);
            loop {
                let met = match held.first() {
                    None => break,
                    Some(&Held::Wait(ref fence, value))
                        if !all && crate::fence::value(fence.as_this()) < value =>
                    {
                        break;
                    }
                    Some(Held::Value(wait)) => match value_met(wait) {
                        None if !all => {
                            at_value = true;
                            break;
                        }
                        met => met,
                    },
                    Some(_) => None,
                };
                match held.remove(0) {
                    Held::Wait(..) => {}
                    Held::Value(wait) => {
                        // The part behind the wait goes behind the write
                        // that meets it, on whichever host queue.
                        if let Some(after) = met
                            && let Some(Held::Run(_, _, behind)) =
                                held.iter_mut().find(|h| matches!(h, Held::Run(..)))
                        {
                            for (b, a) in behind.iter_mut().zip(after) {
                                *b = (*b).max(a);
                            }
                        }
                        // Passed at a present without being met: what the
                        // queue stood at.
                        if all && met.is_none() {
                            static SEEN: AtomicU64 = AtomicU64::new(0);
                            if SEEN.fetch_add(1, Ordering::Relaxed) < 16 {
                                tracing::warn!(
                                    queue = format_args!("{q:#x}"),
                                    ?wait,
                                    "queues: a wait for a memory value was not met at a present; the queue runs on"
                                );
                            }
                        }
                    }
                    Held::Run(lists, order, after) => {
                        // Diagnostics: the fed heap's check names the
                        // lists a released part (`crate::heapfeed::Released`).
                        #[cfg(feature = "diagnostics")]
                        let _released = crate::heapfeed::Released::part();
                        #[cfg(feature = "diagnostics")]
                        crate::capture::op(q, || {
                            format!(
                                "RUN held submission of {} lists (forced {all})",
                                order.len()
                            )
                        });
                        // Diagnostics: the part behind this one stands at
                        // waits that are met already, so the two could have
                        // been one host submission (one wait for the card,
                        // each range shaders write compared once).
                        #[cfg(feature = "diagnostics")]
                        {
                            let waits = held
                                .iter()
                                .take_while(|h| matches!(h, Held::Value(_)))
                                .count();
                            if waits > 0
                                && matches!(held.get(waits), Some(Held::Run(..)))
                                && held[..waits]
                                    .iter()
                                    .all(|h| matches!(h, Held::Value(w) if w.met()))
                            {
                                crate::copystat::add(crate::copystat::C::PartsTogether, 1);
                            }
                        }
                        if crate::host::late()
                            && let Some(host) = crate::host::host()
                        {
                            // Not waited for: the host keeps the lists
                            // until they are settled.
                            // SAFETY: a live queue, as above.
                            let kind = unsafe { (*(q as *const Queue)).kind };
                            // A held-back submission on this queue goes first:
                            // it was submitted before anything now held.
                            flush_pending(q as This);
                            host.execute_late(lists, order, crate::queues::for_kind(kind), after);
                        } else {
                            let _ = after;
                            let ran = {
                                let runs: Vec<&crate::host::HostList> =
                                    order.iter().map(|&i| lists[i].host()).collect();
                                match crate::host::host() {
                                    Some(host) => {
                                        host.execute(&runs);
                                        true
                                    }
                                    None => false,
                                }
                            };
                            // They have run: their host lists are used again.
                            if ran {
                                crate::list::recycle(lists, &order);
                            }
                        }
                        if all {
                            #[cfg(feature = "diagnostics")]
                            crate::copystat::add(crate::copystat::C::Forced, 1);
                            static ONCE: AtomicBool = AtomicBool::new(false);
                            if !ONCE.swap(true, Ordering::Relaxed) {
                                tracing::warn!(
                                    "queues: a queue still held a submission at a present; its fence was not reached"
                                );
                            }
                        }
                    }
                    // Behind what was sent to the card and not waited
                    // for, if anything was.
                    Held::Signal(fence, value) => {
                        if !crate::host::late_signal(fence.as_this(), value) {
                            crate::fence::set(fence.as_this(), value);
                        }
                    }
                }
                moved = true;
            }
            if held.is_empty() {
                let mut waiting = lock(&WAITING);
                waiting.retain(|&w| w != q);
                WAITING_NONEMPTY.store(!waiting.is_empty(), Ordering::SeqCst);
            }
        }
        if !moved {
            break;
        }
    }
    stands_at_value(at_value);
}

/// What each waiting queue holds, for the stall report (`crate::stall`):
/// its kind, what it stands at with the value there now, and what is
/// behind that. A title thread that waits for a fence a queue holds a
/// signal of, before the present that would run the queue on, waits for
/// good (the title's synchronous texture read-back does, in three runs).
/// Looks without waiting: a lock found held is said.
pub(crate) fn held_report() -> Vec<String> {
    let Ok(waiting) = WAITING.try_lock() else {
        return vec!["queues: the list of waiting queues is locked".into()];
    };
    let mut lines = Vec::new();
    for &q in waiting.iter() {
        // SAFETY: a live queue: one is freed and taken off the list with the list locked ([`release`]).
        let queue = unsafe { &*(q as *const Queue) };
        let Ok(held) = queue.held.try_lock() else {
            lines.push(format!(
                "queue {q:#x} kind {}: what it holds is locked",
                queue.kind
            ));
            continue;
        };
        let stands = match held.first() {
            None => "nothing".to_string(),
            Some(&Held::Wait(ref fence, value)) => {
                format!(
                    "a wait for the fence {fence:#x} to reach {value} (now {})",
                    crate::fence::value(fence.as_this()),
                    fence = fence.addr()
                )
            }
            Some(Held::Value(wait)) => format!("{wait:?} (in memory now: {:?})", wait.now()),
            Some(Held::Run(_, order, _)) => format!("a submission of {} lists", order.len()),
            Some(&Held::Signal(ref fence, value)) => {
                format!("a signal of the fence {:#x} to {value}", fence.addr())
            }
        };
        let count = |f: fn(&Held) -> bool| held.iter().filter(|h| f(h)).count();
        let signals: Vec<String> = held
            .iter()
            .filter_map(|h| match h {
                &Held::Signal(ref fence, value) => Some(format!(
                    "{:#x} to {value} (now {})",
                    fence.addr(),
                    crate::fence::value(fence.as_this())
                )),
                _ => None,
            })
            .take(4)
            .collect();
        lines.push(format!(
            "queue {q:#x} kind {} stands at {stands}; behind it {} fence waits, {} value waits, {} submissions, {} signals {signals:?}",
            queue.kind,
            count(|h| matches!(h, Held::Wait(..))),
            count(|h| matches!(h, Held::Value(_))),
            count(|h| matches!(h, Held::Run(..))),
            count(|h| matches!(h, Held::Signal(..))),
        ));
    }
    lines
}

/// Whether a queue may pass `wait`: memory holds the value, or, with
/// submissions sent to the card without a wait (`crate::host::late`), it
/// will once those in the air have run. If it may, per host queue the
/// fence value from which the card has run what came before the
/// bottom-of-pipe write that meets it (0: none), which the part behind the
/// wait goes behind.
fn value_met(wait: &crate::list::ValueWait) -> Option<[u64; 2]> {
    if wait.met() {
        return Some([0; 2]);
    }
    if crate::host::late() {
        crate::host::late_met(wait)
    } else {
        None
    }
}

fn queue<'a>(this: This) -> &'a Queue {
    // SAFETY: called from queue methods only.
    unsafe { &*this.cast::<Queue>() }
}

pub(crate) extern "system" fn create(
    _: This,
    desc: *const QueueDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(&desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    tracing::debug!(?desc, "queues: command queue made");
    let queue = Box::new(Queue {
        object: if crate::device::newer() {
            Object::new(&NEWER_FUNCTIONS)
        } else {
            Object::new(&FUNCTIONS)
        },
        kind: desc.kind,
        desc,
        held: Default::default(),
        pending: Default::default(),
    });
    object::hand_out(QUEUE, queue, iid, &QUEUE_IIDS, out)
}

/// The console's queue description: an engine or pipe and a queue on it
/// in place of PC's priority and node mask.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct QueueDescX {
    kind: u32,
    flags: u32,
    engine_or_pipe: u32,
    queue: u32,
}

/// Device method `CreateCommandQueueX`. The host picks engines itself, so
/// the queue is created as on PC.
pub(crate) extern "system" fn create_x(
    this: This,
    desc: *const QueueDescX,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(&x) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    tracing::debug!(desc = ?x, "queues: console command queue made");
    let desc = QueueDesc {
        kind: x.kind,
        priority: 0,
        flags: x.flags,
        nodes: 1,
    };
    create(this, &desc, iid, out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(
        QUEUE,
        iid,
        object::is(iid, &QUEUE_IIDS).then_some(this),
        out,
    )
}
/// The title's release of a queue reference. The last one frees the queue,
/// which may still be in [`WAITING`]; whoever reads a queue through that
/// list holds [`RELEASING`] (a pass of [`release_held`], from its copy of
/// the list to its end) or the list's own lock (the memory value watcher,
/// the stall report). So the last release takes both, in a pass's order,
/// takes the queue off the list and frees it before either is let go: no
/// one finds it there freed. A release that leaves a reference takes
/// neither.
extern "system" fn release(this: This) -> u32 {
    crate::submitahead::drain(crate::submitahead::Drain::Release);
    object::release_boxed_held::<Queue, _>(this, || {
        let one = releasing(Releaser::Queue);
        let mut waiting = lock(&WAITING);
        waiting.retain(|&q| q != this as usize);
        WAITING_NONEMPTY.store(!waiting.is_empty(), Ordering::SeqCst);
        // Also off the pending-merge list: a freed queue must not be flushed.
        lock(&PENDING_QUEUES).retain(|&q| q != this as usize);
        (one, waiting)
    })
}

/// Runs the lists' host lists and waits for them (decision 0007). A queue
/// that waits for a fence keeps them until the fence is reached.
extern "system" fn execute(this: This, count: u32, lists: *const This) {
    #[cfg(feature = "bench")]
    let _producer = crate::producer_trace::time(crate::producer_trace::Kind::Execute);
    crate::queue_trace::producer();
    #[cfg(feature = "diagnostics")]
    let _timing = crate::mip_trace::span(crate::mip_trace::Kind::Submit, u64::from(count));
    if lists.is_null() {
        return;
    }
    let _timed = crate::framewaits::call(crate::framewaits::Call::Execute);
    if let Some(host) = crate::host::host() {
        // SAFETY: the title passes `count` lists.
        let lists = unsafe { std::slice::from_raw_parts(lists, count as usize) };
        title_role!("title: submits");
        crate::list::noted::submitted(lists);
        let _zones = crate::submitzones::enter(crate::submitzones::Place::Queue);
        #[cfg(feature = "diagnostics")]
        crate::passes::submitted(
            this as usize,
            if this.is_null() {
                u32::MAX
            } else {
                queue(this).kind
            },
            lists.iter().flat_map(|&l| crate::list::host_parts(l)),
        );
        if !this.is_null() {
            submit_cut(this, lists);
            return;
        }
        crate::submitahead::drain(crate::submitahead::Drain::Other);
        let kept = hold(this, || {
            let (taken, order) = crate::list::detach(lists);
            Held::Run(taken, order, [0; 2])
        });
        // Diagnostics: the order submissions are made in, next to the
        // commands of the frame's `ops` file (which are in recording order).
        #[cfg(feature = "diagnostics")]
        crate::capture::op(this as usize, || {
            let kind = (!this.is_null()).then(|| queue(this).kind);
            // The lists as the frame's other lines name them (their host sides).
            let named: Vec<String> = lists
                .iter()
                .map(|&l| match crate::list::host_list(l) {
                    Some(h) => format!("{:#x}", std::ptr::from_ref(h) as usize),
                    None => format!("title {l:?}"),
                })
                .collect();
            format!("SUBMIT queue kind {kind:?} held {kept} lists {named:?}")
        });
        if kept {
            return;
        }
        let host_lists: Vec<_> = lists
            .iter()
            .flat_map(|&l| crate::list::host_lists_of(l))
            .collect();
        host.execute(&host_lists);
        crate::list::tables_done(lists);
        // What the lists wrote at the bottom of the pipe may be a fence
        // another queue waits for.
        release_held(false, Releaser::Queue);
        return;
    }
    let _ = this;
    static ONCE: AtomicBool = AtomicBool::new(false);
    if !ONCE.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            count,
            "queues: command lists submitted with no host device to run them"
        );
    }
}

/// A present's plane as the title fills it (`frame_submit_thread_main`,
/// 72 bytes each): frame token, the plane's resources, then the part of
/// each that is shown and where on the screen (the title gives the whole
/// of one resource over the whole screen, `crate::planes`) and its colour
/// space.
#[repr(C)]
pub(crate) struct Plane {
    token: u64,
    count: u32,
    resources: *const This,
    _source: *const u8,
    _placement: *const u8,
    /// A `DXGI_COLOR_SPACE_TYPE` word saying how this plane is encoded.
    colour_space: u32,
    _rest: [u32; 7],
}
const _: () = assert!(std::mem::size_of::<Plane>() == 72);
const _: () = assert!(std::mem::offset_of!(Plane, colour_space) == 0x28);

/// The console's colour space for plane `index` at the 72-byte retail stride.
/// An unreadable one is [`crate::hdr::UNKNOWN_SPACE`], which leaves the
/// plane's format to decide.
fn plane_colour_space(parameters: *const Plane, index: usize) -> u32 {
    if parameters.is_null() {
        return crate::hdr::UNKNOWN_SPACE;
    }
    // SAFETY: the title passes `planes` descriptions of 72 bytes each, and
    // the caller only asks for an index below that count.
    let plane = unsafe { &*parameters.add(index) };
    if plane.count == 0 {
        return crate::hdr::UNKNOWN_SPACE;
    }
    plane.colour_space
}
/// Submission tagged with the frame it belongs to `(count, lists, frame
/// token, flags)`; frames are paced elsewhere, so it runs as a plain one.
extern "system" fn execute_x(this: This, count: u32, lists: *const This, _token: u64, _flags: u32) {
    execute(this, count, lists);
}
/// Signal with sync settings for the top and bottom of the pipe; our
/// submissions are complete when they return, so it signals at once.
extern "system" fn signal2_x(
    this: This,
    fence: This,
    value: u64,
    _bottom: *const u8,
    _top: *const u8,
) -> HRESULT {
    signal(this, fence, value)
}
/// Markers and events only matter to profilers.
extern "system" fn marker(_: This) {}
extern "system" fn signal(this: This, fence: This, value: u64) -> HRESULT {
    if fence.is_null() {
        return E_INVALIDARG;
    }
    let _zones = crate::submitzones::enter(crate::submitzones::Place::Signal);
    let _timed = crate::framewaits::call(crate::framewaits::Call::Signal);
    crate::framewaits::signalled(fence as usize, value);
    if !this.is_null() && crate::submitahead::busy() {
        let (queue, fence) = (this as usize, crate::fence::FenceRef::retain(fence));
        crate::submitahead::push_call(move || {
            let _ = signal_now(queue as This, fence.as_this(), value);
        });
        return S_OK;
    }
    signal_now(this, fence, value)
}

fn signal_now(this: This, fence: This, value: u64) -> HRESULT {
    crate::host::sendprep::title_signal(this as usize);
    // A held-back submission goes before the signal: the signal must be
    // behind everything submitted before it on this queue.
    flush_pending_why(this, FlushWhy::Signal);
    // A queue that waits signals after what it holds.
    if hold(this, || {
        Held::Signal(crate::fence::FenceRef::retain(fence), value)
    }) {
        return S_OK;
    }
    // Behind the submissions sent to the card and not waited for: the
    // fence is set when they are settled.
    if crate::host::late_signal(fence, value) {
        return S_OK;
    }
    let _ = this;
    crate::fence::signal(fence, value)
}
/// From here on the queue runs nothing it is given until `fence` reaches
/// `value`: how the console orders work between queues (the title's
/// compute queue waits for the depth the graphics queue draws). Our
/// submissions run when they are made, so a wait for a value already
/// reached is nothing; otherwise what the queue is given next is held
/// ([`Held`]) until a signal or a list's bottom-of-pipe write gets the
/// fence there.
extern "system" fn wait(this: This, fence: This, value: u64) -> HRESULT {
    if fence.is_null() {
        return E_INVALIDARG;
    }
    let _zones = crate::submitzones::enter(crate::submitzones::Place::Wait);
    let _timed = crate::framewaits::call(crate::framewaits::Call::Wait);
    if !this.is_null() && crate::submitahead::busy() {
        let (queue, fence) = (this as usize, crate::fence::FenceRef::retain(fence));
        crate::submitahead::push_call(move || {
            let _ = wait_now(queue as This, fence.as_this(), value);
        });
        return S_OK;
    }
    wait_now(this, fence, value)
}

fn wait_now(this: This, fence: This, value: u64) -> HRESULT {
    // A held-back submission goes before the wait is evaluated: the fence
    // the wait names may be signalled by it.
    flush_pending_why(this, FlushWhy::Wait);
    if !this.is_null() {
        let now = crate::fence::value(fence);
        // Whether the title uses this at all (the first calls).
        {
            static CALLS: AtomicU64 = AtomicU64::new(0);
            if CALLS.fetch_add(1, Ordering::Relaxed) < 8 {
                tracing::debug!(
                    kind = queue(this).kind,
                    now,
                    value,
                    "queues: a queue is told to wait for a fence"
                );
            }
        }
        #[cfg(feature = "diagnostics")]
        crate::capture::op(this as usize, || {
            format!(
                "WAIT queue kind {} for fence {fence:?} value {value} (now {now})",
                queue(this).kind
            )
        });
        let behind = {
            let mut held = lock(&queue(this).held);
            let behind = !held.is_empty() || now < value;
            if behind {
                held.push(Held::Wait(crate::fence::FenceRef::retain(fence), value));
            }
            behind
        };
        if behind {
            static SEEN: AtomicU64 = AtomicU64::new(0);
            if SEEN.fetch_add(1, Ordering::Relaxed) < 8 {
                tracing::debug!(
                    kind = queue(this).kind,
                    now,
                    value,
                    "queues: a queue waits for a fence not reached yet"
                );
            }
        }
        if behind {
            waiting_add(this as usize);
            // The fence may have got there meanwhile.
            release_held(false, Releaser::Queue);
        }
    }
    let _ = (this, value);
    S_OK
}
/// Ticks per second of GPU timestamps (see [`Written::GpuTimestamp`]).
extern "system" fn timestamp_frequency(_: This, out: *mut u64) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null.
    unsafe { out.write(TIMESTAMP_FREQUENCY) };
    S_OK
}
const TIMESTAMP_FREQUENCY: u64 = 100_000_000;

/// What a list's bottom-of-pipe write stores when the list has run.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Written {
    Value(u64),
    /// The GPU clock: [`TIMESTAMP_FREQUENCY`] ticks per second since the
    /// process started (our GPU work is done on the CPU's timeline).
    GpuTimestamp,
    /// The CPU's performance counter.
    SystemTimestamp,
    /// The qword at this address of a mapped host buffer the list keeps,
    /// as the list's work left it (a host structure's compacted size).
    Mapped(usize),
    /// The answer of a title query at this address (`crate::query`), as
    /// the lists that counted it left it.
    Answer(usize),
    /// Into the layer's own memory, not the title's (`crate::query`'s
    /// answers): this value.
    Own(u64),
    /// Into the layer's own memory: the qword there plus the one at this
    /// address of a mapped host buffer the list keeps (a host query's
    /// count).
    Add(usize),
}

impl Written {
    /// Stores the low `bytes` (4 or 8) of the value at `at`.
    pub(crate) fn write(self, at: *mut u8, bytes: usize) {
        // The layer's own words: an aligned qword held while the list that
        // writes it is.
        let own = || {
            // SAFETY: as above.
            unsafe { &*at.cast::<std::sync::atomic::AtomicU64>() }
        };
        match self {
            Written::Own(v) => {
                own().store(v, std::sync::atomic::Ordering::Relaxed);
                return;
            }
            Written::Add(from) => {
                // SAFETY: a qword of a mapping the list keeps.
                let n = unsafe { std::ptr::read_volatile(from as *const u64) };
                own().fetch_add(n, std::sync::atomic::Ordering::Relaxed);
                return;
            }
            _ => {}
        }
        let value = match self {
            Written::Value(v) => v,
            Written::GpuTimestamp => {
                static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
                let elapsed = START.get_or_init(std::time::Instant::now).elapsed();
                (elapsed.as_nanos() / (1_000_000_000 / u128::from(TIMESTAMP_FREQUENCY))) as u64
            }
            Written::SystemTimestamp => system_timestamp(),
            // SAFETY: a mapped buffer the list keeps until its reset.
            Written::Mapped(from) => unsafe { std::ptr::read_volatile(from as *const u64) },
            Written::Answer(from) => crate::query::landed(from),
            Written::Own(_) | Written::Add(_) => return,
        };
        // SAFETY: the title names writable GPU memory (unified with ours).
        unsafe {
            if bytes == 4 {
                at.cast::<u32>().write_unaligned(value as u32);
            } else {
                at.cast::<u64>().write_unaligned(value);
            }
        }
        // Into a live piece's system copy: the piece does not see it
        // (counted).
        #[cfg(feature = "diagnostics")]
        crate::pieces::ours(at as usize, bytes, crate::pieces::Ours::BottomOfPipe);
        // Into the heap fed in the card's memory: likewise.
        crate::heapfeed::layer_wrote(at as usize, bytes);
    }
}

fn system_timestamp() -> u64 {
    let mut count = 0;
    // SAFETY: a valid out pointer.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut count) };
    count as u64
}

/// Frames presented so far.
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// What runs after each present, on the presenting thread, once the host's
/// Present has returned (`jaxe-hle` gameinput: the time from a change of
/// pad state to the presents after it).
static ON_PRESENT: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Sets what runs after each present.
pub fn on_present(hook: fn()) {
    let _ = ON_PRESENT.set(hook);
}

/// Frames presented so far ([`FRAMES`]).
pub(crate) fn presented() -> u64 {
    FRAMES.load(Ordering::Relaxed)
}

/// Shows the planes' first resources in our window, the later planes laid
/// over the first (`crate::planes`).
///
/// shortcut: every plane whole over the whole window, whatever part and
/// placement its parameters give; the sources expected in the common
/// state.
extern "system" fn present(
    _: This,
    planes: u32,
    plane_parameters: *const Plane,
    _parameters: *const u8,
) -> HRESULT {
    crate::queue_trace::producer();
    crate::queue_trace::point("present_enter", 0);
    crate::submitahead::drain(crate::submitahead::Drain::Present);
    title_role!("title: presents");
    std::thread_local! {
        static PLACED: () = {
            if let Some(start) = crate::ON_TITLE_PRESENT.get() {
                start();
            }
        };
    }
    PLACED.with(|_| {});
    let _zones = crate::submitzones::enter(crate::submitzones::Place::Present);
    let _timed = crate::framewaits::call(crate::framewaits::Call::Present);
    #[cfg(feature = "diagnostics")]
    crate::copystat::present_begins();
    #[cfg(feature = "diagnostics")]
    crate::passrec::present_begins();
    // The present is sent ahead too: what waits for a value a flight will
    // write runs behind that flight, and nothing is settled here; what a
    // queue holds runs in its own order before anything is forced.
    // Held-back submissions (pending merge) go first: the present and the
    // release below must come after everything submitted before them.
    flush_all_pending();
    if crate::host::late() {
        release_held(false, Releaser::Present);
    }
    // shortcut: what a queue still holds at a present runs now, whatever
    // its fence or memory value: a wait is not kept across frames.
    //
    // On the console the queue that stands at a wait stays there, and the
    // present, posted behind it on the same queue, waits with it. The one
    // wait the title leaves to time is its CPU gate:
    // the frame's
    // graphics lists wait on the GPU for the gate word, which a write-back
    // job stores, and nothing on the title's CPU waits for that job before
    // the present of the same frame is posted. So only time orders the
    // gate's store before the present; on the console the present simply
    // runs once the queue has passed the gate. Serving that faithfully
    // means a present held in the queue behind the wait and made by another
    // thread once the queue reaches it. The layer instead runs, at the
    // present, everything a queue still holds, the wait passed unmet. A
    // run's log shows when it happens: "a wait for a memory value was not
    // met at a present" (each wait passed so, the first 16) and "a queue
    // still held a submission at a present" (once).
    release_held(true, Releaser::Present);
    let frame = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    crate::lighting_probe::present(frame);
    if cfg!(feature = "diagnostics") && frame.is_power_of_two() {
        let (draws, dispatches) = crate::list::take_counts();
        let (drawn, dispatched) = {
            static DRAWN: AtomicU64 = AtomicU64::new(0);
            static DISPATCHED: AtomicU64 = AtomicU64::new(0);
            let since = |last: &AtomicU64, now: u64| now - last.swap(now, Ordering::Relaxed);
            (
                since(&DRAWN, crate::draw::drawn()),
                since(&DISPATCHED, crate::draw::dispatched()),
            )
        };
        tracing::debug!(
            frame,
            draws,
            drawn,
            dispatches,
            dispatched,
            "present: draws and dispatches since the last line, and those run on the host"
        );
        if frame >= 256 {
            let (hits, misses) = crate::shader_cache::counts();
            tracing::debug!(
                hits,
                misses,
                "shaders: from the cache and translated so far"
            );
        }
    }
    crate::capture::frame_drew(frame, crate::draw::drawn());
    #[cfg(feature = "diagnostics")]
    if crate::capture::listed(frame) {
        crate::capture::dump_targets(frame);
    }
    if planes > 0
        // SAFETY: the title passes `planes` plane descriptions.
        && let Some(plane) = unsafe { plane_parameters.as_ref() }
        && plane.count > 0
        && !plane.resources.is_null()
        // SAFETY: the plane lists `count` resources.
        && let resource = unsafe { *plane.resources }
        && let Some((texture, _)) = crate::resource::host_side(resource)
        && let Some(host) = crate::host::host()
    {
        #[cfg(feature = "diagnostics")]
        if crate::capture::listed(frame) {
            tracing::debug!(frame, resource = ?resource, layouts = ?texture.layouts(), "present: a captured frame's picture");
        }
        // The planes after the first, each by its first resource.
        let over: Vec<_> = (1..planes as usize)
            // SAFETY: the title passes `planes` plane descriptions; each
            // lists `count` resources.
            .filter_map(|i| unsafe {
                let plane = &*plane_parameters.add(i);
                (plane.count > 0 && !plane.resources.is_null())
                    .then(|| crate::resource::host_copy(*plane.resources))
                    .flatten()
            })
            .collect();
        // How the title says each of its first two planes is encoded. Only
        // HDR presentation reads them; the plain SDR path ignores them.
        let spaces = [
            plane_colour_space(plane_parameters, 0),
            if planes > 1 {
                plane_colour_space(plane_parameters, 1)
            } else {
                crate::hdr::UNKNOWN_SPACE
            },
        ];
        let reflex = crate::reflex::present_begin();
        crate::queue_trace::point("host_enter", 0);
        let shown = host.present(&texture, &over, spaces, frame);
        crate::reflex::present_end(reflex);
        #[cfg(feature = "diagnostics")]
        blinks(frame, resource, shown);
        #[cfg(not(feature = "diagnostics"))]
        let _ = shown;
    }
    crate::flash::poll();
    // Diagnostics: the pass recorder's frame, triggers and saves.
    #[cfg(feature = "diagnostics")]
    crate::passrec::presented(frame);
    if let Some(hook) = ON_PRESENT.get() {
        hook();
    }
    // The profiler's frame: from present to present.
    crate::queue_trace::point("present_exit", 0);
    jaxe_tracy::frame_mark();
    S_OK
}
/// Diagnostics: logs a presented frame that is black after one that was
/// not, with what was presented and how many draws ran since.
#[cfg(feature = "diagnostics")]
fn blinks(frame: u64, resource: This, shown: Option<bool>) {
    static LAST: std::sync::Mutex<(bool, u64, u64)> = std::sync::Mutex::new((false, 0, 0));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let drawn = crate::draw::drawn();
    let black = shown.unwrap_or(false);
    let draws = crate::draw::take_frame();
    if black && !last.0 {
        last.2 += 1;
        tracing::debug!(
            frame,
            resource = ?resource,
            draws = drawn - last.1,
            copied = shown.is_some(),
            black_frames = last.2,
            levels = ?crate::capture::recent_levels(),
            "present: a black frame after a frame that was not"
        );
        for d in draws {
            tracing::trace!("present: black frame {frame}, draw: {d}");
        }
        AFTER.store(frame + 6, Ordering::Relaxed);
    }
    // Six frames on: the levels around it (a fade or a single drop).
    static AFTER: AtomicU64 = AtomicU64::new(0);
    if AFTER.load(Ordering::Relaxed) == frame {
        tracing::debug!(frame, levels = ?crate::capture::recent_levels(), "present: levels six frames after the black frame");
    }
    *last = (black, drawn, last.2);
}

extern "system" fn desc(this: This, out: *mut QueueDesc) {
    if !out.is_null() {
        // SAFETY: checked non-null; the title passes room for a description.
        unsafe { out.write(queue(this).desc) };
    }
}

/// The queue methods by their slot in older titles' queues (the 2020-era
/// layout): IUnknown 3, object 4, device child 1, queue 26 (12 as on PC,
/// then console ones).
const METHODS: [(usize, *const ()); 14] = [
    (0, query as *const ()),
    (2, release as *const ()),
    (7, object::parent_device as *const ()), // 0x38
    (10, execute as *const ()),              // 0x50
    (11, marker as *const ()),               // 0x58 set marker
    (12, marker as *const ()),               // 0x60 begin event
    (13, marker as *const ()),               // 0x68 end event
    (14, signal as *const ()),               // 0x70
    (15, wait as *const ()),                 // 0x78
    (16, timestamp_frequency as *const ()),  // 0x80
    (26, desc as *const ()),                 // 0xd0
    // 29 (0xe8) `CopyPageMappingsBatchX`: the title's streaming pager calls
    // it, and it does not run (`crate::pager`); a call is said by the
    // slot's report.
    (30, present as *const ()),   // 0xf0
    (33, execute_x as *const ()), // 0x108
    (32, signal2_x as *const ()), // 0x100
];

/// Newer titles' queues have two more methods before Signal, which moved
/// from 0x70 to 0x80: every slot from 0x70 on is two later (taken here as
/// starting exactly at 0x70, the methods before it kept in place).
/// Inferred from the title's calls: Signal 0x80 `(fence,
/// value)`, timestamp frequency 0x90 (title+0x24841a6), suspend and resume
/// 0xb8/0xc0, PresentX 0x100, the frame-token submission 0x118 `(count,
/// lists, token, flags)` (title+0x24821dd).
const fn newer_slot(slot: usize) -> usize {
    if slot >= 14 { slot + 2 } else { slot }
}

/// The table has the newer queues' length, 38 methods (to 0x128): a call of
/// one we do not have is answered and said, not a jump past the table.
const fn queue_table(newer: bool) -> [*const (); 38] {
    let mut f = object::d3d12_object(object::missing_table::<QUEUE, 38>());
    let mut i = 0;
    while i < METHODS.len() {
        let (slot, method) = METHODS[i];
        f[if newer { newer_slot(slot) } else { slot }] = method;
        i += 1;
    }
    f
}

static FUNCTIONS: Table<38> = Table(queue_table(false));
static NEWER_FUNCTIONS: Table<38> = Table(queue_table(true));
