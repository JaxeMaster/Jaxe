//! Experimental scheduling and activity counters. Read switches once, before recording.
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| jaxe_core::config::frame_feature("JAXE_FRAME_WORK"))
}

// Keep the saved tier separate from environment overrides. A title relaunch must
// read the new F10 choice instead of inheriting switches from the old process.
static SCREEN_TIER: OnceLock<&'static str> = OnceLock::new();

pub fn select_screen_lighting(tier: &'static str) {
    if !matches!(tier, "low" | "medium" | "high") {
        return;
    }
    if std::env::var("JAXE_RT").is_ok_and(|v| !v.trim().eq_ignore_ascii_case("off"))
        || std::env::var("JAXE_SCREEN_LIGHT").is_ok_and(|v| v != "1")
    {
        tracing::info!(tier, "manual ray or screen lighting switch overrides saved lighting");
        return;
    }
    if SCREEN_TIER.set(tier).is_ok() {
        tracing::info!(tier, "experimental screen lighting selected with host ray tracing off");
    }
}

pub(crate) fn screen_tier() -> Option<&'static str> {
    SCREEN_TIER.get().copied()
}

/// The startup choice is shared by the loader, GPU policies and shader variants.
pub fn ray_setting() -> Option<String> {
    if screen_tier().is_some() {
        Some("off".to_owned())
    } else {
        std::env::var("JAXE_RT").ok()
    }
}

pub(crate) static PAUSE_RAYS: AtomicBool = AtomicBool::new(false);
static RAY_HISTORY: AtomicBool = AtomicBool::new(false);

/// A history discontinuity is consumed once by the active upscaler.
pub(crate) fn take_ray_reset() -> bool {
    RAY_HISTORY.load(Relaxed) && RAY_HISTORY.swap(false, std::sync::atomic::Ordering::AcqRel)
}

fn changed_rays() {
    if crate::rt::standby_trial() {
        RAY_HISTORY.store(true, std::sync::atomic::Ordering::Release);
    }
}
pub(crate) static WIREFRAME: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum Event {
    DrawBarrier,
    ComputeBarrier,
    Mixed,
    Unknown,
    Indirect,
    Other,
    Rehydrate,
    Retired,
    Synchronous,
    RowsHit,
    RowsMiss,
    Evicted,
    Rebar,
    Pending,
    Urgent,
    Scratch,
    Empty,
    Feedback,
    Wire,
    RaysOff,
}
pub(crate) use Event::*;
static COUNTERS: [AtomicU64; 20] = [const { AtomicU64::new(0) }; 20];
pub(crate) fn note(e: Event) {
    COUNTERS[e as usize].fetch_add(1, Relaxed);
}
pub(crate) fn report() {
    crate::gpu_cost::report();
    if !enabled() {
        return;
    }
    let n = |e: Event| COUNTERS[e as usize].load(Relaxed);
    tracing::info!(
        draw = n(DrawBarrier),
        compute = n(ComputeBarrier),
        mixed = n(Mixed),
        unknown = n(Unknown),
        indirect = n(Indirect),
        other = n(Other),
        "shader barrier producer scope"
    );
    tracing::info!(
        static_blas = n(Rehydrate),
        async_release = n(Retired),
        sync_fallback = n(Synchronous),
        mip_hits = n(RowsHit),
        mip_misses = n(RowsMiss),
        idle_evictions = n(Evicted),
        rebar = n(Rebar),
        pressure_credit = n(Pending),
        urgent = n(Urgent),
        scratch = n(Scratch),
        empty = n(Empty),
        feedback = n(Feedback),
        wire = n(Wire),
        rt_paused = n(RaysOff),
        "frame work activity"
    );
}

pub fn wire_available() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| jaxe_core::config::frame_feature("JAXE_INSPECT_WIRE"))
}
pub fn wire() -> bool {
    WIREFRAME.load(Relaxed)
}
pub fn rays() -> Option<bool> {
    crate::rt::armed().then(|| !PAUSE_RAYS.load(Relaxed))
}
pub fn toggle_wire() {
    if wire_available() {
        WIREFRAME.fetch_xor(true, Relaxed);
    }
}
pub fn toggle_rays() {
    if crate::rt::armed() {
        PAUSE_RAYS.fetch_xor(true, Relaxed);
        changed_rays();
    }
}

/// Discard only the session overrides. The launch settings and RT capability still apply.
pub fn reset_inspection() {
    if PAUSE_RAYS.swap(false, Relaxed) {
        changed_rays();
    }
    WIREFRAME.store(false, Relaxed);
    crate::nodof::reset_depth_of_field();
}

pub(crate) fn feedback() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| jaxe_core::config::frame_feature("JAXE_SAMPLER_FEEDBACK"))
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "isolated process with JAXE_RT_START_PAUSED=1"]
    fn starting_paused_and_resetting_requests_one_fresh_history() {
        crate::rt::start_standby();
        assert!(super::PAUSE_RAYS.load(super::Relaxed));
        super::reset_inspection();
        assert!(!super::PAUSE_RAYS.load(super::Relaxed));
        assert!(super::take_ray_reset());
        assert!(!super::take_ray_reset());
    }
    #[test]
    fn inspection_is_available_without_changing_normal_rendering() {
        assert_eq!(
            super::wire_available(),
            jaxe_core::config::frame_feature("JAXE_INSPECT_WIRE")
        );
        assert!(!super::wire());
        assert!(!super::PAUSE_RAYS.load(super::Relaxed));
        assert_eq!(
            super::enabled(),
            jaxe_core::config::frame_feature("JAXE_FRAME_WORK")
        );
        assert_eq!(
            super::feedback(),
            jaxe_core::config::frame_feature("JAXE_SAMPLER_FEEDBACK")
        );
    }
}

pub use crate::nodof::{depth_of_field, toggle_depth_of_field};
