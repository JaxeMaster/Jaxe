//! AMD lighting diagnostics count recorded work, not visible artifacts.
use crate::host::HostList;
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
static SYNC: OnceLock<bool> = OnceLock::new();
static KEEP: OnceLock<bool> = OnceLock::new();

fn sync() -> bool {
    *SYNC.get_or_init(|| std::env::var("JAXE_LIGHTING_SYNC").as_deref() == Ok("1"))
}

pub(crate) fn chain_role(hash: &str) -> Option<&'static str> {
    Some(match hash {
        "f22a76fcb967ee59" => "probe_trace",
        "b48d48f8304e5bd3" => "probe_miss",
        "6bb493a39685ddcc" => "probe_inject",
        "8cb27ccf2d50c606" | "17e736204a05a105" => "probe_filter",
        "51b2cf55e244b3f5" => "probe_response",
        "34fb51b8a0312e82" => "probe_temporal",
        "11eeb27c2d15980d" => "tile_lights",
        _ if gather(hash) => "probe_gather",
        _ => return None,
    })
}

fn chain_sync() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_PROBE_CHAIN_SYNC").as_deref() == Ok("1"))
}

// An explicit gather setting overrides the chain default in both directions.
fn chain_wait(hash: &str, chain: bool, gather_override: Option<bool>) -> bool {
    if gather(hash) {
        gather_override.unwrap_or(chain)
    } else {
        chain && chain_role(hash).is_some()
    }
}
fn gather_override() -> Option<bool> {
    static OPTION: OnceLock<Option<bool>> = OnceLock::new();
    *OPTION.get_or_init(
        || match std::env::var("JAXE_FINAL_GATHER_SYNC").as_deref() {
            Ok("1") => Some(true),
            Ok("0") => Some(false),
            _ => None,
        },
    )
}
fn gather_sync() -> bool {
    gather_override().unwrap_or_else(chain_sync)
}

pub(crate) fn gather(hash: &str) -> bool {
    matches!(hash, "940c2635dc1312f4" | "2dc364df5d3278b8")
}

fn reflection_sync() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_REFLECTION_SYNC").as_deref() == Ok("1"))
}
pub(crate) fn watch_reflections() -> bool {
    static WATCH: OnceLock<bool> = OnceLock::new();
    *WATCH.get_or_init(|| {
        reflection_sync() || std::env::var("JAXE_REFLECTION_PROBES").as_deref() == Ok("1")
    })
}
pub(crate) fn reflection_probes() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_REFLECTION_PROBES").as_deref() == Ok("1"))
        && crate::lighting_probe::enabled()
}
// Some builds strip embedded names. Keep the known hashes as anchors,
// and do not infer a role from a merely similar dispatch size.
pub(crate) fn reflection_role(hash: &str, bytes: &[u8]) -> Option<&'static str> {
    match hash {
        "71883e40620a567a" | "34992f2b65a789a5" => return Some("reflection_resolve"),
        "7168dd781ca7efb9" | "d2b169b82f67ec5b" => return Some("reflection_prepass"),
        "63381c3250b287fa" | "ff6fdf23ce0b9048" => return Some("reflection_spatial"),
        _ => {}
    }
    for (i, &byte) in bytes.iter().enumerate() {
        if byte != b'C' {
            continue;
        }
        let s = &bytes[i..];
        if s.starts_with(b"CS_RayMiss_Volumetrics") {
            continue;
        }
        if s.starts_with(b"CS_RayMiss_") || s.starts_with(b"CS_ScreenProbe_RayMiss_") {
            return Some("reflection_miss");
        }
        if s.starts_with(b"CS_ScreenProbes_TemporalResolve_Reflection") {
            return Some("reflection_probe_resolve");
        }
        if s.starts_with(b"CS_UpdateHistory_") {
            return Some("reflection_history");
        }
        if s.starts_with(b"CS_BilateralBlur_") {
            return Some("reflection_blur");
        }
    }
    None
}
// Generic history and blur names also occur outside reflection pipelines.
// Observe those candidates but never force barriers based on them alone.
fn sync_role(role: &str) -> bool {
    !matches!(role, "reflection_history" | "reflection_blur")
}
// Classify once when constructing the pipeline. A graphics command list may
// contain unrelated dispatches, so the queue type alone is not a rejection.
pub(crate) fn recognized(hash: &str, reflection: bool) -> bool {
    chain_role(hash).is_some() || reflection || pass(hash).is_some()
        || matches!(hash, "6f225b641c5b0708" | "5dc3b25986622949")
        || crate::shader_replace::VOLUME_PROGRAMS.lines().any(|id| id == hash)
}

fn activity(known: bool, compute: bool, queue: impl FnOnce() -> bool) -> &'static AtomicU64 {
    if !known {
        &crate::work::OTHER_COMPUTE
    } else if !compute {
        &crate::work::DIRECT_LIST
    } else if !queue() {
        &crate::work::QUEUE_OFF
    } else {
        &crate::work::LIGHTS
    }
}

#[test]
fn lighting_counters_require_a_recognized_pass_and_matching_queue() {
    use crate::work::*;
    assert!(recognized("34fb51b8a0312e82", false));
    assert!(!recognized("unrelated", false));
    assert!(recognized("6f225b641c5b0708", false));
    assert!(recognized("1aa247ed3653b616", false));
    assert_eq!(chain_role("6f225b641c5b0708"), None);
    assert!(recognized("reflection", true));
    assert!(std::ptr::eq(activity(false, false, || unreachable!()), &OTHER_COMPUTE));
    assert!(std::ptr::eq(activity(true, false, || unreachable!()), &DIRECT_LIST));
    assert!(std::ptr::eq(activity(true, true, || false), &QUEUE_OFF));
    assert!(std::ptr::eq(activity(true, true, || true), &LIGHTS));
}

pub(crate) fn after_dispatch(list: &HostList, p: &crate::pipeline::host::HostPipeline) {
    if p.contact_light {
        static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
        let asynchronous = list.kind == crate::allocators::COMPUTE && crate::queues::hw_compute();
        let count = COUNTS[usize::from(asynchronous)].fetch_add(1, Relaxed) + 1;
        if count.is_power_of_two() {
            tracing::info!(count, asynchronous, "replacement lighting dispatches");
        }
    }
    if p.reduced_volume {
        crate::gpu_cost::VOLUMES.fetch_add(1, Relaxed);
    }
    activity(p.lighting || p.contact_light, list.kind == crate::allocators::COMPUTE, crate::queues::hw_compute)
        .fetch_add(1, Relaxed);
    if (gather_sync() || reflection_sync() || chain_sync())
        && jaxe_shader::emit::host_is_amd_vendor()
        && p.stages.first().is_some_and(|s| {
            chain_wait(&s.shader.hash, chain_sync(), gather_override())
                || (reflection_sync() && s.shader.reflection.is_some_and(sync_role))
        })
    {
        crate::barriers::sync_wait(list);
        COUNTS[3].fetch_add(1, Relaxed);
    }
}

pub(crate) fn protect_readback() -> bool {
    jaxe_shader::emit::host_is_amd_vendor()
        && *KEEP.get_or_init(|| std::env::var("JAXE_KEEP_READBACK").as_deref() != Ok("0"))
}

pub(crate) fn startup(rdna2: bool) {
    let first_lane = jaxe_shader::emit::heap_first_lane();
    tracing::info!(
        monitor = crate::flash::monitor(),
        sync = sync(),
        chain_sync = chain_sync(),
        chain_samples = crate::lighting_probe::chain_enabled(),
        gather_sync = gather_sync(),
        reflection_sync = reflection_sync(),
        reflection_rules = jaxe_shader::native::full_size_reflections_enabled()
            || std::env::var("JAXE_REFLECTION_RULES").as_deref() == Ok("1"),
        reflection_probes = reflection_probes(),
        probes = crate::lighting_probe::enabled(),
        keep_readback = protect_readback(),
        rt_min_t = std::env::var("JAXE_RT_MIN_T").as_deref() != Ok("0"),
        first_lane,
        rdna2,
        "AMD lighting: guards configured"
    );
    if first_lane && !rdna2 {
        tracing::warn!(
            "AMD lighting: forced first-lane crash workaround active; known shadow flicker risk on RX 9000"
        );
    }
}

// Hashes documented in bvh::WALKERS and indirect::OVER.
pub(crate) fn pass(hash: &str) -> Option<usize> {
    match hash {
        "0873f80dd84a3c5c" | "17829ac71aab4e8d" | "32ed072b9f845048" | "559d9f0184e15fe3"
        | "a1b20bc47e3c9597" | "afeea48bbb9913ad" | "e8c962358d862e3f" | "f607780aa8e502d0" => {
            Some(0)
        }
        "0ea6fac38d096770" => Some(1),
        "2dc364df5d3278b8" | "940c2635dc1312f4" | "b58eb3ca6ee46427" | "f22a76fcb967ee59" => {
            Some(2)
        }
        _ => None,
    }
}

/// Restrict high-volume recording diagnostics to a chosen frame window.
/// These are CPU recording events and cannot prove a GPU pass completed.
pub(crate) fn trace_frame() -> Option<u64> {
    static WINDOW: OnceLock<Option<std::ops::Range<u64>>> = OnceLock::new();
    let window = WINDOW
        .get_or_init(|| {
            let value = std::env::var("JAXE_OPTICS_TRACE").ok()?;
            if value == "1" {
                return Some(0..u64::MAX);
            }
            let (start, end) = value.split_once("..")?;
            Some(start.parse().ok()?..end.parse().ok()?)
        })
        .as_ref()?;
    let frame = crate::frame::current();
    window.contains(&frame).then_some(frame)
}

pub(crate) fn trace_pass(frame: u64, hash: &str, recorded: bool, queried: bool) {
    if let Ok(id) = u64::from_str_radix(hash, 16)
        && let Some(pass) = jaxe_shader::emit::optics::pass(id)
    {
        tracing::info!(frame, hash, pass, recorded, queried, "optics pass");
    }
}

fn histogram_wait(hash: &str, bound: bool) -> bool {
    if !bound || !matches!(hash, "214cae4f6e1ef745" | "e622b718b6d9b057") {
        return false;
    }
    static WAIT: OnceLock<Option<String>> = OnceLock::new();
    let setting = WAIT.get_or_init(|| std::env::var("JAXE_EXPOSURE_WAIT").ok());
    exposure_wait(hash, crate::host::intel::enabled(), setting.as_deref())
}

fn exposure_wait(hash: &str, intel: bool, setting: Option<&str>) -> bool {
    match hash {
        "214cae4f6e1ef745" => setting.map_or(intel, |s| s == "1"),
        "e622b718b6d9b057" => intel && setting.is_none_or(|s| s == "1"),
        _ => false,
    }
}

#[test]
fn intel_exposure_waits_cover_only_the_two_bound_passes_and_respect_opt_out() {
    let histogram = "214cae4f6e1ef745";
    let meter = "e622b718b6d9b057";
    for hash in [histogram, meter] {
        assert!(!histogram_wait(hash, false));
        assert!(exposure_wait(hash, true, None));
        assert!(!exposure_wait(hash, true, Some("0")));
        assert!(!exposure_wait(hash, false, None));
    }
    assert!(exposure_wait(histogram, false, Some("1")));
    assert!(!exposure_wait(meter, false, Some("1")));
    assert!(!exposure_wait("0000000000000000", true, Some("1")));
}

pub(crate) fn dispatch(list: &HostList, shader: &crate::pipeline::Shader, bound: bool) {
    if let Some(frame) = trace_frame() {
        trace_pass(frame, &shader.hash, bound, false);
    }
    if histogram_wait(&shader.hash, bound) {
        crate::barriers::compute_uav_wait(list);
    }
    if !jaxe_shader::emit::host_is_amd_vendor() {
        return;
    }
    let hash = shader.hash.as_str();
    let chain = chain_role(hash);
    let extra_wait = bound && chain_wait(hash, chain_sync(), gather_override());
    if let Some(role) = chain {
        crate::lighting_probe::dispatch_status(hash, role, bound);
        if !bound
            && shader.reflection.is_none()
            && pass(hash).is_none()
            && crate::lighting_probe::chain_enabled()
        {
            crate::lighting_probe::failed(hash);
        }
    }
    if extra_wait {
        crate::barriers::sync_wait(list);
        COUNTS[3].fetch_add(1, Relaxed);
    }
    if let Some(role) = shader.reflection {
        if !bound {
            COUNTS[4].fetch_add(1, Relaxed);
            crate::lighting_probe::failed(hash);
        } else {
            if reflection_probes() {
                crate::lighting_probe::reflection(role, hash);
            }
            if !extra_wait && reflection_sync() && sync_role(role) {
                crate::barriers::sync_wait(list);
                COUNTS[3].fetch_add(1, Relaxed);
            }
        }
        return;
    }
    let Some(i) = pass(hash) else { return };
    if !bound {
        COUNTS[4].fetch_add(1, Relaxed);
        crate::lighting_probe::failed(hash);
        return;
    }
    crate::lighting_probe::active(i);
    COUNTS[i].fetch_add(1, Relaxed);
    if !extra_wait && sync() && !(gather(hash) && gather_override() == Some(false)) {
        crate::barriers::sync_wait(list);
        COUNTS[3].fetch_add(1, Relaxed);
    }
}

pub(crate) fn kept_whole() {
    COUNTS[5].fetch_add(1, Relaxed);
}

static EMPTY_LIGHTING: AtomicU64 = AtomicU64::new(0);
static UNBOUND_LIGHTING: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Prune {
    Empty,
    Unbound,
}

// Never guess a GPU counter from a CPU address. For a positive maximum
// the only early exit is the same unavailable RTAS that bind would reject.
fn redundant(hash: &str, empty: bool, no_rt: bool, unbound: impl FnOnce() -> bool) -> Option<Prune> {
    if !no_rt || chain_role(hash).is_none() {
        return None;
    }
    if empty {
        return Some(Prune::Empty);
    }
    unbound().then_some(Prune::Unbound)
}

fn extended(hash: &str, empty: bool, unbound: impl FnOnce() -> bool) -> Option<Prune> {
    // Match exact known programs only. Reflection history and bilateral
    // names can belong to unrelated work. Never infer a zero GPU count.
    if chain_role(hash).is_none() && reflection_role(hash, &[]).is_none()
        && !crate::shader_replace::VOLUME_PROGRAMS.lines().any(|id| id == hash)
    {
        return None;
    }
    if empty { return Some(Prune::Empty); }
    unbound().then_some(Prune::Unbound)
}

#[test]
fn extra_light_pruning_keeps_live_resolves_and_unknown_programs() {
    for hash in ["71883e40620a567a", "7168dd781ca7efb9", "63381c3250b287fa"] {
        assert_eq!(extended(hash, false, || false), None);
        assert_eq!(extended(hash, true, || unreachable!()), Some(Prune::Empty));
        assert_eq!(extended(hash, false, || true), Some(Prune::Unbound));
        assert_eq!(redundant(hash, true, true, || unreachable!()), None);
    }
    assert_eq!(extended("unknown", true, || unreachable!()), None);
}

fn pruning_enabled() -> bool {
    static ENABLE: OnceLock<bool> = OnceLock::new();
    static EMPTY: OnceLock<bool> = OnceLock::new();
    *ENABLE.get_or_init(|| {
        crate::frame_work::ray_setting().is_some_and(|s| s.eq_ignore_ascii_case("off"))
            && jaxe_core::config::frame_feature("JAXE_GPU_WORK_REDUCTION")
            && jaxe_core::config::frame_feature("JAXE_NO_RT_PRUNE")
            && crate::perf_flags::automatic(&EMPTY, "JAXE_EMPTY_GATHER")
    })
}

pub(crate) fn direct_pruning() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    pruning_enabled() && crate::perf_flags::automatic(&ON, "JAXE_PRUNE_LIGHTING")
}

pub(crate) fn prune(hash: &str, empty: bool, unbound: impl FnOnce() -> bool) -> Option<Prune> {
    let enabled = pruning_enabled();
    let why = if enabled && direct_pruning() {
        // A live resolve can clear history even with RT off. Only extend
        // coverage to verified zero dimensions or a zero indirect maximum.
        static RESOLVES: OnceLock<bool> = OnceLock::new();
        if empty && crate::perf_flags::automatic(&RESOLVES, "JAXE_PRUNE_EMPTY_RESOLVES")
            && pass(hash).is_some()
        {
            Prune::Empty
        } else {
            extended(hash, empty, unbound)?
        }
    } else {
        redundant(hash, empty, enabled, unbound)?
    };
    match why {
        Prune::Empty => &EMPTY_LIGHTING,
        Prune::Unbound => &UNBOUND_LIGHTING,
    }.fetch_add(1, Relaxed);
    Some(why)
}

#[test]
fn automatic_pruning_requires_rt_off_and_respects_rollback() {
    // All policy flags are cached for the process lifetime.
    const TEST: &str = "automatic_pruning_requires_rt_off_and_respects_rollback";
    const CHILD: &str = "JAXE_TEST_PRUNE_DEFAULT";
    if let Ok(expected) = std::env::var(CHILD) {
        let known = "71883e40620a567a";
        assert_eq!(direct_pruning(), expected == "1");
        assert_eq!(
            prune(known, true, || unreachable!()),
            (expected == "1").then_some(Prune::Empty)
        );
        assert_eq!(prune(known, false, || false), None);
        let extra = std::env::var("JAXE_PRUNE_EMPTY_RESOLVES").as_deref() != Ok("0");
        for hash in ["0ea6fac38d096770", "559d9f0184e15fe3"] {
            assert_eq!(prune(hash, true, || unreachable!()),
                       (expected == "1" && extra).then_some(Prune::Empty));
            assert_eq!(prune(hash, false, || false), None);
        }
        assert_eq!(prune("unrelated", true, || unreachable!()), None);
        return;
    }
    let overrides = [
        "JAXE_GPU_WORK_REDUCTION", "JAXE_NO_RT_PRUNE",
        "JAXE_EMPTY_GATHER", "JAXE_PRUNE_LIGHTING",
    ];
    for (i, disabled) in [None, None, Some("JAXE_RT")].into_iter()
        .chain(overrides.map(Some)).enumerate()
    {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.env_remove("JAXE_PRUNE_EMPTY_RESOLVES");
        if i == 0 {
            cmd.env("JAXE_PRUNE_EMPTY_RESOLVES", "0");
        }
        cmd.arg(TEST).env(CHILD, if disabled.is_none() { "1" } else { "0" })
            .env("JAXE_RT", "off");
        for key in overrides {
            cmd.env_remove(key);
        }
        if let Some(key) = disabled {
            cmd.env(key, if key == "JAXE_RT" { "on" } else { "0" });
        }
        let output = cmd.output().unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{disabled:?}: {}", String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn prune_only_empty_or_unbindable_lighting_work() {
    for hash in ["940c2635dc1312f4", "2dc364df5d3278b8", "f22a76fcb967ee59",
                 "b48d48f8304e5bd3", "6bb493a39685ddcc", "34fb51b8a0312e82"] {
        assert_eq!(redundant(hash, true, true, || unreachable!()), Some(Prune::Empty));
        assert_eq!(redundant(hash, false, true, || true), Some(Prune::Unbound));
        assert_eq!(redundant(hash, false, true, || false), None);
        assert_eq!(redundant(hash, true, false, || unreachable!()), None);
        assert_eq!(redundant(hash, false, false, || unreachable!()), None);
    }
    assert_eq!(redundant("unknown", true, true, || unreachable!()), None);
    assert_eq!(redundant("unknown", false, true, || unreachable!()), None);
}

pub(crate) fn report() {
    let empty = EMPTY_LIGHTING.swap(0, Relaxed);
    let unbound = UNBOUND_LIGHTING.swap(0, Relaxed);
    if empty != 0 || unbound != 0 {
        tracing::info!(empty, unbound, "redundant RT-off lighting work skipped");
    }
    let [
        shadow,
        denoise,
        indirect_light,
        barriers_added,
        bind_failed,
        readback_splits_prevented,
    ] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    if shadow | denoise | indirect_light | bind_failed | readback_splits_prevented != 0 {
        tracing::info!(
            shadow,
            denoise,
            indirect_light,
            barriers_added,
            bind_failed,
            readback_splits_prevented,
            "AMD lighting: recorded passes and interventions"
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn gather_control_is_independent() {
        for chain in [true, false] {
            for setting in [Some(false), Some(true), None] {
                for hash in ["940c2635dc1312f4", "2dc364df5d3278b8"] {
                    assert_eq!(
                        super::chain_wait(hash, chain, setting),
                        setting.unwrap_or(chain)
                    );
                }
                assert_eq!(super::chain_wait("8cb27ccf2d50c606", chain, setting), chain);
                assert!(!super::chain_wait("unrelated", chain, setting));
            }
        }
    }

    #[test]
    fn probe_chain_is_targeted() {
        use super::chain_role;
        assert_eq!(chain_role("6bb493a39685ddcc"), Some("probe_inject"));
        assert_eq!(chain_role("f22a76fcb967ee59"), Some("probe_trace"));
        for hash in ["8cb27ccf2d50c606", "17e736204a05a105"] {
            assert_eq!(chain_role(hash), Some("probe_filter"));
        }
        assert_eq!(chain_role("34fb51b8a0312e82"), Some("probe_temporal"));
        assert_eq!(chain_role("559d9f0184e15fe3"), None);
    }
    #[test]
    fn reflection_stages() {
        use super::reflection_role as role;
        assert_eq!(role("", b"..CS_RayMiss_06bb6e72"), Some("reflection_miss"));
        assert_eq!(role("", b"CS_RayMiss_Volumetrics_123"), None);
        assert_eq!(role("", b"CS_SpatialFilterAlpha_"), None);
        assert_eq!(
            role("", b"CS_UpdateHistory_4321"),
            Some("reflection_history")
        );
        assert_eq!(role("71883e40620a567a", b""), Some("reflection_resolve"));
        assert_eq!(role("ff6fdf23ce0b9048", b""), Some("reflection_spatial"));
        assert_eq!(role("7168dd781ca7efb9", b""), Some("reflection_prepass"));
    }
    #[test]
    fn lighting_passes_only() {
        assert!(super::gather("940c2635dc1312f4"));
        assert!(super::gather("2dc364df5d3278b8"));
        assert!(!super::gather("b58eb3ca6ee46427"));
        assert_eq!(super::pass("559d9f0184e15fe3"), Some(0));
        assert_eq!(super::pass("0ea6fac38d096770"), Some(1));
        assert_eq!(super::pass("940c2635dc1312f4"), Some(2));
        assert_eq!(super::pass("3b471c122be79b3e"), None);
    }
}
