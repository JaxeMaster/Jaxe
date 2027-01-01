//! `JAXE_RT_FAST_TRACE=0|1|all|blas|tlas_fast` (off when unset): the flags the
//! host ray tracing structures are built with. Ported from a community build
//! (`renderfast.rs` `rt_flags`/`rt_built`, GPL-3.0-or-later as ours), which
//! took it from a newer tree's `rt.rs` `fast_trace_flags`.
//!
//! - unset: the title's flags. Only bench builds count commands in this mode.
//! - `0` / `report`: the title's flags, builds counted by kind.
//! - `1`: `PREFER_FAST_TRACE` in place of `PREFER_FAST_BUILD` on top levels and
//!   on bottom levels built without `ALLOW_UPDATE` (never refitted, so built once).
//! - `all`: on every build.
//! - `blas`: `PREFER_FAST_TRACE` ONLY on never-refitted bottom levels and
//!   `PREFER_FAST_BUILD` on per-frame top levels (faster TLAS rebuilds, fast BLAS trace).
//! - `tlas_fast`: `PREFER_FAST_BUILD` on top levels, title's flags on bottom levels.
//!
//! Applied in `rt::host_inputs`, which the prebuild and the build both go
//! through, so the sizes the title is told fit the build. The choice takes
//! only the level and `ALLOW_UPDATE`, which a structure's build and its
//! updates share, so an update keeps its build's flags. Same geometry, same
//! picture: a slower build, a faster trace.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const ALLOW_UPDATE: u32 = 0x1;
const ALLOW_COMPACTION: u32 = 0x2;
const PREFER_FAST_TRACE: u32 = 0x4;
const PREFER_FAST_BUILD: u32 = 0x8;
const PERFORM_UPDATE: u32 = 0x20;

/// None: unset; Some(0) counted only; Some(1) top levels and never-refitted
/// bottom levels; Some(2) every build; Some(3) never-refitted BLAS fast-trace
/// + TLAS fast-build; Some(4) TLAS fast-build only.
fn mode() -> Option<u8> {
    static MODE: OnceLock<Option<u8>> = OnceLock::new();
    *MODE.get_or_init(|| {
        let v = std::env::var("JAXE_RT_FAST_TRACE").ok()?;
        let m = match v.trim() {
            "" => return None,
            "0" | "report" => 0,
            "1" => 1,
            "all" | "2" => 2,
            "blas" | "3" => 3,
            "tlas_fast" | "tlas" | "4" => 4,
            other => {
                tracing::warn!(
                    value = other,
                    "JAXE_RT_FAST_TRACE: 0, 1, all, blas or tlas_fast; anything else is unset"
                );
                return None;
            }
        };
        let what = [
            "the title's build flags (builds counted)",
            "PREFER_FAST_TRACE on top levels and on bottom levels built without ALLOW_UPDATE",
            "PREFER_FAST_TRACE on every build",
            "PREFER_FAST_TRACE on never-refitted bottom levels and PREFER_FAST_BUILD on top levels",
            "PREFER_FAST_BUILD on top levels (title flags on bottom levels)",
        ];
        tracing::info!(
            "host ray tracing: JAXE_RT_FAST_TRACE={} {}; a line at exit",
            v.trim(),
            what[m as usize]
        );
        Some(m)
    })
}

/// `flags` (the title's) under `mode`: `PREFER_FAST_TRACE` / `PREFER_FAST_BUILD`
/// (the two exclude each other); every other flag as asked.
fn fast_trace_flags(mode: u8, top: bool, flags: u32) -> u32 {
    match mode {
        1 => {
            if top || flags & ALLOW_UPDATE == 0 {
                flags & !PREFER_FAST_BUILD | PREFER_FAST_TRACE
            } else {
                flags
            }
        }
        2 => flags & !PREFER_FAST_BUILD | PREFER_FAST_TRACE,
        3 => {
            if top {
                flags & !PREFER_FAST_TRACE | PREFER_FAST_BUILD
            } else if flags & ALLOW_UPDATE == 0 {
                flags & !PREFER_FAST_BUILD | PREFER_FAST_TRACE
            } else {
                flags
            }
        }
        4 => {
            if top {
                flags & !PREFER_FAST_TRACE | PREFER_FAST_BUILD
            } else {
                flags
            }
        }
        _ => flags,
    }
}

const KINDS: [&str; 7] = [
    "tlas_build", "tlas_update", "blas_dynamic", "blas_fixed", "blas_refit",
    "blas_rehydrate", "blas_fallback",
];
static BUILDS: [AtomicU64; KINDS.len()] = [const { AtomicU64::new(0) }; KINDS.len()];
static CHANGED: AtomicU64 = AtomicU64::new(0);

/// The flags the host is given for a structure of level `top` the title
/// asked `flags` of (prebuild and build alike).
#[inline]
pub(crate) fn flags(top: bool, flags: u32) -> u32 {
    let o = crate::native_trials::options();
    selected_flags(mode(), top, flags, o.dynamic, o.fixed)
}

fn fixed_candidate(mode: Option<u8>, top: bool, flags: u32) -> bool {
    // Includes rehydrates. Prebuild and recording see the same inputs.
    const MASK: u32 = ALLOW_UPDATE | PERFORM_UPDATE | ALLOW_COMPACTION
        | PREFER_FAST_TRACE | PREFER_FAST_BUILD;
    mode == Some(1) && !top && flags & MASK == PREFER_FAST_BUILD
}

fn selected_flags(mode: Option<u8>, top: bool, flags: u32, dynamic: bool, fixed: bool) -> u32 {
    if fixed && fixed_candidate(mode, top, flags) {
        return flags;
    }
    // Only the ordinary fast-trace policy leaves dynamic BLAS at title
    // preference. Keep explicit overrides authoritative, including report.
    if dynamic && mode == Some(1) && !top && flags & ALLOW_UPDATE != 0 {
        return flags & !PREFER_FAST_TRACE | PREFER_FAST_BUILD;
    }
    mode.map_or(flags, |m| fast_trace_flags(m, top, flags))
}

fn build_kind(top: bool, requested: u32, recorded: u32, rehydrate: bool) -> usize {
    match (top, recorded & PERFORM_UPDATE != 0, recorded & ALLOW_UPDATE != 0) {
        (true, false, _) => 0,
        (true, true, _) => 1,
        (false, false, _) if rehydrate => 5,
        (false, false, _) if requested & PERFORM_UPDATE != 0 => 6,
        (false, false, true) => 2,
        (false, false, false) => 3,
        (false, true, _) => 4,
    }
}

/// Keep zone classification in step with the actual command counters.
pub(crate) fn build_zone(requested: u32, recorded: u32, rehydrate: bool) -> &'static str {
    match build_kind(false, requested, recorded, rehydrate) {
        2 => "layer: RT BLAS build dynamic",
        3 => "layer: RT BLAS build fixed",
        4 => "layer: RT BLAS refit",
        5 => "layer: RT BLAS build rehydrate",
        6 => "layer: RT BLAS build fallback",
        _ => unreachable!("bottom level"),
    }
}

/// Count the actual command, including an update recorded as a full build.
pub(crate) fn built(top: bool, requested: u32, recorded: u32, rehydrate: bool) {
    if !cfg!(feature = "bench") && mode().is_none() {
        return;
    }
    if !top && requested & ALLOW_UPDATE != 0 && crate::native_trials::options().dynamic
        && mode() == Some(1) && recorded & PREFER_FAST_BUILD != 0
        && (requested ^ recorded) & (PREFER_FAST_TRACE | PREFER_FAST_BUILD) != 0 {
        crate::native_trials::DYNAMIC.fetch_add(1, Relaxed);
    }
    if crate::native_trials::options().fixed && fixed_candidate(mode(), top, requested)
        && recorded & (PREFER_FAST_BUILD | PREFER_FAST_TRACE) == PREFER_FAST_BUILD {
        crate::native_trials::FIXED.fetch_add(1, Relaxed);
    }
    let kind = build_kind(top, requested, recorded, rehydrate);
    BUILDS[kind].fetch_add(1, Relaxed);
    if (requested ^ recorded) & (PREFER_FAST_BUILD | PREFER_FAST_TRACE) != 0 {
        CHANGED.fetch_add(1, Relaxed);
    }
}

#[cfg(feature = "bench")]
pub(crate) fn append_profile(counts: &mut String) {
    use std::fmt::Write;
    for (name, value) in KINDS.iter().zip(&BUILDS) {
        let _ = write!(counts, " rt_{name}={}", value.load(Relaxed));
    }
    let _ = write!(counts, " rt_preference_changed={}", CHANGED.load(Relaxed));
}

#[cfg(test)]
mod tests {
    use super::fast_trace_flags;

    #[test]
    fn dynamic_build_and_update_keep_identical_preferences_and_policy_exclusions() {
        use super::{ALLOW_UPDATE, PERFORM_UPDATE, PREFER_FAST_TRACE, PREFER_FAST_BUILD, selected_flags};
        for flags in 0..64 {
            for mode in [None, Some(0), Some(1), Some(2), Some(3), Some(4)] {
                for top in [true, false] {
                    let before = selected_flags(mode, top, flags, false, false);
                    let actual = selected_flags(mode, top, flags, true, false);
                    if !top && flags & ALLOW_UPDATE != 0 && mode == Some(1) {
                        assert_eq!(actual, flags & !PREFER_FAST_TRACE | PREFER_FAST_BUILD);
                        assert_eq!(actual & !PERFORM_UPDATE,
                            selected_flags(mode, top, flags & !PERFORM_UPDATE, true, false));
                    } else {
                        assert_eq!(actual, before);
                    }
                }
            }
        }
    }

    #[test]
    fn fixed_only_preserves_requested_build_speed_on_immutable_uncompacted_blas() {
        for flags in 0..64 {
            for mode in [None, Some(0), Some(1), Some(2), Some(3), Some(4)] {
                for top in [true, false] {
                    for dynamic in [true, false] {
                        let before = super::selected_flags(mode, top, flags, dynamic, false);
                        let actual = super::selected_flags(mode, top, flags, dynamic, true);
                        if !top && mode == Some(1) && matches!(flags, 8 | 24) {
                            assert_eq!(actual, flags);
                            assert_ne!(actual, before);
                        } else {
                            assert_eq!(actual, before);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn classify_the_recorded_build_after_update_fallback() {
        assert_eq!(super::build_zone(0x21, 0x01, false), "layer: RT BLAS build fallback");
        assert_eq!(super::build_zone(0x01, 0x01, false), "layer: RT BLAS build dynamic");
        assert_eq!(super::build_zone(0, 0, true), "layer: RT BLAS build rehydrate");
        assert_eq!(super::build_zone(0, 0, false), "layer: RT BLAS build fixed");
        use super::{ALLOW_UPDATE, KINDS, PERFORM_UPDATE, build_kind};
        let update = ALLOW_UPDATE | PERFORM_UPDATE;
        for (top, ask, actual, rehydrate, expected) in [
            (false, 0, 0, true, "blas_rehydrate"),
            (false, 0, 4, false, "blas_fixed"),
            (false, ALLOW_UPDATE, ALLOW_UPDATE, false, "blas_dynamic"),
            (false, update, ALLOW_UPDATE, false, "blas_fallback"),
            (false, update, update, false, "blas_refit"),
            (true, update, update, false, "tlas_update"),
            (true, update, ALLOW_UPDATE, false, "tlas_build"),
        ] {
            assert_eq!(KINDS[build_kind(top, ask, actual, rehydrate)], expected);
        }
    }

    #[test]
    fn fast_trace_rewrite() {
        for top in [false, true] {
            assert_eq!(fast_trace_flags(0, top, 0x9), 0x9);
        }
        assert_eq!(
            fast_trace_flags(1, false, 0x8 | 0x2 | 0x10),
            0x4 | 0x2 | 0x10
        );
        assert_eq!(fast_trace_flags(1, false, 0x8 | 0x1), 0x8 | 0x1);
        assert_eq!(
            fast_trace_flags(1, false, 0x8 | 0x1 | 0x20),
            0x8 | 0x1 | 0x20
        );
        assert_eq!(fast_trace_flags(1, true, 0x8 | 0x1), 0x4 | 0x1);
        assert_eq!(
            fast_trace_flags(1, true, 0x8 | 0x1 | 0x20),
            0x4 | 0x1 | 0x20
        );
        assert_eq!(
            fast_trace_flags(2, false, 0x8 | 0x1 | 0x20),
            0x4 | 0x1 | 0x20
        );
        assert_eq!(fast_trace_flags(2, false, 0x0), 0x4);
        assert_eq!(fast_trace_flags(3, true, 0x4 | 0x1), 0x8 | 0x1);
        assert_eq!(fast_trace_flags(3, false, 0x8 | 0x2), 0x4 | 0x2);
        assert_eq!(fast_trace_flags(3, false, 0x8 | 0x1), 0x8 | 0x1);
        assert_eq!(fast_trace_flags(4, true, 0x4), 0x8);
        assert_eq!(fast_trace_flags(4, false, 0x8), 0x8);
    }
}
