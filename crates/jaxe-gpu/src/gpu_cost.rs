//! GPU work reductions default on. Individual overrides take precedence.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

fn selected(local: Option<&std::ffi::OsStr>, group: Option<&std::ffi::OsStr>) -> bool {
    local.or(group).is_none_or(|value| value == "1")
}

macro_rules! trial {
    ($name:ident, $key:literal) => {
        pub(crate) fn $name() -> bool {
            static ACTIVE: OnceLock<bool> = OnceLock::new();
            *ACTIVE.get_or_init(|| {
                selected(
                    std::env::var_os($key).as_deref(),
                    std::env::var_os("JAXE_GPU_WORK_REDUCTION").as_deref(),
                )
            })
        }
    };
}

trial!(blas, "JAXE_BATCH_STATIC_BLAS");
trial!(grouped, "JAXE_GROUP_TRANSITIONS");
trial!(skip_empty, "JAXE_EMPTY_GRIDS");
pub(crate) fn barriers() -> bool {
    crate::frame_lab::policy("barriers", grouped())
}

pub(crate) fn empty() -> bool {
    crate::frame_lab::policy("empty", skip_empty())
}

trial!(schedule, "JAXE_LIGHTING_SCHEDULE");
trial!(volumes, "JAXE_VOLUME_WORK");

pub(crate) static BLAS: AtomicU64 = AtomicU64::new(0);
pub(crate) static EARLY_UPLOADS: AtomicU64 = AtomicU64::new(0);
pub(crate) static UPLOAD_WAITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SHARED_UPLOAD_WAITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static UPLOAD_SIGNALS_SAVED: AtomicU64 = AtomicU64::new(0);
pub(crate) static FOLDED_UPLOADS: AtomicU64 = AtomicU64::new(0);
pub(crate) static RT_WAITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static TRANSITIONS: AtomicU64 = AtomicU64::new(0);
pub(crate) static DRAWS: AtomicU64 = AtomicU64::new(0);
pub(crate) static GRIDS: AtomicU64 = AtomicU64::new(0);
pub(crate) static WAITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static VOLUMES: AtomicU64 = AtomicU64::new(0);

/// Only the title's native recording layout submits its async lighting
/// lists. Keep explicit queue and compatibility choices authoritative.
pub fn prefer_native_compute() -> bool {
    // Retain native compute submissions for the no-RT replacement even
    // when the unrelated wait-folding experiment is disabled. Never split
    // a graphics command list or bypass title queue fences.
    (schedule()
        || (std::env::var_os("JAXE_LIGHTING_SCHEDULE").is_some_and(|v| v == "0")
            && selected(None, std::env::var_os("JAXE_GPU_WORK_REDUCTION").as_deref())
            && crate::shader_replace::contact_quality().is_some()))
        && !crate::barriers::legacy::enabled()
        && std::env::var_os("JAXE_IRRADIANCE_GUARD").is_none_or(|v| v != "1")
        && std::env::var_os("JAXE_CPU_BALANCED").is_none_or(|v| v != "0")
        && crate::queues::hw_compute()
}

// These are diagnostic counts, never inputs to scheduling. Only the
// optional trace increments atomics in the recording and submission paths.
pub(crate) mod gates {
    use super::*;
    pub(crate) fn enabled() -> bool {
        static TRACE: OnceLock<bool> = OnceLock::new();
        crate::perf_flags::trial(&TRACE, "JAXE_GPU_WORK_TRACE")
    }
    macro_rules! counters {
        ($($name:ident),+ $(,)?) => {
            $(pub(crate) static $name: AtomicU64 = AtomicU64::new(0);)+
            pub(super) fn report() {
                if enabled() {
                    tracing::info!($($name = $name.load(Relaxed),)+ "GPU eligibility totals");
                }
            }
        };
    }
    counters!(
        BARRIER_COMMANDS, BARRIER_GLOBALS, BARRIER_SINGLE, BARRIER_SIZE,
        BARRIER_SCOPE, BARRIER_LAYOUT, BARRIER_DUPLICATE, BARRIER_GROUP,
        BARRIER_DISABLED, GROUP_FOLDED, GROUP_SIZE_MISMATCH, GROUP_PAIR_MISMATCH,
        AHEAD_EMPTY, AHEAD_MIPS_ALONE, AHEAD_EVENTS,
        SHARED_ONLY, UNTOLD_ONLY, BOTH_COVERED, BOTH_STRONGER,
        WAIT_ZERO, WAIT_COVERED, WAIT_COMPLETE, WAIT_ISSUED,
        WRITER_WAITS, WRITER_REPEATS, WRITER_SKIPPED,
        ROW_EVICTED, ROW_PROMOTED, ROW_PROTECTED_HITS, ROW_RACED,
        BLAS_NO_DEST, BLAS_NO_RECIPE, BLAS_PAIRS, BLAS_RETIRE_BUSY, BLAS_RETIRE_STALE,
        BLAS_SLAB_SWITCH, BLAS_SLAB_EVICTED,
        BLAS_RETIRE_LOCKED, BLAS_RETIRE_PRESSURE, BLAS_PRESSURE_EVICTED,
        BLAS_CAPACITY, BLAS_LOOKUP_LOCKED, BLAS_HELD, BLAS_DIFFERENT_RECIPE,
        BLAS_NOT_RETAINED, BLAS_SEEN_INPUTS, BLAS_SEEN_RECIPE, BLAS_HISTORY_RESET,
        BLAS_MISS_LT64, BLAS_MISS_LT128, BLAS_MISS_LT512, BLAS_MISS_OLDER, BLAS_HISTORY_BUSY,
        PAIR_BUSY, PAIR_RECOVERED, PAIR_VALID, PAIR_REJECTED,
        BARRIER_FLAGS, BARRIER_NARROW, BARRIER_COMMON_MISSING,
        MIP_REGIONS, MIP_STAGED_BYTES,
    );
    #[inline]
    pub(crate) fn note(counter: &AtomicU64) {
        if enabled() {
            counter.fetch_add(1, Relaxed);
        }
    }
}

pub(crate) fn report() {
    gates::report();
    let (static_saved, static_restored) = crate::rt::recovery_counts();
    if blas() || barriers() || empty() || schedule() || volumes()
        || static_saved != 0 || static_restored != 0 || gates::enabled()
    {
        tracing::info!(
            static_saved,
            static_restored,
            early_uploads = EARLY_UPLOADS.load(Relaxed),
            upload_waits = UPLOAD_WAITS.load(Relaxed),
            shared_upload_waits = SHARED_UPLOAD_WAITS.load(Relaxed),
            upload_signals_saved = UPLOAD_SIGNALS_SAVED.load(Relaxed),
            fold_candidates = FOLDED_UPLOADS.load(Relaxed),
            packed_inputs = crate::cardmem::radeon::options().packed_reuse,
            batch_blas = BLAS.load(Relaxed),
            group_transitions = TRANSITIONS.load(Relaxed),
            rt_uav_elided = RT_WAITS.load(Relaxed),
            empty_grids = GRIDS.load(Relaxed),
            empty_draws = DRAWS.load(Relaxed),
            coalesced_waits = WAITS.load(Relaxed),
            volume_dispatches = VOLUMES.load(Relaxed),
            "GPU work reduction totals"
        );
    }
}

#[test]
fn gpu_work_defaults_on_and_respects_group_and_individual_rollback() {
    let on = Some(std::ffi::OsStr::new("1"));
    let off = Some(std::ffi::OsStr::new("0"));
    assert!(selected(None, None));
    assert!(selected(None, on));
    assert!(selected(on, off));
    assert!(!selected(None, off));
    assert!(!selected(off, None));
    assert!(!selected(off, on));
    assert!(!selected(Some("other".as_ref()), on));
    assert!(!selected(None, Some("other".as_ref())));
}

#[cfg(test)]
mod volume_tests;
