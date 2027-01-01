//! Cumulative evidence of executed work. A requested switch is not proof of use.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Size the storage, list and pipeline pools against the same CPU budget.
/// On Windows available_parallelism can report the entire host even when
/// process affinity excludes processors. A single mask cannot describe
/// multiple processor groups, so retain the host estimate in that case.
pub fn visible_processors() -> Option<usize> {
    use windows_sys::Win32::System::Threading::{
        GetActiveProcessorGroupCount, GetCurrentProcess, GetProcessAffinityMask,
    };

    let estimate = std::thread::available_parallelism().ok().map(|n| n.get());
    let (mut allowed, mut system) = (0usize, 0usize);
    // SAFETY: query this process with two writable, pointer-sized masks.
    let known = unsafe {
        GetActiveProcessorGroupCount() == 1
            && GetProcessAffinityMask(GetCurrentProcess(), &mut allowed, &mut system) != 0
    };
    if known && allowed != 0 {
        let visible = allowed.count_ones() as usize;
        Some(estimate.map_or(visible, |n| n.min(visible)))
    } else {
        estimate
    }
}

// Only count execution, never queue waits. Overlapping readers release
// independently, including on an error return.
static LATE_READS: AtomicU64 = AtomicU64::new(0);
pub(crate) static LIST_YIELDS: AtomicU64 = AtomicU64::new(0);
pub(crate) static COMPILE_RESERVES: AtomicU64 = AtomicU64::new(0);
static LATE_TOTAL: AtomicU64 = AtomicU64::new(0);
pub struct LateRead(());

pub fn late_read() -> LateRead {
    LATE_READS.fetch_add(1, Relaxed);
    LATE_TOTAL.fetch_add(1, Relaxed);
    LateRead(())
}

impl Drop for LateRead {
    fn drop(&mut self) {
        LATE_READS.fetch_sub(1, Relaxed);
    }
}

pub(crate) fn serving_late_read() -> bool {
    LATE_READS.load(Relaxed) != 0
}

pub(crate) static TEXTURES: AtomicU64 = AtomicU64::new(0);
pub(crate) static WARM: AtomicU64 = AtomicU64::new(0);
pub(crate) static IDLE: AtomicU64 = AtomicU64::new(0);
static THROTTLED: AtomicU64 = AtomicU64::new(0);
pub fn deferred_decode() {
    THROTTLED.fetch_add(1, Relaxed);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Miss {
    Unset,
    Skipped,
    Pending,
    Translation,
    Refused,
    Kind,
    Bind,
    Input,
    Rectangle,
    Reflection,
    Builder,
    Mesh,
    Indirect,
}
static REASONS: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];
pub(crate) fn miss(reason: Miss) {
    REASONS[reason as usize].fetch_add(1, Relaxed);
}
/// Counts by [`Miss`] as text, most first, named as in "dropped work totals".
pub(crate) fn by_reason(n: &[u64; 13]) -> String {
    const NAMES: [&str; 13] = [
        "unset", "skipped", "pending", "translation", "refused", "pipeline_kind", "binding",
        "input_buffers", "rectangle", "reflection", "builder", "mesh", "indirect",
    ];
    let mut parts: Vec<_> = n.iter().zip(NAMES).filter(|(n, _)| **n != 0).collect();
    if parts.is_empty() {
        return "none".into();
    }
    parts.sort_by_key(|(n, _)| std::cmp::Reverse(**n));
    parts.iter().map(|(n, name)| format!("{n} {name}")).collect::<Vec<_>>().join(", ")
}
pub(crate) fn report() {
    static N: AtomicU64 = AtomicU64::new(0);
    if N.fetch_add(1, Relaxed) % 5 != 0 {
        return;
    }
    detail();
    let (cube_bypassed, cube_fallback) = jaxe_shader::cube_bypass_counts();
    let r = REASONS.each_ref().map(|v| v.load(Relaxed));
    tracing::info!(
        texture_allocations = TEXTURES.load(Relaxed),
        list_yields = LIST_YIELDS.load(Relaxed),
        compile_reserves = COMPILE_RESERVES.load(Relaxed),
        late_stream_reads = LATE_TOTAL.load(Relaxed),
        decode_deferrals = THROTTLED.load(Relaxed),
        strip_bytes = jaxe_formats::texture::strip_bytes(),
        avx2_detile_bytes = jaxe_formats::texture::avx2_detile_bytes(),
        idle_ready = IDLE.load(Relaxed),
        shader_retries = jaxe_shader::emit::reused_inputs(),
        cube_bypassed,
        cube_fallback,
        manifest_queued = WARM.load(Relaxed),
        classified_drops = r.iter().sum::<u64>(),
        "optimization work"
    );
    tracing::info!(
        unset = r[0],
        skipped = r[1],
        pending = r[2],
        translation = r[3],
        refused = r[4],
        pipeline_kind = r[5],
        binding = r[6],
        input_buffers = r[7],
        rectangle = r[8],
        reflection = r[9],
        builder = r[10],
        mesh = r[11],
        indirect = r[12],
        "dropped work totals"
    );
}

// Trace deltas belong to the interval in which the operation was recorded.
// Outstanding bytes are a gauge, so they are sampled separately.
pub(crate) static INLINE_COPIES: AtomicU64 = AtomicU64::new(0);
pub(crate) static INLINE_TEXTURES: AtomicU64 = AtomicU64::new(0);
pub(crate) static INLINE_BYTES: AtomicU64 = AtomicU64::new(0);
pub(crate) static BARRIERS: AtomicU64 = AtomicU64::new(0);
pub(crate) static REFUNDS: AtomicU64 = AtomicU64::new(0);
pub(crate) static DRAIN: AtomicU64 = AtomicU64::new(0);
pub(crate) static HELD_US: AtomicU64 = AtomicU64::new(0);
pub(crate) static WINDOWS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn inline_copy(bytes: u64, calls: u64) {
    INLINE_COPIES.fetch_add(calls, Relaxed);
    INLINE_BYTES.fetch_add(bytes * calls, Relaxed);
}

pub(crate) fn inline_texture() {
    INLINE_TEXTURES.fetch_add(1, Relaxed);
}

pub(crate) fn refunded(bytes: u64) {
    if bytes != 0 {
        REFUNDS.fetch_add(bytes, Relaxed);
    }
}

pub(crate) fn drain_read(bytes: u64) {
    DRAIN.fetch_add(bytes, Relaxed);
}

use std::sync::{Mutex, Arc};
use std::collections::VecDeque;
use std::time::Instant;

pub(crate) static RESERVED: AtomicU64 = AtomicU64::new(0);
pub(crate) static GPU_SAMPLES: AtomicU64 = AtomicU64::new(0);
pub(crate) static IDLE_STATE: AtomicU64 = AtomicU64::new(0);
pub(crate) static SUBMITTED_PROMOTIONS: AtomicU64 = AtomicU64::new(0);
pub(crate) static ROW_RESTART_HITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static ROW_HITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static ROW_MISSES: AtomicU64 = AtomicU64::new(0);
pub(crate) static UPLOADS: AtomicU64 = AtomicU64::new(0);
pub(crate) static GEOMETRY: AtomicU64 = AtomicU64::new(0);
/// What the recording threads count at every draw ([`crate::readers::Tally`]), and its sum for
/// the report.
pub(crate) static GROUPED: crate::readers::Tally = crate::readers::Tally::new();
static GROUPS: AtomicU64 = AtomicU64::new(0);
pub(crate) static LIGHTS: AtomicU64 = AtomicU64::new(0);
pub(crate) static WAITABLE: AtomicU64 = AtomicU64::new(0);
pub(crate) static GPU_DECODE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn idle_state(budget: usize, left: usize, busy: bool) {
    IDLE_STATE.store(
        if budget == 0 {
            1
        } else if left == 0 {
            2
        } else if busy {
            3
        } else {
            4
        },
        Relaxed,
    );
}

pub(crate) struct Losses {
    key: String,
    stages: String,
    excluded: Option<&'static str>,
    counts: [AtomicU64; 13],
}
impl Losses {
    pub(crate) fn note(&self, why: Miss) {
        self.counts[why as usize].fetch_add(1, Relaxed);
    }
}
static INDEX: Mutex<Vec<Arc<Losses>>> = Mutex::new(Vec::new());
static UNTRACKED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn register(
    key: String,
    stages: String,
    excluded: Option<&'static str>,
) -> Option<Arc<Losses>> {
    let mut list = INDEX.lock().unwrap_or_else(|e| e.into_inner());
    if list.len() >= 4096 {
        UNTRACKED.fetch_add(1, Relaxed);
        return None;
    }
    let item = Arc::new(Losses {
        key,
        stages,
        excluded,
        counts: std::array::from_fn(|_| AtomicU64::new(0)),
    });
    list.push(item.clone());
    Some(item)
}

fn top_losses() {
    const NAMES: [&str; 13] = [
        "unset",
        "skipped",
        "pending",
        "translation",
        "refused",
        "kind",
        "bind",
        "input",
        "rectangle",
        "reflection",
        "builder",
        "mesh",
        "indirect",
    ];
    let mut rows = Vec::new();
    let mut excluded = 0;
    let mut other = 0;
    for item in INDEX.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        for (i, c) in item.counts.iter().enumerate() {
            let n = c.swap(0, Relaxed);
            if n > 0 {
                if i == Miss::Refused as usize && item.excluded.is_some() {
                    excluded += n
                } else {
                    other += n
                }
                rows.push((n, i, item.clone()));
            }
        }
    }
    rows.sort_unstable_by_key(|r| std::cmp::Reverse(r.0));
    if !rows.is_empty() {
        tracing::info!(
            excluded,
            other,
            overflow_keys = UNTRACKED.load(Relaxed),
            "pipeline skips in interval"
        );
    }
    for (count, i, item) in rows.iter().take(8) {
        tracing::info!(count,reason=NAMES[*i],pipeline=%item.key,shaders=%item.stages,exclusion=item.excluded.unwrap_or("none"),"top skipped pipeline");
    }
}

type Sample = (Instant, [u64; 4]);
fn trend(samples: &mut VecDeque<Sample>, now: Sample) -> Option<[f64; 4]> {
    samples.push_back(now);
    while samples.len() > 61 {
        samples.pop_front();
    }
    let (start, first) = samples[0];
    let dt = now.0.duration_since(start).as_secs_f64();
    if dt < 30.0 {
        return None;
    }
    Some(std::array::from_fn(|i| {
        (now.1[i] as f64 - first[i] as f64) * 60.0 / (dt * 1048576.0)
    }))
}

fn detail() {
    top_losses();
    static HISTORY: Mutex<VecDeque<Sample>> = Mutex::new(VecDeque::new());
    if let Some([budget, local, _, shared]) = crate::host::host().and_then(|h| h.video_memory()) {
        let sample = (
            Instant::now(),
            [
                crate::host::private_resident(),
                crate::perflog::commit_bytes(),
                local,
                shared,
            ],
        );
        if let Some([resident, commit, vram, shared]) = trend(
            &mut HISTORY.lock().unwrap_or_else(|e| e.into_inner()),
            sample,
        ) {
            tracing::info!(
                resident,
                commit,
                vram,
                shared,
                headroom_mib = budget.saturating_sub(local) >> 20,
                "memory growth MiB/min"
            );
        }
    }
    let idle = [
        "startup or disabled",
        "budget spent",
        "historical list drained or empty",
        "busy or low headroom",
        "waiting for eligible work",
    ][IDLE_STATE.load(Relaxed) as usize];
    GROUPS.store(GROUPED.get(), Relaxed);
    let mut inactive = Vec::new();
    let mut counts = String::new();
    use std::fmt::Write;
    for (label, counter, why) in [
        (
            "avx512_strips",
            &jaxe_formats::bcpack::WIDE,
            "no full BC6/7 lane group, unsupported CPU or disabled",
        ),
        ("idle", &IDLE, idle),
        (
            "decode",
            &THROTTLED,
            "no slack background batch at concurrency limit",
        ),
        ("manifest", &WARM, "no matching history or disabled"),
        (
            "gpu_samples",
            &GPU_SAMPLES,
            "timer disabled or no marked list retired",
        ),
        (
            "reserved",
            &RESERVED,
            "no contention with a requested compile",
        ),
        (
            "bc7_hits",
            &ROW_HITS,
            if ROW_MISSES.load(Relaxed) == 0 {
                "no eligible rows"
            } else {
                "no retained repeat"
            },
        ),
        (
            "upload_schedule",
            &UPLOADS,
            "no same-frame shorter upload to prioritize",
        ),
        ("geometry", &GEOMETRY, "no duplicate decode in one rehydrate batch"),
        ("groups", &GROUPS, "no reusable descriptor group"),
        ("lighting", &LIGHTS, "no eligible compute lighting"),
        (
            "waitable",
            &WAITABLE,
            "proxy, unsupported swap chain or disabled",
        ),
        ("gpu_decode", &GPU_DECODE, "no supported compressed upload"),
    ] {
        let n = counter.load(Relaxed);
        let _ = write!(counts, " {label}={n}");
        if n == 0 {
            inactive.push(format!("{label} ({why})"));
        }
    }
    for (name, value) in [
        ("bc7_other_format", &ROW_FORMAT),
        ("bc7_size", &ROW_SIZE),
        ("bc7_off", &ROW_OFF),
        ("bc7_misses", &ROW_MISSES),
        ("bc7_restart_hits", &ROW_RESTART_HITS),
        ("submitted_promotions", &SUBMITTED_PROMOTIONS),
        ("bc1_size", &BC1_SIZE),
        ("bc1_off", &BC1_OFF),
        ("bc1_device", &BC1_DEVICE),
        ("bc1_busy", &BC1_BUSY),
        ("bc1_input", &BC1_INPUT),
        ("bc1_depth", &BC1_DEPTH),
        ("bc1_checkpoints", &BC1_CHECKPOINTS),
        ("bc1_error", &BC1_ERROR),
        ("lighting_direct_list", &DIRECT_LIST),
        ("lighting_queue_off", &QUEUE_OFF),
        ("lighting_unrecognized", &OTHER_COMPUTE),
        ("static_source", &STATIC_SOURCE),
        ("static_ineligible", &STATIC_INELIGIBLE),
        ("static_cold", &STATIC_COLD),
        ("static_inflight", &STATIC_INFLIGHT),
        ("static_changed", &STATIC_CHANGED),
        ("static_dirty", &STATIC_DIRTY),
        ("static_checks", &STATIC_CHECKS),
        ("static_reuse", &STATIC_HITS),
        ("rt_table_hits", &TABLE_REUSE),
        ("rt_table_bytes", &TABLE_BYTES),
        ("stage_narrowed", &STAGE_NARROWED),
        ("refresh_deferred", &DEFERRED),
        ("ahead_blocked", &AHEAD_BLOCKED),
        ("ahead_single", &AHEAD_SINGLE),
        ("ahead_no_wait", &AHEAD_NO_WAIT),
        ("ahead_conflict", &AHEAD_CONFLICT),
        ("ahead_mip_only", &AHEAD_MIP_ONLY),
        ("ahead_mixed", &AHEAD_MIXED),
        ("ahead_upload_bytes", &AHEAD_BYTES),
        ("packed_hits", &PACKED_HITS),
        ("shader_migrated", &MIGRATED),
    ] {
        let _ = write!(counts, " {name}={}", value.load(Relaxed));
    }
    #[cfg(feature = "bench")]
    crate::rt::append_build_profile(&mut counts);
    tracing::info!(%counts,inactive=%inactive.join(", "),"runtime activity");
}

pub(crate) static ROW_FORMAT: AtomicU64 = AtomicU64::new(0);
pub(crate) static ROW_SIZE: AtomicU64 = AtomicU64::new(0);
pub(crate) static ROW_OFF: AtomicU64 = AtomicU64::new(0);
pub(crate) static BC1_DEPTH: AtomicU64 = AtomicU64::new(0);
pub(crate) static BC1_CHECKPOINTS: AtomicU64 = AtomicU64::new(0);
pub(crate) static BC1_SIZE: AtomicU64 = AtomicU64::new(0);
pub(crate) static BC1_OFF: AtomicU64 = AtomicU64::new(0);
pub(crate) static BC1_DEVICE: AtomicU64 = AtomicU64::new(0);
pub(crate) static BC1_BUSY: AtomicU64 = AtomicU64::new(0);
pub(crate) static BC1_INPUT: AtomicU64 = AtomicU64::new(0);
pub(crate) static BC1_ERROR: AtomicU64 = AtomicU64::new(0);
pub(crate) static DIRECT_LIST: AtomicU64 = AtomicU64::new(0);
pub(crate) static QUEUE_OFF: AtomicU64 = AtomicU64::new(0);
pub(crate) static OTHER_COMPUTE: AtomicU64 = AtomicU64::new(0);
pub(crate) static STATIC_SOURCE: AtomicU64 = AtomicU64::new(0);
pub(crate) static STATIC_INELIGIBLE: AtomicU64 = AtomicU64::new(0);
pub(crate) static STATIC_COLD: AtomicU64 = AtomicU64::new(0);
pub(crate) static STATIC_INFLIGHT: AtomicU64 = AtomicU64::new(0);
pub(crate) static STATIC_CHANGED: AtomicU64 = AtomicU64::new(0);
pub(crate) static STATIC_DIRTY: AtomicU64 = AtomicU64::new(0);
pub(crate) static STATIC_CHECKS: AtomicU64 = AtomicU64::new(0);
pub(crate) static STATIC_HITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static TABLE_REUSE: AtomicU64 = AtomicU64::new(0);
pub(crate) static TABLE_BYTES: AtomicU64 = AtomicU64::new(0);
pub(crate) static STAGE_NARROWED: AtomicU64 = AtomicU64::new(0);
pub(crate) static DEFERRED: AtomicU64 = AtomicU64::new(0);
pub(crate) static AHEAD_BLOCKED: AtomicU64 = AtomicU64::new(0);
pub(crate) static AHEAD_SINGLE: AtomicU64 = AtomicU64::new(0);
pub(crate) static AHEAD_NO_WAIT: AtomicU64 = AtomicU64::new(0);
pub(crate) static AHEAD_CONFLICT: AtomicU64 = AtomicU64::new(0);
pub(crate) static AHEAD_MIP_ONLY: AtomicU64 = AtomicU64::new(0);
pub(crate) static AHEAD_MIXED: AtomicU64 = AtomicU64::new(0);
pub(crate) static AHEAD_BYTES: AtomicU64 = AtomicU64::new(0);
pub(crate) static MIGRATED: AtomicU64 = AtomicU64::new(0);
pub(crate) static PACKED_HITS: AtomicU64 = AtomicU64::new(0);

#[test]
fn memory_growth_uses_elapsed_time_and_signed_deltas() {
    let t = Instant::now();
    let mut samples = VecDeque::new();
    assert!(trend(&mut samples, (t, [4 << 20; 4])).is_none());
    assert_eq!(
        trend(
            &mut samples,
            (t + std::time::Duration::from_secs(30), [2 << 20; 4])
        ),
        Some([-4.0; 4])
    );
}

#[test]
fn per_key_counts_preserve_reasons_and_compatibility_exclusions() {
    let a = register("a".into(), "pixel".into(), Some("test")).unwrap();
    let b = register("b".into(), "compute".into(), None).unwrap();
    a.note(Miss::Refused);
    b.note(Miss::Bind);
    assert_eq!(a.counts[Miss::Bind as usize].load(Relaxed), 0);
    assert_eq!(b.counts[Miss::Bind as usize].load(Relaxed), 1);
    assert!(a.excluded.is_some());
}
