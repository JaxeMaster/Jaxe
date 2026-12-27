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
trial!(barriers, "JAXE_GROUP_TRANSITIONS");
trial!(empty, "JAXE_EMPTY_GRIDS");
trial!(schedule, "JAXE_LIGHTING_SCHEDULE");
trial!(volumes, "JAXE_VOLUME_WORK");

pub(crate) static BLAS: AtomicU64 = AtomicU64::new(0);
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
    (schedule() || crate::shader_replace::contact_quality().is_some())
        && !crate::barriers::legacy::enabled()
        && std::env::var_os("JAXE_IRRADIANCE_GUARD").is_none_or(|v| v != "1")
        && std::env::var_os("JAXE_CPU_BALANCED").is_none_or(|v| v != "0")
        && crate::queues::hw_compute()
}

pub(crate) fn report() {
    if blas() || barriers() || empty() || schedule() || volumes() {
        tracing::info!(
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
