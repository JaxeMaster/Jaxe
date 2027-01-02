//! Boot milestones and progress of actual base-frame Present calls.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static PRESENTS: AtomicU64 = AtomicU64::new(0);

/// Shared monotonic clock for the loader and rendering threads.
pub fn boot(stage: &'static str) {
    let elapsed_ms = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
    tracing::info!(stage = %stage, elapsed_ms, "boot");
}

pub(crate) fn presented() {
    if PRESENTS.fetch_add(1, Relaxed) == 0 {
        boot("first_present");
    }
}

/// Successful base presents since launch, including the first loading frame.
pub fn presents() -> u64 {
    PRESENTS.load(Relaxed)
}

/// Flush the partial reporting window on a normal return from the title.
pub fn finish() {
    crate::mips::report_allocations();
    crate::host::report_hitches();
}
