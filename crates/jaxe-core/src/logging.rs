//! One tracing setup for every binary.
//!
//! Filter with `JAXE_LOG` (falls back to `RUST_LOG`), e.g.
//! `JAXE_LOG=jaxe_loader=trace,info`. A plain release build logs info
//! and above whatever the filter asks for; a build with the `diagnostics`
//! feature can log every level and by default logs the layer's own debug
//! lines too.
//!
//! # Levels
//!
//! - `error`: something failed and has consequences the layer cannot
//!   cover (the device is removed, a call with no fallback fails).
//! - `warn`: something went wrong or is not supported and the layer fell
//!   back in a way that may show (a feature refused, a file missing, a view
//!   left null). Once per kind, with a count if it repeats; never for an
//!   expected event.
//! - `info`, what a release build shows: what is running (build, console,
//!   title, device, the settings and switches in effect, the upscaler),
//!   milestones (the world is running, the title exited), and the periodic
//!   frame line with the presents' timing. A few dozen lines at the start,
//!   then a few lines each report.
//! - `debug`, what a diagnostics build shows: the periodic reports of
//!   counters, once-per-kind notes, the debugging switches' states, and
//!   events that come at most a few hundred times a run.
//! - `trace`: one line per object, call or frame beyond that; shown only
//!   when `JAXE_LOG` asks for it.
//!
//! # Form
//!
//! - A message starts with its subject and a colon (`copy queue: ...`,
//!   `pipelines: ...`): the thing it is about, in plain words, not the
//!   module, which the target already names.
//! - Then what happened, in plain words. A report says what it counts and
//!   over what (`per frame`, `since the last line`).
//! - Every number has a label and a unit (`sent 12.3 MB/frame`,
//!   `waited 0.4 ms`); identifiers are fields (`hash=...`).
//! - No history and no commentary: no "as before", run names, or why the
//!   code is as it is. That is for comments.
//! - A count that shows a wrong premise when it is not 0 says `expected 0`.
//! - A long report continues on lines indented two spaces; no line much
//!   past 200 characters.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// The most verbose level this build can log.
const CAP: LevelFilter = if cfg!(feature = "diagnostics") {
    LevelFilter::TRACE
} else {
    LevelFilter::INFO
};

/// The filter without `JAXE_LOG`: info, and in a diagnostics build the
/// debug lines of the layer's own crates (every target starting `jaxe`).
const DEFAULT: &str = if cfg!(feature = "diagnostics") {
    "info,jaxe=debug"
} else {
    "info"
};

/// Errors and warnings logged so far, counted by [`Counter`] for the performance panel.
static ERRORS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WARNINGS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The errors and the warnings logged since the start (those the filter lets through).
pub fn counts() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (ERRORS.load(Relaxed), WARNINGS.load(Relaxed))
}

/// Counts each error and warning event it is given; writes nothing.
struct Counter;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Counter {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        use std::sync::atomic::Ordering::Relaxed;
        match *event.metadata().level() {
            tracing::Level::ERROR => {
                ERRORS.fetch_add(1, Relaxed);
            }
            tracing::Level::WARN => {
                WARNINGS.fetch_add(1, Relaxed);
            }
            _ => {}
        }
    }
}

pub fn init() {
    let asked = std::env::var("JAXE_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .ok();
    // A filter asked for lifts a release build's cap to debug: its counters' reports (pipelines, blobs) are debug.
    let cap = if asked.is_some() {
        CAP.max(LevelFilter::DEBUG)
    } else {
        CAP
    };
    let filter = asked
        .and_then(|v| EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| EnvFilter::new(DEFAULT));
    let _ = tracing_subscriber::registry()
        .with(cap)
        .with(filter)
        .with(Counter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(true)
                .with_writer(Lines),
        )
        .try_init();
}

/// Lines not yet written, and whether [`Lines`]' thread is at one.
static WAITING: Mutex<(VecDeque<Vec<u8>>, bool)> = Mutex::new((VecDeque::new(), false));
/// A line came; the last one is written.
static CAME: Condvar = Condvar::new();
static WRITTEN: Condvar = Condvar::new();

/// Writes the log on a thread of its own: a write to the log's file now and
/// then takes a tenth of a second, and the threads that log are a frame's.
/// A warning or error is on the file when its call returns, with all before
/// it, for the case that nothing runs after it.
struct Lines;
struct Line {
    at_once: bool,
}

/// Whether the thread runs (else every line is written by its caller).
fn thread() -> bool {
    static RUNS: OnceLock<bool> = OnceLock::new();
    *RUNS.get_or_init(|| {
        let write = || {
            let mut waiting = lock();
            loop {
                let Some(line) = waiting.0.pop_front() else {
                    waiting.1 = false;
                    WRITTEN.notify_all();
                    waiting = CAME.wait(waiting).unwrap_or_else(|e| e.into_inner());
                    continue;
                };
                waiting.1 = true;
                drop(waiting);
                let _ = std::io::stderr().write_all(&line);
                waiting = lock();
            }
        };
        std::thread::Builder::new().name("jaxe-log".into()).spawn(write).is_ok()
    })
}

fn lock() -> std::sync::MutexGuard<'static, (VecDeque<Vec<u8>>, bool)> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Waits until the lines logged so far are written, two seconds at most.
/// Call before the process ends.
pub fn flush() {
    let busy = |w: &mut (VecDeque<Vec<u8>>, bool)| !w.0.is_empty() || w.1;
    drop(WRITTEN.wait_timeout_while(lock(), Duration::from_secs(2), busy));
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Lines {
    type Writer = Line;

    fn make_writer(&'a self) -> Line {
        Line { at_once: true }
    }

    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> Line {
        Line { at_once: *meta.level() <= tracing::Level::WARN || !thread() }
    }
}

impl Write for Line {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        if self.at_once {
            flush();
            // An error here would make the subscriber print it, and panic.
            let _ = std::io::stderr().write_all(line);
        } else {
            lock().0.push_back(line.to_vec());
            CAME.notify_one();
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flush_waits_for_every_line() {
        assert!(thread());
        for _ in 0..100 {
            Line { at_once: false }.write_all(b"").unwrap();
        }
        flush();
        let waiting = lock();
        assert!(waiting.0.is_empty() && !waiting.1);
    }
}
