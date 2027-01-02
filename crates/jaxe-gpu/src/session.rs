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

pub(crate) fn presents() -> u64 {
    PRESENTS.load(Relaxed)
}

/// Flush the partial reporting window on a normal return from the title.
pub fn finish() {
    crate::mips::report_allocations();
    crate::host::report_hitches();
}

/// Let Windows RADV finish work already sent before process teardown.
/// A fixed snapshot and a single deadline also bound exits with a late
/// producer or a queue waiting on a signal the title will never send.
pub fn drain_on_exit() {
    let Some(fences) = crate::host::exit_fences() else {
        return;
    };
    let start = Instant::now();
    loop {
        let pending = fences
            .iter()
            .flatten()
            .filter(|(_, target)| *target != 0)
            .map(|(fence, target)| {
                // SAFETY: the initialized host and queues live until process exit.
                (unsafe { fence.GetCompletedValue() }, *target)
            });
        if !wait_for_exit(pending, start.elapsed().as_millis()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn wait_for_exit(fences: impl IntoIterator<Item = (u64, u64)>, elapsed_ms: u128) -> bool {
    if elapsed_ms >= 200 {
        return false;
    }
    let mut pending = false;
    for (done, target) in fences {
        if done == u64::MAX {
            return false;
        }
        pending |= done < target;
    }
    pending
}

#[test]
fn exit_wait_has_one_deadline_for_all_queues_and_stops_on_removal() {
    assert!(!wait_for_exit([], 0));
    assert!(!wait_for_exit([(12, 12), (8, 7)], 0));
    assert!(wait_for_exit([(12, 12), (7, 8)], 199));
    assert!(!wait_for_exit([(12, 13), (7, 8)], 200));
    assert!(!wait_for_exit([(12, 13), (u64::MAX, 8)], 1));
}
