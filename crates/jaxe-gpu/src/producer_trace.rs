//! Bench-only, opt-in timing of CPU work that feeds the submission worker.
//! The timeline is for attribution, never for scoring. Work on different
//! threads overlaps and an unobserved gap is not necessarily idle time.
use std::cell::Cell;
use std::hash::{BuildHasher, RandomState};
use std::io::{BufWriter, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Instant;

use windows_sys::Win32::System::{
    Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    Threading::{GetCurrentThread, GetCurrentThreadId},
    WindowsProgramming::QueryThreadCycleTime,
};

struct Trace {
    origin: Instant,
    tx: SyncSender<Event>,
    lost: AtomicU64,
    labels: RandomState,
    mode: Mode,
}

struct Event {
    site: &'static str,
    tid: u32,
    end_us: u64,
    ns: u64,
    value: u64,
    cycles: u64,
    lost: u64,
}

static TRACE: OnceLock<Trace> = OnceLock::new();
const LIMIT: u64 = 1024 * 1024 * 1024;
const MIN_NS: u64 = 50_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Totals,
    Timeline,
    Work,
}

fn mode() -> Option<Mode> {
    match std::env::var("JAXE_PRODUCER_TRACE").as_deref() {
        Ok("1") => Some(Mode::Totals),
        Ok("2") => Some(Mode::Timeline),
        Ok("3") => Some(Mode::Work),
        _ => None,
    }
}

pub fn requested() -> bool {
    mode().is_some()
}

pub(crate) fn start() {
    let Some(mode) = mode() else { return };
    if enabled() {
        return;
    }
    let mut frequency = 0;
    let mut clock = 0;
    let origin = Instant::now();
    // SAFETY: the two counters are writable and local to this call.
    if unsafe {
        QueryPerformanceCounter(&mut clock) == 0 || QueryPerformanceFrequency(&mut frequency) == 0
    } || frequency <= 0
    {
        return;
    }
    let file = match std::fs::File::create_new("producer-trace.csv") {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(error = %e, "producer trace unavailable");
            return;
        }
    };
    let (tx, rx) = sync_channel::<Event>(32_768);
    let writer = std::thread::Builder::new()
        .name("jaxe-producer-trace".into())
        .spawn(move || {
            let mut out = BufWriter::with_capacity(128 * 1024, file);
            if writeln!(
                out,
                "# qpc={clock} hz={frequency}\nsite,tid,end_us,ns,value,cycles,dropped"
            )
            .is_err()
            {
                return;
            }
            // Count the actual bytes so a long route can fit. Reserve more
            // than the fixed header and the truncation marker together.
            let mut remaining = LIMIT - 256;
            let mut row = Vec::with_capacity(160);
            let mut last = 0;
            for e in rx {
                row.clear();
                if writeln!(
                    row,
                    "{},{},{},{},{},{},{}",
                    e.site, e.tid, e.end_us, e.ns, e.value, e.cycles, e.lost
                )
                .is_err()
                {
                    break;
                }
                let Some(next) = remaining.checked_sub(row.len() as u64) else {
                    let _ = writeln!(out, "# truncated");
                    break;
                };
                if out.write_all(&row).is_err() {
                    break;
                }
                remaining = next;
                if e.end_us.saturating_sub(last) >= 100_000 {
                    if out.flush().is_err() {
                        break;
                    }
                    last = e.end_us;
                }
            }
        });
    if writer.is_ok()
        && TRACE
            .set(Trace {
                origin,
                tx,
                lost: AtomicU64::new(0),
                labels: RandomState::new(),
                mode,
            })
            .is_ok()
    {
        tracing::info!("CPU producer trace enabled");
    }
}

#[inline]
pub(crate) fn enabled() -> bool {
    TRACE.get().is_some()
}

pub(crate) fn emit(site: &'static str, end: Instant, ns: u64, value: u64, sample_cpu: bool) {
    let Some(t) = TRACE.get() else { return };
    write(
        t,
        site,
        end,
        ns,
        value,
        if sample_cpu { thread_cycles() } else { 0 },
    );
}

fn thread_cycles() -> u64 {
    let mut cycles = 0;
    // SAFETY: only query the running thread, with a writable local result.
    if unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) } == 0 {
        return 0;
    }
    cycles
}

fn write(t: &Trace, site: &'static str, end: Instant, ns: u64, value: u64, cycles: u64) {
    // SAFETY: the calling thread always has a Windows thread ID.
    let tid = unsafe { GetCurrentThreadId() };
    let event = Event {
        site,
        tid,
        ns,
        value,
        cycles,
        end_us: end.saturating_duration_since(t.origin).as_micros() as u64,
        lost: t.lost.load(Relaxed),
    };
    if t.tx.try_send(event).is_err() {
        t.lost.fetch_add(1, Relaxed);
    }
}

/// A successful blocking wait or semaphore release. Only an opaque,
/// per-run label leaves this thread. Handles can be reused, so only
/// associate overlapping calls and never infer ownership from a label.
pub fn handoff_start(wait: bool) -> Option<Instant> {
    if !enabled() {
        return None;
    }
    if wait {
        crate::queue_trace::title_wait()
    } else {
        Some(Instant::now())
    }
}

pub fn handoff_end(start: Instant, handle: usize, wait: bool) {
    let Some(trace) = TRACE.get() else { return };
    let end = Instant::now();
    let ns = end.saturating_duration_since(start).as_nanos() as u64;
    if !wait || ns >= MIN_NS {
        let label = trace.labels.hash_one(handle);
        let site = if wait { "object_wait" } else { "signal" };
        emit(site, end, ns, label, false);
    }
}

pub(crate) fn interval(site: &'static str, start: Instant, end: Instant, value: u64) {
    let ns = end.saturating_duration_since(start).as_nanos() as u64;
    if ns >= MIN_NS {
        emit(site, end, ns, value, false);
    }
}

/// Modes 2 and 3 favor the timeline of individual list handoffs over traffic totals.
#[inline]
pub(crate) fn detailed() -> bool {
    TRACE.get().is_some_and(|t| t.mode != Mode::Totals)
}

const DETAIL_NS: u64 = 100_000;
const WORK_NS: u64 = 500_000;

#[inline]
pub(crate) fn work_start() -> Option<Instant> {
    TRACE
        .get()
        .filter(|t| t.mode == Mode::Work)
        .map(|_| Instant::now())
}

/// Slow chunks and texture cleanup report cycle *deltas*. Never treat cycles
/// as nanoseconds. The wall clock includes time blocked or descheduled.
pub(crate) struct Work {
    start: Instant,
    cycles: u64,
}

#[inline]
pub(crate) fn work() -> Option<Work> {
    work_start().map(|start| Work {
        start,
        cycles: thread_cycles(),
    })
}

impl Work {
    pub(crate) fn finish(self, site: &'static str, value: u64) {
        let end = Instant::now();
        let ns = end.saturating_duration_since(self.start).as_nanos() as u64;
        if ns >= DETAIL_NS
            && let Some(t) = TRACE.get()
        {
            let cycles = if self.cycles == 0 {
                0
            } else {
                thread_cycles().saturating_sub(self.cycles)
            };
            write(t, site, end, ns, value, cycles);
        }
    }
}

/// Only sample the wall clock on individual packets and callbacks.
#[inline]
pub(crate) fn operation(start: Option<Instant>, site: &'static str, calls: u64) {
    if let Some(start) = start {
        since(site, start, calls);
    }
}

/// Capture the dequeue time before yielding or taking the stream lock.
/// Only publish it alongside a measured claim. Stale jobs and tiny claims
/// would otherwise crowd the last highway pass out of the bounded trace.
pub(crate) struct QueueTime {
    end: Instant,
    ns: u64,
}

pub(crate) fn dequeued(at: Option<Instant>) -> Option<QueueTime> {
    let at = at?;
    let end = Instant::now();
    let ns = end.saturating_duration_since(at).as_nanos() as u64;
    (ns >= WORK_NS).then_some(QueueTime { end, ns })
}

/// Keep samples local while holding JOBS. Count time in sleeps that began
/// with queued but ineligible work separately from sleeps on an empty queue.
#[derive(Default)]
pub(crate) struct Parking {
    start: Option<Instant>,
    pending_ns: u64,
}

impl Parking {
    pub(crate) fn slept(&mut self, start: Instant, pending: bool) {
        self.start.get_or_insert(start);
        if pending {
            self.pending_ns += start.elapsed().as_nanos() as u64;
        }
    }

    pub(crate) fn finish(self) {
        if let Some(start) = self.start {
            let end = Instant::now();
            let ns = end.saturating_duration_since(start).as_nanos() as u64;
            if ns >= WORK_NS {
                emit("worker_park", end, ns, self.pending_ns, false);
            }
        }
    }
}

#[must_use]
pub(crate) struct Activity {
    start: Instant,
    site: &'static str,
    stream: Option<usize>,
    pub(crate) queue: Option<QueueTime>,
}

/// Only emit an opaque per-run label. Addresses are reused, so require a time
/// overlap as well as a matching label when pairing a list with its waiter.
#[inline]
pub(crate) fn activity(site: &'static str, stream: Option<usize>) -> Option<Activity> {
    detailed().then(|| Activity {
        start: Instant::now(),
        site,
        stream,
        queue: None,
    })
}

impl Activity {
    pub(crate) fn paused(&mut self) {
        if TRACE.get().is_some_and(|t| t.mode == Mode::Work) {
            self.site = "list_paused";
        }
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        let end = Instant::now();
        let ns = end.saturating_duration_since(self.start).as_nanos() as u64;
        if ns >= DETAIL_NS {
            let Some(t) = TRACE.get() else { return };
            let value = self
                .stream
                .map_or(0, |key| t.labels.hash_one(("list", key)));
            if let Some(q) = &self.queue {
                write(t, "list_queued", q.end, q.ns, value, 0);
            }
            write(t, self.site, end, ns, value, 0);
        }
    }
}

#[inline]
pub(crate) fn since(site: &'static str, start: Instant, value: u64) {
    if detailed() {
        let end = Instant::now();
        let ns = end.saturating_duration_since(start).as_nanos() as u64;
        if ns >= DETAIL_NS {
            emit(site, end, ns, value, false);
        }
    }
}

// Fast callbacks would swamp the writer. Accumulate their total time and
// count per thread and category. Report individual long calls separately.
#[derive(Clone, Copy, Default)]
struct Batch {
    ns: u64,
    count: u64,
    since: Option<Instant>,
}

impl Batch {
    fn add(&mut self, now: Instant, ns: u64) -> Option<(u64, u64)> {
        self.ns += ns;
        self.count += 1;
        let first = *self.since.get_or_insert(now);
        if self.count < 512 && now.saturating_duration_since(first).as_millis() < 5 {
            return None;
        }
        let last = std::mem::take(self);
        Some((last.ns, last.count))
    }
}

macro_rules! sites {
    ($($kind:ident),+) => {
        #[derive(Clone, Copy)]
        pub enum Kind { $($kind),+ }
        impl Kind {
            fn record(self, end: Instant, ns: u64) {
                match self {
                    $(Self::$kind => {
                        if ns >= MIN_NS {
                            emit(stringify!($kind), end, ns, 1, false);
                        }
                        if detailed() {
                            return;
                        }
                        thread_local! { static LOCAL: Cell<Batch> = Cell::default(); }
                        let mut batch = LOCAL.get();
                        if let Some((sum, count)) = batch.add(end, ns) {
                            emit(concat!("total_",stringify!($kind)), end, sum, count, false);
                        }
                        LOCAL.set(batch);
                    })+
                }
            }
        }
    };
}

sites!(
    Mesh,
    Draw,
    Compute,
    Accel,
    Geometry,
    Upload,
    StorageSubmit,
    StorageRequest,
    Read,
    Decode,
    Reset,
    Close,
    Detach,
    Execute,
    Submit,
    Prepare,
    CopyGeometry,
    Fence
);

#[must_use]
pub struct Span {
    start: Instant,
    kind: Kind,
}

#[inline]
pub fn time(kind: Kind) -> Option<Span> {
    let trace = TRACE.get()?;
    match (trace.mode, kind) {
        (Mode::Totals, _) | (_, Kind::Execute | Kind::Submit) => {}
        (Mode::Timeline, Kind::Decode | Kind::Read | Kind::StorageRequest) => {}
        _ => return None,
    }
    Some(Span {
        start: Instant::now(),
        kind,
    })
}

impl Drop for Span {
    fn drop(&mut self) {
        let end = Instant::now();
        self.kind.record(
            end,
            end.saturating_duration_since(self.start).as_nanos() as u64,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn handoff_labels_match_only_inside_an_enabled_producer_capture() {
        let path = std::path::Path::new("producer-trace.csv");
        if std::env::var_os("JAXE_TEST_PRODUCER_TRACE").is_none() {
            let dir = std::env::temp_dir().join(format!("jaxe-producer-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            for (mode, exists) in [
                ("0", false),
                ("bogus", false),
                ("1", false),
                ("2", false),
                ("3", false),
                ("3", true),
            ] {
                if exists {
                    std::fs::write(dir.join(path), "earlier flight").unwrap();
                }
                let child = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        std::thread::current().name().unwrap(),
                        "--nocapture",
                    ])
                    .current_dir(&dir)
                    .env("JAXE_TEST_PRODUCER_TRACE", "1")
                    .env("JAXE_PRODUCER_TRACE", mode)
                    .env("JAXE_LOG", "info")
                    .env("JAXE_FRAME_TRACE", "auto")
                    .env_remove("JAXE_QUEUE_TRACE")
                    .output()
                    .unwrap();
                assert!(
                    child.status.success()
                        && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
                    "{child:?}"
                );
                if matches!(mode, "0" | "bogus") {
                    assert!(!dir.join(path).exists());
                    continue;
                }
                let log = std::fs::read_to_string(dir.join(path)).unwrap();
                if exists {
                    assert_eq!(log, "earlier flight");
                    std::fs::remove_file(dir.join(path)).unwrap();
                    continue;
                }
                let label = |tag: &str| {
                    let row = log.lines().find(|line| line.starts_with(tag)).unwrap();
                    row.split(',').nth(4).unwrap().parse::<u64>().unwrap()
                };
                assert_eq!(label("object_wait,"), label("signal,"));
                assert_ne!(label("signal,"), 123);
                if mode == "3" {
                    // The fixture claims one list, then tries its drained stream again.
                    let mut queues = log.lines().filter(|l| l.starts_with("list_queued,"));
                    let queued = queues.next().unwrap();
                    assert!(queues.next().is_none());
                    let worker = log.lines().rfind(|l| l.starts_with("list_worker,")).unwrap();
                    let fields = |row: &str, i| row.split(',').nth(i).unwrap().parse::<u64>().unwrap();
                    assert_eq!(fields(queued, 4), fields(worker, 4));
                    assert_eq!(fields(queued, 1), fields(worker, 1));
                    assert!(fields(queued, 3) >= WORK_NS);
                    assert!(fields(queued, 2) <= fields(worker, 2) - fields(worker, 3) / 1000);
                    assert!(label("worker_park,") >= 1_000_000);
                } else {
                    assert!(!log.contains("list_queued,") && !log.contains("worker_park,"));
                }
                if mode != "1" {
                    assert_eq!(label("list_worker,"), label("list_wait,"));
                    assert_ne!(label("list_worker,"), 123);
                    assert_ne!(label("signal,"), label("list_worker,"));
                    assert_eq!(label("storage_done,"), 2048);
                } else {
                    assert!(!log.contains("list_worker,"));
                    assert!(!log.contains("storage_done,"));
                }
                for site in ["list_chunk,", "list_callback,"] {
                    let row = log.lines().find(|line| line.starts_with(site));
                    if mode == "3" {
                        let fields: Vec<_> = row.unwrap().split(',').collect();
                        assert!(fields[3].parse::<u64>().unwrap() >= 1_000_000);
                        assert_eq!(fields[4], "1");
                        assert_eq!(fields[6], "0");
                    } else {
                        assert!(row.is_none());
                    }
                }
                std::fs::remove_file(dir.join(path)).unwrap();
            }
            std::fs::remove_dir(dir).unwrap();
            return;
        }
        assert!(handoff_start(false).is_none());
        jaxe_core::logging::init();
        let exists = path.exists();
        let _frame_trace = crate::frame_trace::Trace::open().unwrap();
        let mode = std::env::var("JAXE_PRODUCER_TRACE").unwrap();
        if exists || matches!(mode.as_str(), "0" | "bogus") {
            assert!(!enabled());
            return;
        }
        assert!(enabled());
        assert!(handoff_start(true).is_none());
        crate::queue_trace::producer();
        let wait = handoff_start(true).unwrap();
        let list = activity("list_worker", Some(123));
        let waiting = activity("list_wait", Some(123));
        std::thread::sleep(Duration::from_millis(105));
        drop(list);
        drop(waiting);
        let queued_at = work_start().map(|_| wait);
        crate::list::noted::replay_trace_fixture(queued_at);
        if let Some(at) = queued_at {
            let mut parked = Parking::default();
            parked.slept(at, true);
            parked.finish();
        }
        crate::frame_trace::storage(Duration::from_millis(1), 2048);
        handoff_end(handoff_start(false).unwrap(), 123, false);
        handoff_end(wait, 123, true);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let now = Instant::now();
            assert!(now < deadline);
            emit("flush", now, 0, 0, false);
            if std::fs::read_to_string(path)
                .unwrap()
                .contains("object_wait,")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn fast_calls_are_counted_once_and_the_window_restarts() {
        let mut state = Batch::default();
        let start = Instant::now();
        assert_eq!(state.add(start, 700), None);
        let later = start + Duration::from_millis(5);
        assert_eq!(state.add(later, 50_000), Some((50_700, 2)));
        for _ in 0..511 {
            assert_eq!(state.add(later, 3), None);
        }
        assert_eq!(state.add(later, 3), Some((1536, 512)));
        assert_eq!(state.add(later, 1), None);
    }
}
