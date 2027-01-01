//! Opt-in release diagnostics. Producers never wait for the history lock.
//! Retain only timing, numeric thread/queue IDs and fixed names. The frame
//! trace's bounded writer formats snapshots away from the render thread.
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CAPACITY: usize = 256;
const CAPTURES: u32 = 32;
const COOLDOWN: Duration = Duration::from_secs(5);
const MIN_SPAN: Duration = Duration::from_micros(500);

static HISTORY: OnceLock<History> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
thread_local! {
    static PRODUCER: Cell<bool> = const { Cell::new(false) };
}

#[derive(Clone, Copy)]
struct Event {
    site: &'static str,
    end: Instant,
    us: u64,
    seq: u64,
    tid: u32,
}

struct Recent {
    events: VecDeque<Event>,
    last: Option<Instant>,
    captures: u32,
    evicted: u64,
}

struct History {
    recent: Mutex<Recent>,
    dropped: AtomicU64,
}

pub(crate) struct Snapshot {
    end: Instant,
    events: Vec<Event>,
    dropped: u64,
    evicted: u64,
    number: u32,
}

impl Snapshot {
    pub(crate) fn log(&self, frame: u64, interval_us: u32) {
        tracing::info!(
            frame,
            interval_us,
            capture = self.number,
            events = self.events.len(),
            dropped = self.dropped,
            evicted = self.evicted,
            "queue history"
        );
        for event in &self.events {
            tracing::info!(
                frame, capture = self.number, site = %event.site,
                tid = event.tid, seq = event.seq,
                before_us = self.end.saturating_duration_since(event.end).as_micros() as u64,
                duration_us = event.us, "queue event"
            );
        }
    }
}

impl History {
    fn new() -> Self {
        Self {
            recent: Mutex::new(Recent {
                events: VecDeque::with_capacity(CAPACITY),
                last: None,
                captures: 0,
                evicted: 0,
            }),
            dropped: AtomicU64::new(0),
        }
    }

    fn push(&self, event: Event) {
        let Ok(mut r) = self.recent.try_lock() else {
            self.dropped.fetch_add(1, Relaxed);
            return;
        };
        if r.events.len() == CAPACITY {
            r.events.pop_front();
            r.evicted += 1;
        }
        r.events.push_back(event);
    }

    fn snapshot(&self, end: Instant, marked: bool) -> Option<Snapshot> {
        let Ok(mut r) = self.recent.try_lock() else {
            self.dropped.fetch_add(1, Relaxed);
            return None;
        };
        if r.captures >= CAPTURES
            || (!marked
                && r.last
                    .is_some_and(|last| end.saturating_duration_since(last) < COOLDOWN))
        {
            return None;
        }
        r.last = Some(end);
        r.captures += 1;
        // Producers can finish out of order or after the meter timestamp.
        let events = r.events.iter().filter(|e| e.end <= end).copied().collect();
        r.events.retain(|e| e.end > end);
        Some(Snapshot {
            end,
            events,
            number: r.captures,
            dropped: self.dropped.swap(0, Relaxed),
            evicted: std::mem::take(&mut r.evicted),
        })
    }
}

pub(crate) fn start() {
    #[cfg(feature = "bench")]
    crate::producer_trace::start();
    if std::env::var("JAXE_QUEUE_TRACE").as_deref() == Ok("1")
        && HISTORY.set(History::new()).is_ok()
    {
        ACTIVE.store(true, Relaxed);
        tracing::info!("queue history enabled (over 50 ms or manual mark)");
    }
}

fn triggered(interval: u32, marked: bool) -> bool {
    marked || interval > 50_000
}

pub(crate) fn capture(end: Instant, interval: u32, marked: bool) -> Option<Box<Snapshot>> {
    if !ACTIVE.load(Relaxed) || !triggered(interval, marked) {
        return None;
    }
    let snapshot = HISTORY.get()?.snapshot(end, marked)?;
    if snapshot.number == CAPTURES {
        ACTIVE.store(false, Relaxed);
    }
    Some(Box::new(snapshot))
}

fn record(site: &'static str, end: Instant, us: u64, seq: u64) {
    if let Some(history) = HISTORY.get() {
        // SAFETY: this returns the numeric ID of the calling thread.
        let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        history.push(Event {
            site,
            end,
            us,
            seq,
            tid,
        });
    }
}

#[inline]
fn timing() -> bool {
    #[cfg(feature = "bench")]
    if crate::producer_trace::enabled() {
        return true;
    }
    ACTIVE.load(Relaxed)
}

#[inline]
pub(crate) fn begin() -> Option<Instant> {
    timing().then(Instant::now)
}

#[inline]
pub(crate) fn producer() {
    if timing() {
        PRODUCER.set(true);
    }
}

pub(crate) fn point(site: &'static str, seq: u64) {
    if let Some(now) = begin() {
        #[cfg(feature = "bench")]
        crate::producer_trace::emit(site, now, 0, seq, true);
        if ACTIVE.load(Relaxed) {
            record(site, now, 0, seq);
        }
    }
}

#[inline]
pub(crate) fn enqueue(at: Instant, seq: u64) {
    if timing() {
        PRODUCER.set(true);
        if ACTIVE.load(Relaxed) {
            record("enqueue", at, 0, seq);
        }
    }
}

pub(crate) fn completion(at: Instant, seq: u64) {
    record("drain_done", at, 0, seq);
}

#[inline]
pub(crate) fn span(site: &'static str, start: Instant, end: Instant, seq: u64) {
    #[cfg(feature = "bench")]
    crate::producer_trace::interval(site, start, end, seq);
    if ACTIVE.load(Relaxed) && end.saturating_duration_since(start) >= MIN_SPAN {
        record(site, end, end.duration_since(start).as_micros() as u64, seq);
    }
}

pub(crate) fn elapsed(site: &'static str, start: Instant, seq: u64) {
    if let Some(end) = begin() {
        span(site, start, end, seq);
    }
}

/// Only observe title waits on a thread already seen submitting or presenting.
/// Never record caller addresses, handles or data supplied by the title.
#[inline]
pub fn title_wait() -> Option<Instant> {
    (timing() && PRODUCER.get()).then(Instant::now)
}

pub fn waited(start: Instant, sleep: bool) {
    elapsed(if sleep { "sleep" } else { "title_wait" }, start, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_history_keeps_future_events_and_reports_contention() {
        let history = History::new();
        let end = Instant::now();
        let event = Event {
            site: "test",
            end,
            us: 0,
            seq: 0,
            tid: 1,
        };
        for seq in 0..=CAPACITY as u64 {
            history.push(Event { seq, ..event });
        }
        history.push(Event {
            end: end + Duration::from_secs(1),
            ..event
        });
        {
            let _guard = history.recent.lock().unwrap();
            history.push(event);
            assert!(history.snapshot(end, true).is_none());
        }
        let first = history.snapshot(end, false).unwrap();
        assert_eq!(first.evicted, 2);
        assert_eq!(first.dropped, 2);
        assert_eq!(first.events.len(), CAPACITY - 1);
        assert_eq!(first.events[0].seq, 2);
        let later = history.snapshot(end + COOLDOWN, false).unwrap();
        assert_eq!(later.events.len(), 1);
        assert_eq!(later.dropped + later.evicted, 0);
    }

    #[test]
    fn marks_bypass_cooldown_but_never_the_capture_limit() {
        assert!(!triggered(50_000, false));
        assert!(triggered(50_001, false));
        assert!(triggered(16_667, true));
        let history = History::new();
        let end = Instant::now();
        assert_eq!(history.snapshot(end, false).unwrap().number, 1);
        assert!(
            history
                .snapshot(end + COOLDOWN - Duration::from_micros(1), false)
                .is_none()
        );
        for i in 2..=CAPTURES {
            assert_eq!(history.snapshot(end, true).unwrap().number, i);
        }
        assert!(history.snapshot(end + COOLDOWN, true).is_none());
    }
}
