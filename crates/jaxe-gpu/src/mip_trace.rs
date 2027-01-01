//! One diagnostic drive, using the exact flyby clock. Each writer owns
//! a chunk at a time. No formatting, file I/O or waiting for the recorder
//! on a frame thread. Discard captures with drops or a missing footer.

use std::cell::Cell;
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows_sys::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId};
use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

const CHUNK: usize = 1024;
const CHUNKS: usize = 2048;

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Heap,
    Virtual,
    Reuse,
    Storage,
    Residency,
    CloseList,
    Submit,
    Enqueue,
    Worker,
    Texture,
    Present,
    Fence,
    Wait,
    OtherWait,
    Release,
    FailedRelease,
}

struct Event {
    start_ns: u64,
    end_ns: u64,
    value: u64,
    cycles: u64,
    tid: u32,
    kind: Kind,
}

struct Trace {
    origin: OnceLock<Instant>,
    stopped: AtomicBool,
    next: AtomicUsize,
    dropped: AtomicUsize,
    labels: RandomState,
    chunks: Vec<Mutex<Vec<Event>>>,
}

static TRACE: OnceLock<Trace> = OnceLock::new();
thread_local! {
    static SLOT: Cell<usize> = const { Cell::new(usize::MAX) };
}

pub fn requested() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_MIP_TRACE").is_ok_and(|v| v.trim() == "1"))
}

impl Trace {
    fn new(count: usize) -> io::Result<Self> {
        let mut chunks = Vec::new();
        chunks.try_reserve_exact(count).map_err(io::Error::other)?;
        for _ in 0..count {
            let mut rows = Vec::new();
            rows.try_reserve_exact(CHUNK).map_err(io::Error::other)?;
            chunks.push(Mutex::new(rows));
        }
        Ok(Self {
            origin: OnceLock::new(),
            stopped: AtomicBool::new(false),
            next: AtomicUsize::new(0),
            dropped: AtomicUsize::new(0),
            labels: RandomState::new(),
            chunks,
        })
    }

    fn push(&self, slot: &Cell<usize>, event: Event) {
        let mut index = slot.get();
        if index == usize::MAX {
            index = self.next.fetch_add(1, Ordering::Relaxed);
            slot.set(index);
        }
        if let Some(chunk) = self.chunks.get(index)
            && let Ok(mut rows) = chunk.try_lock()
            && !self.stopped.load(Ordering::Acquire)
        {
            rows.push(event);
            if rows.len() == CHUNK {
                slot.set(usize::MAX);
            }
            return;
        }
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    fn drain(&self, mut out: impl Write) -> io::Result<()> {
        self.stopped.store(true, Ordering::Release);
        writeln!(out, "start_ns,end_ns,thread,kind,value,cycles")?;
        let mut count = 0usize;
        for chunk in &self.chunks {
            let rows = std::mem::take(&mut *chunk.lock().unwrap_or_else(|e| e.into_inner()));
            count += rows.len();
            for e in rows {
                writeln!(
                    out,
                    "{},{},{},{:?},{},{}",
                    e.start_ns, e.end_ns, e.tid, e.kind, e.value, e.cycles
                )?;
            }
        }
        writeln!(
            out,
            "# events={count} dropped={}",
            self.dropped.load(Ordering::Relaxed)
        )?;
        out.flush()
    }
}

/// Reserve space before timing, including the first frame callback.
pub fn arm() -> io::Result<()> {
    TRACE
        .set(Trace::new(CHUNKS)?)
        .map_err(|_| io::Error::other("already armed"))
}

pub fn start(first_frame: Instant) {
    if let Some(trace) = TRACE.get() {
        let _ = trace.origin.set(first_frame);
    }
}

/// Only the driver calls this after its reporter finishes. Never replace
/// a prior trace if the same directory is accidentally used twice.
pub fn finish(dir: &Path) -> io::Result<()> {
    if let Some(trace) = TRACE.get() {
        trace.stopped.store(true, Ordering::Release);
        let file = std::fs::File::create_new(dir.join("mip-trace.csv"))?;
        trace.drain(io::BufWriter::with_capacity(256 << 10, file))?;
    }
    Ok(())
}

pub struct Span {
    trace: &'static Trace,
    origin: Instant,
    start_ns: u64,
    initial_cycles: Option<u64>,
    kind: Kind,
    value: u64,
}

fn cycles() -> Option<u64> {
    let mut value = 0;
    // SAFETY: pseudo-handle for this thread and a live output word.
    (unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut value) } != 0).then_some(value)
}

pub fn span(kind: Kind, value: u64) -> Option<Span> {
    let trace = TRACE.get()?;
    let origin = *trace.origin.get()?;
    if trace.stopped.load(Ordering::Acquire) {
        return None;
    }
    let initial_cycles = match kind {
        Kind::Heap | Kind::Residency | Kind::Fence => cycles(),
        _ => None,
    };
    Some(Span {
        trace,
        origin,
        start_ns: origin.elapsed().as_nanos() as u64,
        initial_cycles,
        kind,
        value,
    })
}

impl Span {
    /// Keep a timeout or alertable completion separate from an acquisition.
    pub fn other_wait(&mut self) {
        self.kind = Kind::OtherWait;
    }

    pub fn failed_release(&mut self) {
        self.kind = Kind::FailedRelease;
    }

    pub(crate) fn outcome(&mut self, kind: Kind) {
        self.kind = kind;
    }

    pub(crate) fn regions(&mut self, count: usize) {
        self.value = count as u64;
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        let end_ns = self.origin.elapsed().as_nanos() as u64;
        let ns = end_ns.saturating_sub(self.start_ns);
        if (matches!(self.kind, Kind::Wait | Kind::OtherWait) && ns < 100_000)
            || (matches!(self.kind, Kind::Fence | Kind::CloseList) && ns < 25_000)
            || self.trace.stopped.load(Ordering::Acquire)
        {
            return;
        }
        let value = match self.kind {
            Kind::Wait | Kind::OtherWait | Kind::Release | Kind::FailedRelease => {
                self.trace.labels.hash_one(self.value)
            }
            _ => self.value,
        };
        let event = Event {
            start_ns: self.start_ns,
            end_ns,
            kind: self.kind,
            value,
            // SAFETY: returns the calling thread ID.
            tid: unsafe { GetCurrentThreadId() },
            cycles: self
                .initial_cycles
                .and_then(|a| cycles()?.checked_sub(a))
                .unwrap_or(0),
        };
        SLOT.with(|slot| self.trace.push(slot, event));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_bounds_storage_and_reports_drops_only_when_drained() {
        let trace = Trace::new(1).unwrap();
        let slot = Cell::new(usize::MAX);
        for i in 0..CHUNK + 1 {
            trace.push(
                &slot,
                Event {
                    start_ns: i as u64,
                    end_ns: i as u64 + 1,
                    tid: 4,
                    kind: Kind::Wait,
                    value: 9,
                    cycles: 0,
                },
            );
        }
        assert_eq!(trace.chunks[0].lock().unwrap().len(), CHUNK);
        let mut bytes = vec![];
        trace.drain(&mut bytes).unwrap();
        let csv = String::from_utf8(bytes).unwrap();
        assert_eq!(csv.lines().count(), CHUNK + 2);
        assert!(csv.ends_with("# events=1024 dropped=1\n"));
        assert_eq!(trace.chunks[0].lock().unwrap().capacity(), 0);
    }
}
