//! Draws, dispatches and indirect executions the layer did not run, by reason, counted over the whole time between
//! two frame lines and said at info level where any were (#11: vehicles vanishing from the road). The frame line's
//! own drop counts are per frame over the one second before it, rounded: a draw dropped for a second or less in the
//! other four seconds of the five never shows there, nor does one dropped in a tenth of the frames of that second.
//! This line says what the frame line cannot: whether, when a player saw something vanish, the layer dropped a draw
//! at all, and why (a pipeline being made under smooth compiles, a pipeline left out by a workaround, one that could
//! not be made, or a draw whose pipeline was there).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// What was not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    /// A draw, an indexed draw or a mesh dispatch.
    Draw = 0,
    /// A compute dispatch.
    Dispatch = 1,
    /// An indirect execution (draws or dispatches in the title's buffer).
    Indirect = 2,
}

/// Why it was not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// Its host pipeline was still being made (smooth compiles drop the draw until it is).
    BeingMade = 0,
    /// Its pipeline is left out by the AMD driver crash workaround (`JAXE_AMD_LEAVE_OUT`: two mesh programs and the
    /// dive's draw by default).
    AmdCrash = 1,
    /// Its pipeline is left out by the AMD breakable-glass prepass workaround (`JAXE_AMD_GLASS_PREPASS`).
    AmdGlass = 2,
    /// Its pipeline is left out by name (`JAXE_LEAVE_OUT`, `JAXE_SKIP_PIPELINES`).
    Named = 3,
    /// Its host pipeline could not be made (a translation or the driver refused it).
    NotMade = 4,
    /// Its host pipeline was there (or none applies): binding, inputs or arguments failed.
    Other = 5,
}

const OPS: usize = 3;
const WHYS: usize = 6;

const OP_NAMES: [&str; OPS] = ["draws", "dispatches", "indirect executions"];
const WHY_NAMES: [&str; WHYS] = [
    "pipeline being made",
    "left out by the AMD crash workaround (JAXE_AMD_LEAVE_OUT)",
    "left out by the AMD glass prepass workaround (JAXE_AMD_GLASS_PREPASS)",
    "left out by name (JAXE_LEAVE_OUT, JAXE_SKIP_PIPELINES)",
    "pipeline could not be made",
    "other (binding, inputs or arguments)",
];

static COUNTS: [[AtomicU64; WHYS]; OPS] = [const { [const { AtomicU64::new(0) }; WHYS] }; OPS];

/// Counts one `op` not run for `why`.
pub(crate) fn note(op: Op, why: Why) {
    COUNTS[op as usize][why as usize].fetch_add(1, Relaxed);
}

/// The counts since the last call.
fn take() -> [[u64; WHYS]; OPS] {
    COUNTS.each_ref().map(|op| op.each_ref().map(|n| n.swap(0, Relaxed)))
}

/// The line for `counts` over `secs` seconds and `frames` frames; `None` where nothing was dropped.
fn line(counts: &[[u64; WHYS]; OPS], secs: f64, frames: u64) -> Option<String> {
    let parts: Vec<String> = counts
        .iter()
        .zip(OP_NAMES)
        .filter_map(|(by, name)| {
            let all: u64 = by.iter().sum();
            if all == 0 {
                return None;
            }
            let whys: Vec<String> =
                by.iter().zip(WHY_NAMES).filter(|(n, _)| **n > 0).map(|(n, why)| format!("{why} {n}")).collect();
            Some(format!("{name} {all} ({})", whys.join(", ")))
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(format!("not run by the layer in the last {secs:.1} s ({frames} frames), in all: {}", parts.join("; ")))
}

/// Says the counts since the last call, over `secs` seconds and `frames` frames, where any were dropped.
pub(crate) fn report(secs: f64, frames: u64) {
    if let Some(line) = line(&take(), secs, frames) {
        tracing::info!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_dropped_says_nothing() {
        assert_eq!(line(&[[0; WHYS]; OPS], 5.0, 300), None);
    }

    #[test]
    fn totals_by_kind_and_reason_unrounded() {
        let mut counts = [[0; WHYS]; OPS];
        counts[Op::Draw as usize][Why::BeingMade as usize] = 37;
        counts[Op::Draw as usize][Why::AmdCrash as usize] = 3;
        counts[Op::Indirect as usize][Why::Other as usize] = 1;
        assert_eq!(
            line(&counts, 5.04, 212).as_deref(),
            Some(
                "not run by the layer in the last 5.0 s (212 frames), in all: draws 40 (pipeline being made 37, left \
                 out by the AMD crash workaround (JAXE_AMD_LEAVE_OUT) 3); indirect executions 1 (other (binding, inputs or arguments) 1)"
            )
        );
    }

    #[test]
    fn noted_counts_are_taken_once() {
        // The only test touching the statics.
        note(Op::Dispatch, Why::NotMade);
        note(Op::Dispatch, Why::NotMade);
        let taken = take();
        assert_eq!(taken[Op::Dispatch as usize][Why::NotMade as usize], 2);
        assert_eq!(take(), [[0; WHYS]; OPS]);
    }
}
