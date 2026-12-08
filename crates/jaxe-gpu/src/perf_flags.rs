#![allow(dead_code)]

//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Every optimization defaults to ON; set `<FLAG>=0` or `<FLAG>=off` to
//! disable it for A/B testing without rebuilding.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = std::env::var_os(var)
            .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"));
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

#[inline]
pub(crate) fn fast_heap_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "JAXE_FAST_HEAP_TABLES", "fast heap table cache")
}

/// Deduplicate and coalesce redundant `D3D12_GLOBAL_BARRIER` entries within a
/// single title `Barrier()` call (`JAXE_BARRIER_DEDUP=0` turns it off).
#[inline]
pub(crate) fn barrier_dedup() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "JAXE_BARRIER_DEDUP", "global barrier deduplication")
}
