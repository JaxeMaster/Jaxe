#![allow(dead_code)]

//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Every optimization defaults to ON; set `<FLAG>=0` or `<FLAG>=off` to
//! disable it for A/B testing without rebuilding.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Keep the aim and combat streaming changes together for comparisons.
#[inline]
pub(crate) fn aim_streaming() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "JAXE_AIM_STREAMING", "aim and combat streaming")
}

/// Whether a flag's value leaves its optimization on: unset, or anything but
/// `0` / `off`. The value is trimmed first: `set JAXE_OPT_FENCE_WAIT=0 ` in a
/// `.cmd` keeps the space, and the switch must still turn the path off.
fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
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

/// Skip re-stating a whole-texture layout the texture is already in, across
/// title `Barrier` calls within the same host list
/// (`JAXE_BARRIER_CROSS_DEDUP=0` turns it off).
#[inline]
pub(crate) fn barrier_cross_dedup() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    barrier_dedup()
        && env_bool(&ON, "JAXE_BARRIER_CROSS_DEDUP", "cross-call texture barrier dedup")
}

/// Deduplicate and coalesce redundant `D3D12_TEXTURE_BARRIER` entries within a
/// single title `Barrier()` call (`JAXE_BARRIER_TEX_DEDUP=0` turns it off).
#[inline]
pub(crate) fn barrier_tex_dedup() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    barrier_dedup()
        && env_bool(
            &ON,
            "JAXE_BARRIER_TEX_DEDUP",
            "within-call texture barrier dedup",
        )
}

/// The view heap's fast paths: a slot's stride is not written to the card
/// memory again when it holds the same value, and a slot that is not a
/// buffer view does not take the heap's lock (`JAXE_OPT_VIEW_MIRROR=0` turns
/// it off).
#[inline]
pub(crate) fn opt_view_mirror() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "JAXE_OPT_VIEW_MIRROR",
        "the view heap's lock-free fast paths",
    )
}

/// Narrow conservative SYNC_ALL masks on title global barriers to the
/// shader stages their accesses name (`JAXE_BARRIER_NARROW_SYNC=0` turns
/// it off).
#[inline]
pub(crate) fn barrier_narrow_sync() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    barrier_dedup()
        && env_bool(&ON, "JAXE_BARRIER_NARROW_SYNC", "narrow sync masks on title barriers")
}

/// Chain-collapse redundant adjacent global barriers within a single title
/// `Barrier()` call (`JAXE_BARRIER_CHAIN_COLLAPSE=0` turns it off).
#[inline]
pub(crate) fn barrier_chain_collapse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    barrier_dedup()
        && env_bool(&ON, "JAXE_BARRIER_CHAIN_COLLAPSE", "global barrier chain collapse")
}

/// Whether to install the title's native fence wait detour on supported builds.
pub fn opt_fence_wait() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "JAXE_OPT_FENCE_WAIT", "title fence wait")
}

#[cfg(test)]
mod tests {
    use super::flag_on;
    use std::ffi::OsStr;

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new(""))));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n"] {
            assert!(
                !flag_on(Some(OsStr::new(v))),
                "{v:?} should turn the flag off"
            );
        }
    }
}

/// Range-aware texture barrier dedup within one title call
/// (`JAXE_BARRIER_RANGE_DEDUP=0` turns it off; off with `barrier_dedup()`).
#[inline]
pub(crate) fn barrier_range_dedup() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    barrier_dedup() && env_bool(&ON, "JAXE_BARRIER_RANGE_DEDUP", "range-aware texture barrier dedup")
}

/// Texture events' upload arenas (`crate::texevents`): one thread makes the next arena while the others wait for it,
/// arenas made and not needed are kept as spares (`JAXE_UPLOAD_ARENA_SHARED`, default on; from larp 1.3.2-rc.4 /
/// VODKA 0.6.1). Off: every thread short of room makes an arena of its own and all but one are let go.
#[inline]
pub(crate) fn upload_arena_shared() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "JAXE_UPLOAD_ARENA_SHARED", "shared texture upload arenas")
}

/// With shared arenas: the next arena is made in the background once a quarter of the current one is cut
/// (`JAXE_UPLOAD_ARENA_AHEAD`, default on).
#[inline]
pub(crate) fn upload_arena_ahead() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "JAXE_UPLOAD_ARENA_AHEAD", "background texture upload arena refill")
}

/// The priority a pipeline worker takes while a draw waits for the pipeline it
/// makes: `JAXE_WAIT_BOOST=above` / `highest` lifts it over the title's own
/// threads (capped at above normal by the title priority clamp), so they do not
/// keep it off a processor while the render thread waits; unset: normal, as
/// before. Our take on victory-bogdy V2.4's wait boost of the threads the title
/// waits for (GPL-3.0-or-later).
pub(crate) fn wait_boost_level() -> windows::Win32::System::Threading::THREAD_PRIORITY {
    use windows::Win32::System::Threading::*;
    static LEVEL: OnceLock<i32> = OnceLock::new();
    THREAD_PRIORITY(*LEVEL.get_or_init(|| {
        let level = level_of(std::env::var("JAXE_WAIT_BOOST").ok().as_deref()).unwrap_or(THREAD_PRIORITY_NORMAL.0);
        tracing::info!(level, "perf: pipeline worker priority while a draw waits (JAXE_WAIT_BOOST)");
        level
    }))
}

/// `above` / `highest` to their priority levels; anything else: none.
fn level_of(v: Option<&str>) -> Option<i32> {
    use windows::Win32::System::Threading::*;
    match v.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("above" | "1") => Some(THREAD_PRIORITY_ABOVE_NORMAL.0),
        Some("highest" | "2") => Some(THREAD_PRIORITY_HIGHEST.0),
        _ => None,
    }
}

/// Give the dedicated submit worker and the threads it can wait on
/// independent controls. Keep the existing highest submit priority and
/// inherited helper priority unless the launcher selected a matching SKU.
/// See VIctory-INTEL 80c70b71 and vodka e4ac1e54.
pub(crate) fn helper_priority() {
    apply_priority("JAXE_HELPER_PRIORITY", None);
}

pub(crate) fn submit_priority() {
    use windows::Win32::System::Threading::THREAD_PRIORITY_HIGHEST;
    apply_priority("JAXE_SUBMIT_AHEAD_PRIORITY", Some(THREAD_PRIORITY_HIGHEST.0));
}

fn apply_priority(key: &str, fallback: Option<i32>) {
    use windows::Win32::System::Threading::*;
    let Some(level) = level_of(std::env::var(key).ok().as_deref()).or(fallback) else {
        return;
    };
    // SAFETY: this is the current worker's pseudo-handle, used only at startup.
    if let Err(error) = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(level)) } {
        tracing::warn!(key, level, %error, "could not set worker priority");
    } else {
        tracing::info!(key, level, "worker priority selected");
    }
}

/// `JAXE_RECYCLE_PRIORITY=above` / `highest`: the command list recyclers, which
/// the submitting thread always waits for (fork and join), run at that priority
/// so the title's raised threads do not hold the join up. Unset: as spawned.
pub(crate) fn raise_recycler() {
    static LEVEL: OnceLock<Option<i32>> = OnceLock::new();
    let level = *LEVEL.get_or_init(|| {
        let l = level_of(std::env::var("JAXE_RECYCLE_PRIORITY").ok().as_deref());
        if let Some(level) = l {
            tracing::info!(level, "perf: list recyclers raised (JAXE_RECYCLE_PRIORITY)");
        }
        l
    });
    if let Some(level) = level {
        // SAFETY: this thread's own pseudo handle.
        unsafe {
            use windows::Win32::System::Threading::*;
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(level));
        }
    }
}

#[test]
fn boost_levels_parse() {
    assert_eq!(level_of(Some(" above ")), Some(1));
    assert_eq!(level_of(Some("HIGHEST")), Some(2));
    assert_eq!(level_of(Some("0")), None);
    assert_eq!(level_of(None), None);
}

#[inline]
pub(crate) fn persistent_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "JAXE_PERSISTENT_TABLES", "persistent tables")
}

#[inline]
pub(crate) fn stage_barriers() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "JAXE_STAGE_BARRIERS", "stage barriers")
}

#[inline]
pub(crate) fn refresh_pages() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "JAXE_REFRESH_PAGES", "refresh pages")
}

#[inline]
pub(crate) fn upload_ahead() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "JAXE_UPLOAD_AHEAD", "upload ahead")
}

/// A depth texture's colour twin is made when something first needs it, not
/// with the texture's host copy (`JAXE_LAZY_TWINS=0`: with it). The title
/// writes unordered access views of its whole pool of local shadow maps when
/// it makes them, 266 MB of twins, and takes few of them into that access.
/// Not on AMD, which keeps making them at once.
#[inline]
pub(crate) fn lazy_twins() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    !jaxe_shader::emit::host_is_amd_vendor()
        && env_bool(&ON, "JAXE_LAZY_TWINS", "depth twins made at their first use")
}

/// A depth texture with unordered access that the title only takes out of the
/// layout it created it in has no host copy until something uses it
/// (`JAXE_LAZY_DEPTH=0`: made there). The title takes its whole pool of local
/// shadow maps out of it at once, 104 slots of three textures each, and
/// draws few of them. Not on AMD, which keeps making them there.
#[inline]
pub(crate) fn lazy_depth() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    !jaxe_shader::emit::host_is_amd_vendor()
        && env_bool(&ON, "JAXE_LAZY_DEPTH", "shadow maps made at first use")
}

#[inline]
pub(crate) fn packed_shaders() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "JAXE_PACKED_SHADERS", "packed shaders")
}
