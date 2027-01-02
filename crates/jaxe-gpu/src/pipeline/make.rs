//! Host pipelines are made by workers, from the start on: every pipeline
//! the list of an earlier run names ([`listed`], `super::created`) and
//! every one the title creates is queued at once, and the title is kept at
//! its menu until the queue is empty ([`holding_input`]), with the count
//! across the top of the picture ([`progress`]). Translating a shader and
//! the host driver's compile take from milliseconds to seconds each, and
//! the title draws with any of its 84,000 pipelines with no word before:
//! made at the first draw, each held the title's thread for its making
//! (one run: 1,050 first uses in 19 minutes of driving, 809 made by
//! title threads).
//!
//! A draw or dispatch whose pipeline is still not made (a first run has no
//! list, and the title creates its second batch 23 s before its world)
//! asks for it ahead of the queue and waits ([`ready`]).
//!
//! A graphics pipeline made before any draw asked for it is released as
//! soon as it is made ([`Pending::make`]): what its making leaves is its
//! cached blob on disk (`super::blobs`), compiled if the host had none or
//! refused the one it had, and the first draw with it makes it again from
//! that blob, in milliseconds, on the thread that asks ([`claim`]). Kept
//! alive, each of the 95,000 held its own cache of the driver's code and
//! its SPIR-V in the host's memory for the whole run (11.7 GB resident in
//! one run, the size of the blobs on disk), for the few thousand a
//! session draws with.
//!
//! A compute pipeline is kept from its making on, as the title holds its
//! own: it creates each of its few thousand before its world. They are the
//! slowest to make again from a blob, a thread that dispatches with one not
//! made makes it itself, and a dispatch dropped meanwhile loses what later
//! passes and frames read ([`Pending::lasting`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::Shader;
use super::estimate::{Batch, Estimate};
use super::host::ret_b::{PROFILES as RET_B_PROFILES, RetBHost};
use super::host::{GraphicsState, HostPipeline};

#[cfg(test)]
mod startup_tests;

/// Previously drawn graphics PSOs stay live on the next startup.
static PREWARMING: AtomicBool = AtomicBool::new(false);
static DRAWN_COMMIT_LOW: AtomicBool = AtomicBool::new(false);
static DRAWN_COMMIT_WARNED: AtomicBool = AtomicBool::new(false);
const DRAWN_LOW_COMMIT_HEADROOM_BYTES: u64 = 4 << 30;
const DRAWN_COMMIT_CHECK_STRIDE: u64 = 64;

#[repr(C)]
struct MemoryStatusEx {
    dw_length: u32,
    dw_memory_load: u32,
    ull_total_phys: u64,
    ull_avail_phys: u64,
    ull_total_page_file: u64,
    ull_avail_page_file: u64,
    ull_total_virtual: u64,
    ull_avail_virtual: u64,
    ull_avail_extended_virtual: u64,
}

fn memory_status() -> Option<MemoryStatusEx> {
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }
    // SAFETY: MEMORYSTATUSEX consists entirely of integers.
    let mut mem: MemoryStatusEx = unsafe { std::mem::zeroed() };
    mem.dw_length = size_of::<MemoryStatusEx>() as u32;
    // SAFETY: initialized MEMORYSTATUSEX with its required structure size.
    (unsafe { GlobalMemoryStatusEx(&mut mem) } != 0).then_some(mem)
}

fn system_total_ram() -> u64 {
    memory_status().map_or(0, |m| m.ull_total_phys)
}

pub(super) fn available_for_compile() -> Option<u64> {
    memory_status().map(|m| m.ull_avail_phys.min(m.ull_avail_page_file))
}

fn system_commit() -> Option<(u64, u64)> {
    let m = memory_status()?;
    Some((m.ull_total_page_file.saturating_sub(m.ull_avail_page_file), m.ull_total_page_file))
}

// One compile slot in compile::budget. That gate deliberately permits one
// call even below this floor. A speculative mesh build can wait for a draw.
const MESH_COMMIT_FLOOR: u64 = 512 << 20;

fn mesh_guard_supported(setting: &str, ids: Option<(u32, u32)>, wine: bool, strict: bool) -> bool {
    setting == "1" && matches!(ids, Some((0x10de, _))) && !wine && !strict
}

fn nvidia_mesh_headroom() -> Option<u64> {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if !*ENABLED.get_or_init(|| {
        let Ok(setting) = std::env::var("JAXE_NVIDIA_MESH_GUARD") else {
            return false;
        };
        let enabled = mesh_guard_supported(
            &setting,
            crate::host::host().and_then(|host| host.adapter_ids()),
            crate::host::on_wine(),
            strict_start(),
        );
        tracing::info!(enabled, "pipelines: NVIDIA mesh warmup guard");
        enabled
    }) {
        return None;
    }
    memory_status().map(|m| m.ull_avail_page_file)
}

fn drawn_commit_headroom_low(headroom: u64) -> bool {
    headroom < DRAWN_LOW_COMMIT_HEADROOM_BYTES
}

fn refresh_drawn_commit_guard() {
    if DRAWN_COMMIT_LOW.load(Ordering::Relaxed) {
        return;
    }
    if let Some((used, limit)) = system_commit()
        && drawn_commit_headroom_low(limit.saturating_sub(used))
    {
        DRAWN_COMMIT_LOW.store(true, Ordering::Relaxed);
        if !DRAWN_COMMIT_WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                used_mib = used >> 20,
                limit_mib = limit >> 20,
                headroom_mib = limit.saturating_sub(used) >> 20,
                floor_mib = DRAWN_LOW_COMMIT_HEADROOM_BYTES >> 20,
                "pipelines: Windows commit headroom fell below 4 GiB; pausing drawn-pipeline and quad mask variant retention to avoid OOM"
            );
        }
    }
}

fn parse_keep_drawn_pipelines(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

fn keep_drawn_pipelines_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        preload()
            && parse_keep_drawn_pipelines(
                std::env::var("JAXE_KEEP_DRAWN_PIPELINES").ok().as_deref(),
            )
    })
}

fn drawn_before(key: &str) -> bool {
    static DRAWN: OnceLock<HashSet<String>> = OnceLock::new();
    DRAWN.get_or_init(|| {
        refresh_drawn_commit_guard();
        let drawn = super::created::drawn();
        tracing::info!(count = drawn.len(), "pipelines: graphics pipelines drawn in earlier runs are kept resident (JAXE_KEEP_DRAWN_PIPELINES=0 to disable)");
        drawn
    }).contains(key)
}

fn keep_drawn_pipeline(key: &str) -> bool {
    keep_drawn_pipelines_enabled() && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed) && drawn_before(key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColdDriver {
    Off,
    Drawn,
    All,
}

fn parse_cold_driver(value: Option<&str>) -> ColdDriver {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "no") => ColdDriver::Off,
        Some("all") => ColdDriver::All,
        _ => ColdDriver::Drawn,
    }
}

fn cold_driver_mode() -> ColdDriver {
    static MODE: OnceLock<ColdDriver> = OnceLock::new();
    *MODE.get_or_init(|| parse_cold_driver(std::env::var("JAXE_PRELOAD_COLD").ok().as_deref()))
}

fn drawn_ever(key: &str) -> bool {
    static DRAWN: OnceLock<HashSet<String>> = OnceLock::new();
    DRAWN.get_or_init(|| {
        let drawn = super::created::drawn();
        tracing::info!(count = drawn.len(), "pipelines: with the driver's own cache cold, graphics pipelines drawn in earlier runs are made at the start and released (JAXE_PRELOAD_COLD=off: not)");
        drawn
    }).contains(key)
}

fn warms_driver_for(
    mode: ColdDriver,
    compute: bool,
    maybe_cold: bool,
    drawn: impl FnOnce() -> bool,
) -> bool {
    !compute
        && maybe_cold
        && match mode {
            ColdDriver::Off => false,
            ColdDriver::All => true,
            ColdDriver::Drawn => drawn(),
        }
}

fn warms_driver(compute: bool, key: &str) -> bool {
    let mode = cold_driver_mode();
    warms_driver_for(
        mode,
        compute,
        mode != ColdDriver::Off && super::blobs::driver_cache_maybe_cold(),
        || drawn_ever(key),
    )
}

/// Default VRAM/RAM floors for `JAXE_WARM_COMPUTE` (15 GiB catches 16 GB cards
/// after firmware/driver reservations, e.g. 15,724 MiB on RX 9070 XT; 23 GiB
/// catches 24 GB+ RAM PCs after BIOS reservations).
const WARM_COMPUTE_MIN_VRAM_BYTES: u64 = 15 * 1024 * 1024 * 1024;
const WARM_COMPUTE_MIN_RAM_BYTES: u64 = 23 * 1024 * 1024 * 1024;

/// Whether deferred (`!was_used`) compute pipelines are warmed into the host
/// driver's own shader cache at startup and immediately released (`drop`).
///
/// On native AMD Windows (`amdxc64`), `GetCachedBlob()` stores only a ~954-byte
/// key into `DxcCache`, so a cached blob on disk does not guarantee compiled
/// machine code is present. Leaving unused compute variants (such as the 448+
/// `CS_RaytracingResolve` permutations triggered by Reflections Ultra / new
/// scenes) unwarmed causes 2-5 s synchronous freezes on title threads when first
/// dispatched. Warming and immediately releasing them fills `DxcCache` once
/// without holding extra live PSOs in RAM or VRAM. Default-on only on 16 GB+
/// VRAM AMD cards with 24 GB+ RAM (eager compute mode).
fn warm_compute_enabled_for(
    raw: Option<&str>,
    is_amd: bool,
    on_wine: bool,
    lazy_compute: bool,
    vram_bytes: u64,
    ram_bytes: u64,
) -> bool {
    match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on" | "true" | "yes") => true,
        Some("0" | "off" | "false" | "no") => false,
        _ => {
            is_amd
                && !on_wine
                && !lazy_compute
                && vram_bytes >= WARM_COMPUTE_MIN_VRAM_BYTES
                && ram_bytes >= WARM_COMPUTE_MIN_RAM_BYTES
        }
    }
}

fn warm_compute_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let vram_bytes = crate::host::host().map_or(0, |h| h.adapter_memory());
        let ram_bytes = system_total_ram();
        let on = warm_compute_enabled_for(
            std::env::var("JAXE_WARM_COMPUTE").ok().as_deref(),
            amd_host(),
            jaxe_shader::emit::on_vkd3d(),
            super::opening::enabled(),
            vram_bytes,
            ram_bytes,
        );
        if on {
            tracing::info!(
                vram_mib = vram_bytes >> 20,
                ram_mib = ram_bytes >> 20,
                "pipelines: deferred compute pipelines warmed into the driver cache at startup and released (default on 16 GB+ VRAM & 24 GB+ RAM AMD PCs; JAXE_WARM_COMPUTE=0 to disable)"
            );
        }
        on
    })
}

/// Whether a freshly made pipeline should stay resident in `Pending::made`
/// without waiting for a draw/dispatch ask: failed creations are cached so they
/// are not retried, and resident-marked pipelines stay live; deferred compute
/// and prewarming pipelines are released (`drop`) unless a title thread asked.
fn should_keep_made(failed: bool, keep_resident: bool) -> bool {
    failed || keep_resident
}

const DEFAULT_HOT_MAX: usize = 4096;
fn parse_hot_max(raw: Option<&str>) -> usize {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return DEFAULT_HOT_MAX;
    };
    match raw.to_ascii_lowercase().as_str() {
        "0" | "off" | "false" => 0,
        "all" | "max" | "unlimited" => usize::MAX,
        other => other.parse::<usize>().unwrap_or(DEFAULT_HOT_MAX),
    }
}

fn hot_max() -> usize {
    static MAX: OnceLock<usize> = OnceLock::new();
    *MAX.get_or_init(|| {
        let max = parse_hot_max(std::env::var("JAXE_PRELOAD_HOT_MAX").ok().as_deref());
        tracing::info!(
            hot_max = max,
            "pipelines: hot-PSO resident preload cap (JAXE_PRELOAD_HOT_MAX)"
        );
        max
    })
}

fn preload_resident_enabled() -> bool {
    if PREWARMING.load(Ordering::Relaxed) {
        return false;
    }
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        !std::env::var("JAXE_PRELOAD_RESIDENT").is_ok_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "off" | "false"
            )
        })
    })
}

/// What a host pipeline is made from, and the host pipeline once made.
pub(crate) struct Pending {
    focus: bool,
    alternate: OnceLock<Option<Box<HostPipeline>>>,
    shaders: Vec<Arc<Shader>>,
    /// The quad mask variant of another pipeline's ([`Pending::quad_of`]): the
    /// driver compiles its pixel program as another program.
    quad: bool,
    pub(crate) graphics: Option<Box<GraphicsState>>,
    queue_state: AtomicU8,
    made: OnceLock<Option<HostPipeline>>,
    misses: OnceLock<Option<Arc<crate::work::Losses>>>,
    /// What identifies it across runs (shader containers and state).
    key: String,
    /// The frame a draw or dispatch first asked for it in ([`first_ask`]).
    asked: AtomicU64,
    /// Its optional warmup was released or deferred for low commit
    /// ([`Pending::make`]): the title's creation of it queues it no more
    /// ([`queue`]), the first draw or dispatch with it does.
    warmed: AtomicBool,
    /// A compute pipeline the lazy preload leaves out ([`queue`]): the workers make it only for its
    /// blob, and not at all when its blob is on disk; its first dispatch then loads it.
    lazy: AtomicBool,
    /// Draws and dispatches dropped while it was being made: how many, the
    /// first and the last frame ([`note_dropped`]).
    #[cfg(feature = "diagnostics")]
    dropped: Mutex<Option<(u64, u64, u64)>>,
    /// A later frame has already asked for this missing pipeline to move up.
    promoted: AtomicBool,
    /// When a budgeted wait first dropped a draw with it ([`may_drop`]'s window starts there).
    dropped_since: OnceLock<(Instant, u64)>,
    /// The quad mask variant of this one's pipeline ([`Pending::quad_of`]),
    /// made with its graphics state.
    base: Option<Arc<Pending>>,
    /// Marked from the previous run's first-draw-ordered hot list.
    preload_resident: AtomicBool,
    hot_noted: AtomicBool,
    /// Last sampling window that recorded a ready pipeline for the next Play.
    recent_window: AtomicU64,
}

// SAFETY: D3D12 objects are free-threaded; the graphics state (whose input
// elements point into its own names) is only read after creation.
unsafe impl Send for Pending {}
// SAFETY: as above.
unsafe impl Sync for Pending {}

impl Pending {
    pub(crate) fn new(shaders: Vec<Arc<Shader>>, graphics: Option<Box<GraphicsState>>) -> Pending {
        let key = key_of(
            shaders.iter().map(|s| (s.stage, s.hash.as_str())),
            graphics.as_deref(),
        );
        Self::with_key(shaders, graphics, key)
    }

    fn from_listed(shaders: Vec<Arc<Shader>>, listed: super::created::Prepared) -> Pending {
        // A live shader may already own the same container under another
        // stage. In that case use the key of the resolved shaders.
        if shaders.len() == listed.shaders.len()
            && shaders
                .iter()
                .zip(&listed.shaders)
                .all(|(s, (stage, hash))| s.stage == *stage && s.hash == *hash)
        {
            Self::with_key(shaders, listed.graphics, listed.key)
        } else {
            Self::new(shaders, listed.graphics)
        }
    }

    fn with_key(
        shaders: Vec<Arc<Shader>>,
        graphics: Option<Box<GraphicsState>>,
        key: String,
    ) -> Pending {
        Pending {
            focus: shaders.iter().any(|s| crate::nodof::affects(&s.hash)),
            alternate: OnceLock::new(),
            shaders,
            graphics,
            queue_state: AtomicU8::new(NOT_QUEUED),
            made: OnceLock::new(),
            misses: OnceLock::new(),
            key,
            asked: AtomicU64::new(u64::MAX),
            warmed: AtomicBool::new(false),
            lazy: AtomicBool::new(false),
            #[cfg(feature = "diagnostics")]
            dropped: Mutex::new(None),
            promoted: AtomicBool::new(false),
            dropped_since: OnceLock::new(),
            base: None,
            preload_resident: AtomicBool::new(false),
            hot_noted: AtomicBool::new(false),
            recent_window: AtomicU64::new(0),
            quad: false,
        }
    }

    /// Each of its shaders as the host driver compiles it: a quad mask
    /// variant's pixel program is another program than its base's.
    fn stage_keys(&self) -> impl Iterator<Item = usize> + '_ {
        let quad = self.quad;
        self.shaders
            .iter()
            .map(move |s| Arc::as_ptr(s) as usize | usize::from(quad && s.stage == "pixel"))
    }

    /// What the quad mask variant of `base`'s host pipeline is made from
    /// (`super::quad_pipeline`): the same shaders and graphics state, and a key
    /// of its own.
    pub(crate) fn quad_of(base: &Arc<Pending>) -> Pending {
        Pending {
            focus: base.focus,
            alternate: OnceLock::new(),
            shaders: base.shaders.clone(),
            quad: true,
            graphics: None,
            queue_state: AtomicU8::new(NOT_QUEUED),
            made: OnceLock::new(),
            misses: OnceLock::new(),
            key: quad_key(&base.key),
            asked: AtomicU64::new(u64::MAX),
            warmed: AtomicBool::new(false),
            lazy: AtomicBool::new(false),
            #[cfg(feature = "diagnostics")]
            dropped: Mutex::new(None),
            promoted: AtomicBool::new(false),
            dropped_since: OnceLock::new(),
            base: Some(base.clone()),
            preload_resident: AtomicBool::new(false),
            hot_noted: AtomicBool::new(false),
            recent_window: AtomicU64::new(0),
        }
    }

    /// What identifies it across runs ([`key_of`]).
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(super) fn attribute(&self, why: crate::work::Miss) {
        #[cfg(feature = "bench")]
        if why == crate::work::Miss::Pending && crate::producer_trace::enabled() {
            crate::producer_trace::emit(
                "pipeline_skip",
                Instant::now(),
                0,
                trace_stage(self),
                false,
            );
        }
        if let Some(record) = self.misses.get_or_init(|| {
            let stages = self
                .shaders
                .iter()
                .map(|s| format!("{:?}/{}", s.stage, s.hash))
                .collect::<Vec<_>>()
                .join(",");
            crate::work::register(self.key.clone(), stages, left_out(&self.shaders))
        }) {
            record.note(why);
        }
    }

    pub(super) fn published(&self) -> Option<&HostPipeline> {
        if self.focus && crate::nodof::reversed() {
            return self.alternate.get()?.as_deref();
        }
        self.made.get()?.as_ref()
    }

    // Keep both host PSOs alive for in-flight lists. Never mutate the
    // canonical shader, its history key or its already translated program.
    fn other_focus(&self) -> Option<&HostPipeline> {
        self.alternate.get_or_init(|| {
            let shaders: Vec<_> = self.shaders.iter().map(|s| {
                if !crate::nodof::affects(&s.hash) {
                    return s.clone();
                }
                Arc::new(Shader {
                    opposite_focus: true,
                    cull: s.cull,
                    reflection: s.reflection,
                    stage: s.stage,
                    hash: s.hash.clone(),
                    container: s.container.clone(),
                    phone: s.phone,
                    ray_miss: s.ray_miss,
                    translated: OnceLock::new(),
                    quad: OnceLock::new(),
                })
            }).collect();
            if left_out(&shaders).is_some() || super::skipped_shader(&shaders).is_some() {
                return None;
            }
            let graphics = self.base.as_deref().unwrap_or(self).graphics.as_deref();
            HostPipeline::new(&shaders, graphics, self.quad).map(Box::new)
        }).as_deref()
    }

    pub(super) fn missing_cause(&self) -> crate::work::Miss {
        use crate::work::Miss;
        match self.made.get() {
            None => Miss::Pending,
            Some(None)
                if self
                    .shaders
                    .iter()
                    .any(|s| matches!(s.translated.get(), Some(None))) =>
            {
                Miss::Translation
            }
            Some(None) => Miss::Refused,
            // A worker can publish the pipeline after ready() returned None.
            Some(Some(_)) => Miss::Pending,
        }
    }

    /// Makes the host pipeline, and keeps it if it is a compute pipeline,
    /// if a draw has asked for it or if it cannot be made (which is kept
    /// as the answer); a graphics pipeline nothing has asked for is
    /// released, its blob on disk, and stands as not queued again. That
    /// choice is made under the queue's lock, where a first ask queues it
    /// ([`start`]): an ask before the choice is seen by it, and one after
    /// finds the pipeline not queued.
    fn make(&self, worker_pending: Option<&Arc<Pending>>) {
        self.make_with_headroom(worker_pending, nvidia_mesh_headroom);
    }

    fn make_with_headroom(
        &self,
        worker_pending: Option<&Arc<Pending>>,
        mesh_headroom: impl FnOnce() -> Option<u64>,
    ) {
        if self.made.get().is_some() {
            return;
        }
        if let Some(why) = left_out(&self.shaders) {
            tracing::info!(pipeline = %self.key, reason = why, "pipeline: left out");
            let first_refusal = self.made.set(None).is_ok();
            {
                let (lock, done) = &DONE;
                let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
                done.notify_all();
            }
            if first_refusal
                && let Some(pending) = worker_pending
            {
                ret_b_worker(pending, why);
            }
            return;
        }
        let host = || match &self.base {
            None => HostPipeline::new(&self.shaders, self.graphics.as_deref(), false),
            Some(base) => {
                let made = HostPipeline::new(&self.shaders, base.graphics.as_deref(), true);
                if let Some(p) = &made {
                    tracing::debug!(shaders = ?self.shaders, pixel_stage_added = p.quad_stage, "quad mask variant: made");
                    #[cfg(feature = "diagnostics")]
                    crate::draw::quad_variant_made(p.quad_stage);
                }
                made
            }
        };
        // A graphics pipeline nothing has asked for is made only for its
        // blob (released below), so not at all when its blob is there
        // already (`super::blobs::unless_on_disk`): at a start after the
        // first, the listed ones were all read and created from their blobs
        // and released again, 102,687 in 43 to 47 s of the menu's hold
        // (two runs: 17 GB of blobs read). A draw asking for it
        // since makes it now; one asking later finds it released.
        let prewarming = PREWARMING.load(Ordering::Relaxed);
        let computes = self.computes();
        let defer_compute = computes && self.lazy.load(Ordering::Relaxed);
        let keep_drawn = !prewarming && !computes && keep_drawn_pipeline(&self.key);
        let hot = !prewarming
            && !computes
            && self.preload_resident.load(Ordering::Relaxed)
            && preload_resident_enabled()
            && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed);
        let keep_quad = !prewarming
            && !computes
            && self.base.is_some()
            && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed);
        let keep_resident =
            !prewarming && ((computes && !defer_compute) || keep_drawn || keep_quad || hot);
        let for_driver = !prewarming
            && !keep_resident
            && (warms_driver(computes, &self.key)
                || (computes && defer_compute && warm_compute_enabled()));
        let warming = (!keep_resident && (defer_compute || !computes))
            && self.asked.load(Ordering::Relaxed) == u64::MAX
            && !for_driver;
        // As with a blob hit, finish only the speculative job. Recheck
        // asked under the queue lock below so a racing draw still builds.
        let (mut made, passed) = if !prewarming
            && self.asked.load(Ordering::Relaxed) == u64::MAX
            && self.shaders.iter().any(|s| s.stage == "mesh")
            && let Some(bytes) = mesh_headroom()
            && bytes < MESH_COMMIT_FLOOR
        {
            static WARNED: AtomicBool = AtomicBool::new(false);
            if !WARNED.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    commit_left_mib = bytes >> 20,
                    "pipelines: low Windows commit, deferring optional NVIDIA mesh builds to first draw"
                );
            }
            (None, true)
        } else {
            super::blobs::unless_on_disk(warming, host)
        };
        if passed {
            let released = {
                let _queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
                let asked = self.asked.load(Ordering::Relaxed) != u64::MAX;
                if !asked {
                    self.warmed.store(true, Ordering::Relaxed);
                    self.queue_state.store(NOT_QUEUED, Ordering::Relaxed);
                }
                !asked
            };
            if released {
                let (lock, done) = &DONE;
                let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
                done.notify_all();
                return;
            }
            made = host();
        }
        let compute = made.is_some() && computes;
        let keep = should_keep_made(made.is_none(), keep_resident) || {
            let _queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
            let asked = self.asked.load(Ordering::Relaxed) != u64::MAX;
            if !asked {
                self.warmed.store(true, Ordering::Relaxed);
                self.queue_state.store(NOT_QUEUED, Ordering::Relaxed);
            }
            asked
        };
        if keep {
            let kept = if compute {
                &KEPT_COMPUTE
            } else if hot {
                &KEPT_HOT
            } else {
                &KEPT_FOR_DRAWS
            };
            let prev = kept.fetch_add(u64::from(made.is_some()), Ordering::Relaxed);
            if (keep_drawn || keep_quad || hot)
                && made.is_some()
                && (prev + 1).is_multiple_of(DRAWN_COMMIT_CHECK_STRIDE)
            {
                refresh_drawn_commit_guard();
            }
            let _ = self.made.set(made);
        } else {
            RELEASED.fetch_add(1, Ordering::Relaxed);
            if for_driver && made.is_some() {
                MADE_FOR_DRIVER.fetch_add(1, Ordering::Relaxed);
            }
            drop(made);
        }
        {
            let (lock, done) = &DONE;
            let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
            done.notify_all();
        }
        #[cfg(feature = "diagnostics")]
        if let Some((count, first, last)) = self
            .dropped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            tracing::debug!(
                count,
                first,
                last,
                shaders = %self.named(),
                "pipeline: made after draws or dispatches with it were dropped while it was being made"
            );
        }
    }

    /// Whether it is a compute pipeline.
    fn computes(&self) -> bool {
        matches!(self.shaders.as_slice(), [only] if only.stage == "compute")
    }

    /// Whether what a draw or dispatch with it would have written can be
    /// lost for good when it is dropped ([`wait_lasting`]): a dispatch's
    /// results are read by later passes and frames, and the title's
    /// decoration bake draws its characters' skin once, while it loads.
    fn lasting(&self) -> bool {
        self.computes()
            || self
                .shaders
                .iter()
                .any(|s| crate::draw::BAKE_PIXEL_SHADERS.contains(&s.hash.as_str()))
    }

    /// Its shaders with the title's names for them, from their containers
    /// (diagnostics).
    #[cfg(feature = "diagnostics")]
    fn named(&self) -> String {
        let named: Vec<String> = self
            .shaders
            .iter()
            .map(|s| {
                format!(
                    "{} {} {}",
                    s.stage,
                    s.hash,
                    entry_name(&s.container).unwrap_or("?")
                )
            })
            .collect();
        named.join(", ")
    }
}

/// What identifies a title pipeline across runs: its shaders, by stage and
/// container hash, and all its graphics state holds.
pub(crate) fn key_of<'a>(
    shaders: impl Iterator<Item = (&'a str, &'a str)>,
    graphics: Option<&GraphicsState>,
) -> String {
    let mut key = blake3::Hasher::new();
    for (stage, hash) in shaders {
        key.update(stage.as_bytes());
        key.update(hash.as_bytes());
    }
    key.update(
        graphics
            .map(|g| g.describe())
            .unwrap_or_default()
            .as_bytes(),
    );
    key.finalize().to_hex()[..32].to_owned()
}

/// The title's name of a shader (`PS_<name>_<hash>_Wrapped`), as its
/// container holds it (diagnostics).
#[cfg(feature = "diagnostics")]
fn entry_name(container: &[u8]) -> Option<&str> {
    const END: &[u8] = b"_Wrapped";
    let end = container.windows(END.len()).position(|w| w == END)? + END.len();
    let start = container[..end]
        .iter()
        .rposition(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .map_or(0, |i| i + 1);
    std::str::from_utf8(&container[start..end]).ok()
}

#[cfg(feature = "bench")]
fn trace_stage(p: &Pending) -> u64 {
    if p.computes() {
        1
    } else if p.shaders.iter().any(|s| s.stage == "mesh") {
        2
    } else {
        3
    }
}

/// A draw or dispatch with `p` was dropped while it was being made
/// (diagnostics): its first such drop is said at once, with the shaders'
/// names; how many there were, and in which frames, when it is made. (The
/// frame lines' counts of drops by reason cover one second in five.)
#[cfg(feature = "diagnostics")]
pub(crate) fn note_dropped(p: &Pending) {
    let frame = crate::frame::current();
    let mut dropped = p.dropped.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((count, _, last)) = dropped.as_mut() {
        *count += 1;
        *last = frame;
        return;
    }
    *dropped = Some((1, frame, frame));
    drop(dropped);
    tracing::debug!(
        frame,
        lasting = p.lasting(),
        shaders = %p.named(),
        "pipeline: a draw or dispatch dropped while it is being made (the first with this pipeline)"
    );
}

/// Why a pipeline has no host pipeline (diagnostics): its shaders that do
/// not translate, else "refused" or "being made"; `None` if it has one.
#[cfg(feature = "diagnostics")]
pub(crate) fn missing(p: &Pending) -> Option<String> {
    match p.made.get() {
        Some(Some(_)) => None,
        None => Some("being made".into()),
        Some(None) => {
            let failed: Vec<String> = p
                .shaders
                .iter()
                .filter(|s| matches!(s.translated.get(), Some(None)))
                .map(|s| format!("{} {}", s.stage, s.hash))
                .collect();
            Some(if failed.is_empty() {
                format!("refused {:?}", p.shaders)
            } else {
                failed.join(" + ")
            })
        }
    }
}

/// Graphics pipelines kept for the draws that asked for them, compute
/// pipelines (all kept), and the graphics pipelines released as soon as
/// made because nothing had asked ([`Pending::make`]).
static KEPT_HOT: AtomicU64 = AtomicU64::new(0);
static MADE_FOR_DRIVER: AtomicU64 = AtomicU64::new(0);
static KEPT_FOR_DRAWS: AtomicU64 = AtomicU64::new(0);
static KEPT_COMPUTE: AtomicU64 = AtomicU64::new(0);
static RELEASED: AtomicU64 = AtomicU64::new(0);

/// Signalled whenever a worker has made a pipeline.
static DONE: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

/// Waiting allowed per title frame, over all threads.
const WAIT_BUDGET: Duration = Duration::from_millis(500);

/// Pipelines queued and not made yet.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// Pipelines queued and not made yet (for the frame line).
pub(crate) fn waiting() -> u64 {
    WAITING.load(Ordering::Relaxed)
}

/// Longest completed on-demand pipeline wait since the last present. A
/// title thread can make the pipeline itself. Background compiles never
/// count here, and parallel waits are deliberately not summed.
static LONGEST_WAIT_US: AtomicU64 = AtomicU64::new(0);

fn note_wait(p: &Pending, waited: Duration) {
    #[cfg(feature = "bench")]
    if crate::producer_trace::enabled() {
        let now = Instant::now();
        crate::producer_trace::interval("pipeline_wait", now - waited, now, trace_stage(p));
    }
    LONGEST_WAIT_US.fetch_max(waited.as_micros() as u64, Ordering::Relaxed);
    if !p.computes() {
        super::wait_rank::note(&p.key, waited.as_micros() as u64);
    }
}

pub(crate) fn take_longest_wait() -> u64 {
    LONGEST_WAIT_US.swap(0, Ordering::Relaxed)
}

/// The host pipeline if it is made (or is made within the frame's budget);
/// queues it on first use.
pub(crate) fn ready(p: &Arc<Pending>) -> Option<&HostPipeline> {
    let frame = crate::frame::current();
    if !p.computes() && !p.hot_noted.swap(true, Ordering::Relaxed) {
        super::created::note_hot(&p.key);
    }
    if p.asked.load(Ordering::Relaxed) == u64::MAX
        && p.asked
            .compare_exchange(u64::MAX, frame, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        // Record this pipeline as actually used, for prioritizing next run's compile order.
        super::created::note_used(&p.key);
        if !p.computes() {
            super::created::note_drawn(&p.key);
        }
        if let Some(base) = &p.base {
            // The next start makes the variant with its pipeline ([`listed`]).
            super::created::note_quad(&base.key);
        }
    }
    if p.focus && crate::nodof::reversed() {
        return p.other_focus();
    }
    if p.made.get().is_none() {
        let _demand = Demand::begin();
        // ZonX 1.3.3: skipping even a pixel downsample can leave the next
        // indirect dispatch with stale depth. Wait through a compile budget.
        if crate::cullfirst::on() && p.shaders.iter().any(|s| s.cull) {
            wait_for(p, frame);
        } else if !p.lasting()
            && may_drop(p)
            && let Some(budget) = pipeline_wait_budget()
        {
            start(p, REQUESTED);
            // Repeated requests normally keep their original place behind the
            // entire burst. Promote a still-visible draw once, never per draw.
            if p.queue_state.load(Ordering::Relaxed) == REQUESTED
                && promote_repeated_enabled()
                && first_repeat(p, frame)
            {
                bump(p);
            }
            wait_budgeted(p, frame, budget);
            if p.made.get().is_none() {
                // This pipeline has now lost a draw to the budget; past the
                // drop window, if one is set ([`may_drop`]), the next ask
                // waits in full (below).
                p.dropped_since.get_or_init(|| (Instant::now(), frame));
            }
        } else if waits_for_all() {
            // Work the title does once (bakes, skin, ray-tracing structures) always waits, smooth compiles or not:
            // dropped, it stays wrong for the run (black skin, broken ray tracing).
            wait_for(p, frame);
        } else {
            start(p, REQUESTED);
            wait(p, frame);
            if p.made.get().is_none() && p.lasting() && p.asked.load(Ordering::Relaxed) == frame {
                wait_lasting(p, frame);
            }
        }
    }
    let pipeline = p.made.get()?.as_ref()?;
    if super::warm::recent_enabled() {
        // Quad variants are constructed from their catalog entry on startup.
        let entry = p.base.as_ref().unwrap_or(p);
        super::warm::record_recent(&entry.recent_window, &entry.key, frame);
    }
    Some(pipeline)
}

fn parse_claim_direct(raw: Option<&str>) -> bool {
    !matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "off" | "false" | "no")
    )
}

/// Whether waiting callers in [`ready`] claim `NOT_QUEUED` pipelines directly
/// before queueing (`JAXE_PIPELINE_CLAIM_DIRECT`, default on;
/// `0`/`off`/`false`/`no` reverts to queueing before claiming).
fn claim_direct_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_claim_direct(
            std::env::var("JAXE_PIPELINE_CLAIM_DIRECT")
                .ok()
                .as_deref(),
        );
        tracing::info!(
            on,
            "pipelines: claim waited pipelines directly on the calling thread (JAXE_PIPELINE_CLAIM_DIRECT)"
        );
        on
    })
}

/// Whether a draw with `p` may still be dropped by a budgeted wait: before its first drop, and after it until the
/// pipeline is made, as in 06.1 to 06.3, unless `JAXE_PIPELINE_DROP_MS` caps that window (0: only once, as in 06.4
/// and 06.5, #335). A graphics or mesh pipeline whose load the driver turns into a compile (its own shader cache
/// missing the entry: up to a second each on AMD) is made by the workers meanwhile, side by side, and its draws pop
/// in instead of the frame stopping for each in turn.
fn may_drop(p: &Pending) -> bool {
    static WINDOW: OnceLock<Option<Duration>> = OnceLock::new();
    let window = *WINDOW.get_or_init(|| {
        let ms = std::env::var("JAXE_PIPELINE_DROP_MS").ok().and_then(|v| v.trim().parse::<u64>().ok());
        if smooth() {
            match ms {
                Some(ms) => tracing::info!(window_ms = ms, "pipelines: smooth compiles drop a draw while its pipeline is made, this long at most (JAXE_PIPELINE_DROP_MS)"),
                None => tracing::info!("pipelines: smooth compiles drop a draw until its pipeline is made (JAXE_PIPELINE_DROP_MS=<ms> caps it)"),
            }
        }
        ms.map(Duration::from_millis)
    });
    p.dropped_since
        .get()
        .is_none_or(|(t, _)| window.is_none_or(|w| t.elapsed() < w))
}

fn promote_repeated_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_PIPELINE_REPEAT").as_deref() == Ok("1"))
}

fn first_repeat(p: &Pending, frame: u64) -> bool {
    p.dropped_since.get().is_some_and(|&(_, first)| frame > first)
        && !p.promoted.swap(true, Ordering::Relaxed)
}

/// `JAXE_PIPELINE_SMOOTH=1`: draws the title repeats every frame wait at most the frame budget (8 ms unless
/// `JAXE_PIPELINE_WAIT_MS` says), then are dropped for that frame (pop-in). Once-only work still waits until made.
fn smooth() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("JAXE_PIPELINE_SMOOTH").is_some_and(|v| v == "1");
        if on {
            tracing::info!(
                "pipelines: smooth compiles (JAXE_PIPELINE_SMOOTH=1): no long waits, pop-in instead"
            );
        }
        on
    })
}

fn parse_wait_budget(raw: Option<&str>) -> Option<Duration> {
    let ms = raw?.trim().parse::<u64>().ok()?;
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// Opt-in per-frame wait budget (`JAXE_PIPELINE_WAIT_MS=<ms>`) for
/// non-lasting graphics pipelines. Unset or 0 keeps the default wait path.
fn pipeline_wait_budget() -> Option<Duration> {
    static BUDGET: OnceLock<Option<Duration>> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        // Smooth compiles (`JAXE_PIPELINE_SMOOTH=1`) with no budget asked: 8 ms a frame.
        let budget = parse_wait_budget(std::env::var("JAXE_PIPELINE_WAIT_MS").ok().as_deref())
            .or_else(|| smooth().then(|| Duration::from_millis(8)));
        if let Some(d) = budget {
            tracing::info!(
                budget_ms = d.as_millis() as u64,
                "pipelines: graphics pipelines use opt-in per-frame wait budget (JAXE_PIPELINE_WAIT_MS)"
            );
        }
        budget
    })
}

/// Whether a draw or dispatch whose pipeline is being made waits for it,
/// however long that takes: nothing is dropped for a pipeline that is
/// being made. On where the title's watchdog can be fed
/// ([`feed_watchdog_at`]: this build of the title); otherwise the frame's
/// budget ([`wait`]) and the waits past it ([`wait_lasting`]).
///
/// Two cold runs dropped the first frames of work the title
/// sets up once and then carries from frame to frame (hair strands, the
/// sky's and the lights' caches), and stayed wrong minutes after every
/// pipeline was made (hair broken, the scene darker); a warm run,
/// same build, dropped almost nothing and was right. A warm run's late
/// pipeline is rare (18 first drops in all of it) and costs one load or
/// compile (a tenth of a second mostly; graphics ones are made on the
/// waiting thread), so it is waited for too.
fn waits_for_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = HEARTBEAT.load(Ordering::Relaxed) != 0;
        tracing::info!(
            on,
            "pipelines: draws and dispatches wait for every pipeline being made, however long (where the title's \
             watchdog is fed)"
        );
        on
    })
}

/// The title's watchdog heartbeat (0: not known for this build).
static HEARTBEAT: AtomicUsize = AtomicUsize::new(0);

/// The title's watchdog heartbeat is at `at` (`jaxe_loader::watchdog_heartbeat`).
pub(crate) fn feed_watchdog_at(at: usize) {
    HEARTBEAT.store(at, Ordering::Relaxed);
    feeder();
}

/// Whether the watchdog is fed for the whole run and not only while a title
/// thread waits for a pipeline: with GPU-based validation on
/// (`JAXE_D3D12_GBV` with the debug layer; `crate::host`). Validation
/// patches every shader, a pipeline's first use then takes a third of a
/// second to a second with no title thread in [`wait_for`], and the
/// world's first frame outlasts the watchdog's 30 seconds (one run
/// was ended by the watchdog). A frame's time under validation
/// says nothing the watchdog should judge.
fn feeds_always() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("JAXE_D3D12_DEBUG").is_some()
            && std::env::var_os("JAXE_D3D12_GBV").is_some()
    })
}

/// Title threads waiting in [`wait_for`] now.
static IN_WAIT: AtomicU64 = AtomicU64::new(0);

/// A stretch of time in which title threads waited for pipelines
/// ([`wait_for`]), from the first wait to the last one's end with less
/// than a second between waits.
struct Episode {
    began: Instant,
    frame: u64,
    /// Library loads and compiles so far when it began, and those made by
    /// title threads ([`MADE_HERE`]).
    made: u64,
    here: u64,
    waits: u64,
    longest: Duration,
    /// When the last wait ended (`None` while one is under way).
    ended: Option<Instant>,
    /// Last request to save wait history while this frame is stuck.
    checkpoint: Option<(u64, Instant)>,
    /// When it was last said while under way ([`tell_episode`]).
    told: Option<Instant>,
}

static EPISODE: Mutex<Option<Episode>> = Mutex::new(None);

/// Library loads and compiles so far.
fn made_so_far() -> u64 {
    super::blobs::MADE.load(Ordering::Relaxed) + super::blobs::LOADED.load(Ordering::Relaxed)
}

/// Episodes under a second, and their milliseconds (said in the
/// "host pipelines: all made" line).
static SHORT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Waits for `p` until it is made: on this thread if no worker has taken
/// it, else until the worker is done. The watchdog is fed meanwhile
/// ([`feeder`]).
///
/// A compute pipeline is made here too, not put at the front of the queue
/// for a worker: in one cold run a thread that waited hid the title's next
/// dispatch, so one pipeline was made at a time (240 compute
/// pipelines, one or two in flight, 7 of the 8 workers idle). With every
/// pipeline queued at creation ([`created`]) the workers are all busy, and
/// a pipeline put at the front waited for one of them to come free; made
/// here, the title's next need is a compiler of its own beside the
/// workers. (The budgeted waits leave compute to the workers: a compile
/// can take many seconds, and those waits can end.)
fn wait_for(p: &Arc<Pending>, frame: u64) {
    let direct = claim_direct_enabled();
    if !direct {
        start(p, REQUESTED);
    }
    let _zone = jaxe_tracy::zone!("pipeline: wait until made");
    feeder();
    if IN_WAIT.fetch_add(1, Ordering::Relaxed) == 0 {
        let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
        match episode.as_mut() {
            Some(e) => e.ended = None,
            None => {
                *episode = Some(Episode {
                    began: Instant::now(),
                    frame,
                    made: made_so_far(),
                    here: MADE_HERE.load(Ordering::Relaxed),
                    waits: 0,
                    longest: Duration::ZERO,
                    ended: None,
                    checkpoint: None,
                    told: None,
                })
            }
        }
    }
    let started = Instant::now();
    let made_on_title_thread = claim_pending(p, direct);
    if made_on_title_thread {
        let _noted = crate::stall::doing(crate::stall::Doing::PipelineMake, frame);
        make_here(p);
    } else {
        if direct && p.made.get().is_none() {
            // A worker-only relay may still be queued as background work.
            // Promote it, or requeue it if a speculative build released it.
            // start checks the state under the same lock as release and pop.
            start(p, REQUESTED);
        }
        let _noted = crate::stall::doing(crate::stall::Doing::PipelineWait, frame);
        let _waiter = super::inherit::enter(p, false);
        let (lock, done) = &DONE;
        let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut said = Duration::from_secs(60);
        while p.made.get().is_none() {
            held = done
                .wait_timeout(held, Duration::from_secs(1))
                .unwrap_or_else(|e| e.into_inner())
                .0;
            if started.elapsed() >= said {
                said *= 2;
                tracing::warn!(
                    s = started.elapsed().as_secs(),
                    being_made = waiting(),
                    shaders = ?p.shaders,
                    "pipeline: a draw or dispatch is still waiting for it"
                );
            }
        }
    }
    let waited = started.elapsed();
    crate::frame_trace::span(started, started + waited);
    note_wait(p, waited);
    if waited >= Duration::from_millis(250) {
        tracing::info!(
            frame,
            ms = waited.as_millis() as u64,
            pipeline = %p.key,
            compute = p.computes(),
            made_on_title_thread,
            "pipeline: long wait on a title thread"
        );
    }
    // Remember slow compute loads (>= 50 ms) so future runs preload them ahead of dispatch.
    if p.computes()
        && waited >= Duration::from_millis(50)
        && p.made.get().is_some_and(Option::is_some)
    {
        super::opening::note_slow(&p.key);
    }
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = episode.as_mut() {
        e.waits += 1;
        e.longest = e.longest.max(waited);
        let now = Instant::now();
        if IN_WAIT.fetch_sub(1, Ordering::Relaxed) == 1 {
            e.ended = Some(now);
        }
        // The normal periodic save needs a later GPU submission. A single
        // frame can spend tens of seconds completing many different PSOs.
        if frame == crate::frame::current() && checkpoint_due(&mut e.checkpoint, frame, started, now) {
            drop(episode);
            super::blobs::save_waits_soon();
        }
    } else {
        IN_WAIT.fetch_sub(1, Ordering::Relaxed);
    }
}

fn checkpoint_due(last: &mut Option<(u64, Instant)>, frame: u64, started: Instant, now: Instant) -> bool {
    let (previous, since) = last.get_or_insert((frame, started));
    if *previous != frame {
        (*previous, *since) = (frame, started);
    }
    if now.duration_since(*since) < Duration::from_secs(5) {
        return false;
    }
    *since = now;
    true
}

#[test]
fn wait_checkpoints_follow_stalled_frames_without_repeating_for_each_waiter() {
    let start = Instant::now();
    let mut last = None;
    let mut due = |frame, from, to| {
        checkpoint_due(&mut last, frame, start + Duration::from_secs(from), start + Duration::from_secs(to))
    };
    assert!(!due(3, 0, 4));
    assert!(!due(4, 4, 5));
    assert!(due(4, 5, 9));
    assert!(!due(4, 4, 9));
    assert!(due(4, 9, 14));
    assert!(due(5, 14, 21));
}

/// Ends the episode if no wait is under way and the last ended a second
/// ago or more: said in a line if it took a second or more.
fn end_episode() {
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = episode.as_ref() else { return };
    let Some(ended) = e.ended else { return };
    if IN_WAIT.load(Ordering::Relaxed) != 0 || ended.elapsed() < Duration::from_secs(1) {
        return;
    }
    let took = ended.duration_since(e.began);
    if took >= Duration::from_secs(1) {
        tracing::debug!(
            frames_begun_meanwhile = crate::frame::current().saturating_sub(e.frame),
            first_frame = e.frame,
            s = format_args!("{:.1}", took.as_secs_f64()),
            pipelines_made_meanwhile = made_so_far().saturating_sub(e.made),
            made_by_title_threads = MADE_HERE.load(Ordering::Relaxed).saturating_sub(e.here),
            waits = e.waits,
            longest_s = format_args!("{:.1}", e.longest.as_secs_f64()),
            still_being_made = waiting(),
            "pipelines: title threads waited for pipelines being made"
        );
    } else {
        SHORT[0].fetch_add(1, Ordering::Relaxed);
        SHORT[1].fetch_add(took.as_millis() as u64, Ordering::Relaxed);
    }
    *episode = None;
}

/// Says an episode under way every 30 s (its end is said by
/// [`end_episode`]; in one run it never ended, and no single wait reached
/// the minute that [`wait_for`] warns at): how long so far, the pipelines
/// made meanwhile (by anyone: loaded or compiled), and who is making what.
fn tell_episode() {
    const EVERY: Duration = Duration::from_secs(30);
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = episode.as_mut() else { return };
    if e.told.unwrap_or(e.began).elapsed() < EVERY {
        return;
    }
    e.told = Some(Instant::now());
    let workers = WORKERS.load(Ordering::Relaxed);
    let busy = BUSY.load(Ordering::Relaxed);
    tracing::debug!(
        s = e.began.elapsed().as_secs(),
        first_frame = e.frame,
        frames_begun_meanwhile = crate::frame::current().saturating_sub(e.frame),
        pipelines_made_meanwhile = made_so_far().saturating_sub(e.made),
        made_by_title_threads = MADE_HERE.load(Ordering::Relaxed).saturating_sub(e.here),
        waits_ended = e.waits,
        title_threads_waiting = IN_WAIT.load(Ordering::Relaxed),
        title_threads_making = HERE_NOW.load(Ordering::Relaxed),
        workers_making = busy,
        workers_idle = workers.saturating_sub(busy),
        being_made = waiting(),
        "pipelines: title threads are waiting for pipelines being made (every 30 s while it lasts)"
    );
}

/// Starts, once, the thread that feeds the title's watchdog twice a second
/// while pipelines are queued or being made ([`WAITING`]) or a title thread
/// waits for one, or all the time ([`feeds_always`]) (its heartbeat changes,
/// as when the title advances: the watchdog ends the title after 30 seconds
/// without a change), and ends the wait episodes ([`end_episode`]).
///
/// While the queue is not empty, and not only while a title thread waits
/// in here: at its start the title maps its memory pool for some hundred
/// frames' worth of time without ending a frame, in no call of ours, and
/// that stretch grows with what the workers compile beside it (2.3 s with
/// every pipeline loaded from its blob in one run; with the blobs refused
/// and compiled anew, 88 s in another, and three more were ended by
/// the watchdog 30 s into it with no wait of ours under way).
fn feeder() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("jaxe-watchdog-feed".into()).spawn(|| {
            let mut fed = false;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let at = HEARTBEAT.load(Ordering::Relaxed);
                if at != 0
                    && (WAITING.load(Ordering::Relaxed) != 0
                        || IN_WAIT.load(Ordering::Relaxed) != 0
                        || AT_PHASES.load(Ordering::Relaxed)
                        || feeds_always())
                {
                    // SAFETY: the heartbeat of this build of the title
                    // (`jaxe_loader::watchdog_heartbeat`), an aligned
                    // 8-byte value in its mapped data; the title only
                    // stores times there and compares them.
                    unsafe { (*(at as *const AtomicU64)).fetch_add(1, Ordering::Relaxed) };
                    FEEDS.fetch_add(1, Ordering::Relaxed);
                    if !fed {
                        fed = true;
                        if feeds_always() {
                            tracing::info!("title's watchdog: fed for the whole run (GPU-based validation is on)");
                        } else {
                            tracing::info!("title's watchdog: fed while pipelines are being made");
                        }
                    }
                }
                end_episode();
                tell_episode();
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "title's watchdog: no thread to feed it");
        }
    });
}

/// Times the watchdog was fed ([`feeder`]).
static FEEDS: AtomicU64 = AtomicU64::new(0);

/// The waits past the frame's budget ([`wait_lasting`]) go only to work
/// the title asks for once (as first made they did not):
///
/// - Only in the frame a pipeline is first asked for. A program the title
///   runs every frame asks again in the next one and loses one frame's
///   output; one it runs once has no next frame. At world entry in one cold run
///   753 pipelines' lasting work and 562 others
///   were dropped in one frame; "made after drops" showed most of them
///   running every frame (CS_ComputeImposterTransform: 16,294 dispatches
///   dropped over 54 frames), and 15 of the 17 waits were lost, at
///   4 s a frame, until the 60 s the run had were gone.
/// - The pipeline waited for goes to the front of the queue: it waited
///   behind the 1,145 asked for before it, which a 4 s wait cannot outlast.
/// - In place of 60 s per run: waits bank a quarter of the time that
///   passes, up to this, so later once-work (a character baked as it
///   streams in) still finds some, and frames are held for no more than a
///   quarter of any long stretch.
const LASTING_BANK: Duration = Duration::from_secs(8);

/// Puts `p`, asked for and not taken by a worker yet, at the front of the queue.
fn bump(p: &Arc<Pending>) {
    let mut queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
    if p.queue_state.load(Ordering::Relaxed) == REQUESTED {
        // The entry further back is passed over once a worker has taken it.
        queue.requested.push_front(p.clone());
    }
}

/// A draw or dispatch keeps what it would write when its pipeline is still
/// being made:
///
/// - A graphics pipeline no worker has taken yet is made by the title's
///   thread that waits for it, within the frame's wait ([`wait`]), not
///   behind the queued ones. In one run the workers were
///   at the compute programs a change had made new (1,757 queued), and the
///   decoration bake's first draw (`PS_BakeDecorations`) waited
///   its 500 ms for one of them to come free and was dropped: its pipeline
///   was made 0.8 s after its first bind, the driver's part in 11 ms.
///   Graphics pipelines took a driver at most 2.1 s in those runs
///   (90% under 0.45 s); compute pipelines up to 14 s (90% under 2.6 s),
///   and are left to the workers.
/// - A draw or dispatch whose loss lasts ([`Pending::lasting`]) waits on
///   past the frame's wait ([`wait_lasting`]).
fn claim(p: &Pending) -> bool {
    claim_pending(p, false)
}

/// Only a caller committed to a full wait can claim before queueing.
fn claim_pending(p: &Pending, allow_unqueued: bool) -> bool {
    // The title thread cannot build the AMD reticle relay.
    if ret_b_selected(&p.key).is_some() && left_out(&p.shaders) == Some(AMD_OMISSION) {
        return false;
    }
    let _queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
    match p.queue_state.load(Ordering::Relaxed) {
        NOT_QUEUED if allow_unqueued => count_new(p),
        QUEUED | REQUESTED => {} // Already counted by start.
        _ => return false,
    }
    p.queue_state.store(MAKING, Ordering::Relaxed);
    true
}

/// Makes `p` on this thread ([`claim`]ed): counted as a worker counts it,
/// and the last one made says the queue ran out as a worker would (in one run
/// title threads made the last ones of world entry, and the "all
/// made" line after it never came).
fn make_here(p: &Pending) {
    HERE_NOW.fetch_add(1, Ordering::Relaxed);
    p.make(None);
    HERE_NOW.fetch_sub(1, Ordering::Relaxed);
    MADE_HERE.fetch_add(1, Ordering::Relaxed);
    finished(p);
}

/// Pipelines made by the title's threads that waited for them ([`claim`]).
static MADE_HERE: AtomicU64 = AtomicU64::new(0);
/// Title threads making a pipeline now ([`make_here`]), workers making one
/// now, and workers started ([`workers`]).
static HERE_NOW: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicU64 = AtomicU64::new(0);
static WORKERS: AtomicU64 = AtomicU64::new(0);

/// Pipelines being made now, by workers and by title threads.
pub(crate) fn making_now() -> u64 {
    BUSY.load(Ordering::Relaxed) + HERE_NOW.load(Ordering::Relaxed)
}

/// What all of a frame's waits past its budget may take ([`wait_lasting`]).
const LASTING_FRAME: Duration = Duration::from_secs(4);

/// Waits on for `p` after the frame's budget ([`wait`]) when what its draw
/// or dispatch writes would be lost for good: up to [`LASTING_FRAME`] for
/// all of a frame's such waits together, and what is banked
/// ([`LASTING_BANK`]), so no frame is held anywhere near the title's watchdog (about 30 s
/// without its main thread advancing, `jaxe-loader` `hooks`). A compute
/// pipeline is waited for, not made here: one can take a driver many
/// seconds, and a wait can end.
fn wait_lasting(p: &Arc<Pending>, frame: u64) {
    let _zone = jaxe_tracy::zone!("pipeline: wait past the frame's budget");
    /// The frame `frame_spent` is of; what was taken of it; what is
    /// banked ([`LASTING_BANK`]) and when that was last counted.
    struct Spent {
        frame: u64,
        frame_spent: Duration,
        bank: Option<(Duration, Instant)>,
    }
    static SPENT: Mutex<Spent> = Mutex::new(Spent {
        frame: u64::MAX,
        frame_spent: Duration::ZERO,
        bank: None,
    });
    let left = {
        let mut spent = SPENT.lock().unwrap_or_else(|e| e.into_inner());
        if spent.frame != frame {
            (spent.frame, spent.frame_spent) = (frame, Duration::ZERO);
        }
        let now = Instant::now();
        let (banked, at) = spent.bank.unwrap_or((LASTING_BANK, now));
        let room = (banked + now.duration_since(at) / 4).min(LASTING_BANK);
        spent.bank = Some((room, now));
        let left = LASTING_FRAME.saturating_sub(spent.frame_spent).min(room);
        spent.frame_spent += left;
        if let Some((banked, _)) = spent.bank.as_mut() {
            *banked = banked.saturating_sub(left);
        }
        left
    };
    if left.is_zero() {
        return;
    }
    let started = Instant::now();
    if !p.computes() && claim(p) {
        make_here(p);
    } else {
        bump(p);
        until_made(p, left);
    }
    let elapsed = started.elapsed();
    note_wait(p, elapsed);
    let waited = elapsed.min(left);
    {
        let mut spent = SPENT.lock().unwrap_or_else(|e| e.into_inner());
        if spent.frame == frame {
            spent.frame_spent = spent.frame_spent.saturating_sub(left - waited);
        }
        if let Some((banked, _)) = spent.bank.as_mut() {
            *banked = (*banked + (left - waited)).min(LASTING_BANK);
        }
    }
    let kept = p.made.get().is_some();
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::debug!(
            frame,
            ms = waited.as_millis() as u64,
            kept,
            "pipeline: a draw or dispatch whose loss would last waited for it past the frame's budget (the first)"
        );
    });
    KEPT[usize::from(!kept)].fetch_add(1, Ordering::Relaxed);
    KEPT_MS.fetch_add(waited.as_millis() as u64, Ordering::Relaxed);
}

/// Waits past the frames' budgets ([`wait_lasting`]) that ended with the
/// pipeline made, and those that did not; and their milliseconds.
static KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static KEPT_MS: AtomicU64 = AtomicU64::new(0);

/// Waits until `p` is made or `left` has passed.
fn until_made(p: &Pending, left: Duration) {
    let started = Instant::now();
    let _waiter = super::inherit::enter(p, false);
    let (lock, done) = &DONE;
    let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
    while p.made.get().is_none() {
        let rest = left.saturating_sub(started.elapsed());
        if rest.is_zero() {
            break;
        }
        held = done
            .wait_timeout(held, rest)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
}

/// The key of the quad mask variant of the pipeline with `key`.
fn quad_key(key: &str) -> String {
    blake3::hash(format!("{key} quad mask").as_bytes()).to_hex()[..32].to_owned()
}

/// Title pipelines by key: the title's creation of one the list named
/// gets the one queued or made already, and so does a second creation of
/// the same.
static SHARED: Mutex<Option<HashMap<String, Arc<Pending>>>> = Mutex::new(None);

/// The one pipeline with `p`'s key.
pub(crate) fn shared(p: Pending) -> Arc<Pending> {
    let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    shared
        .get_or_insert_with(HashMap::new)
        .entry(p.key.clone())
        .or_insert_with(|| Arc::new(p))
        .clone()
}

/// Schedules `p` for preloading and returns whether it needs preload work.
fn queue(p: &Arc<Pending>) -> bool {
    // One made and released already has its blob: its first draw makes it.
    if p.warmed.load(Ordering::Relaxed) {
        return false;
    }
    if p.shaders.is_empty() || super::skipped_shader(&p.shaders).is_some() {
        return false;
    }
    if p.computes() && !compute_all() && !was_used(&p.key) {
        let legacy = jaxe_shader::emit::ray_misses();
        // A slow key can survive an interrupted run with a stale usage list.
        let known = super::opening::previous().is_some_and(|keys| keys.contains(&p.key));
        if !known {
            if super::opening::enabled()
                && !(legacy && polaris_resolve(p.shaders[0].compute_symbol()))
            {
                return false;
            }
            // Eager mode or an unseen Polaris resolve. Only prepare the
            // missing blob on a worker, without retaining a live PSO.
            p.lazy.store(true, Ordering::Relaxed);
        }
    }
    // Once an opening scene has been recorded, compute PSOs not used in the opening (or measured
    // slow) are made only for their blob ([`Pending::lazy`]): with it on disk not at all, so they
    // never occupy RAM until dispatched. Without one (an update that changed the translation, a
    // new driver) the workers compile it now: left to its first dispatch, the title's thread
    // compiled it in play, 5-20 s freezes (RX 6900 XT, RX 9070 XT on 2026.12.10.2).
    if p.computes()
        && HEARTBEAT.load(Ordering::Relaxed) != 0
        && waits_for_all()
        && let Some(opening) = super::opening::previous()
        && !opening.contains(&p.key)
    {
        p.lazy.store(true, Ordering::Relaxed);
    }
    start(p, QUEUED);
    true
}

// Material permutations vary between flights through the same world. These
// resolve programs still run with ray misses, and a first-use driver compile
// can block the title for seconds per material. Match only the exact family.
fn polaris_resolve(symbol: Option<&str>) -> bool {
    symbol
        .and_then(|s| s.strip_prefix("CS_RaytracingResolve_"))
        .and_then(|s| s.strip_suffix("_Wrapped"))
        .is_some_and(|suffix| suffix.len() == 8 && suffix.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[test]
fn polaris_prepares_only_named_resolve_permutations() {
    let accepts = |input: &[u8]| polaris_resolve(super::compute_symbol(input));
    assert!(accepts(b"\0head:CS_RaytracingResolve_b1139868_Wrapped\0"));
    assert!(!accepts(b"\0CS_RaytracingResolveTest_b1139868_Wrapped\0"));
    assert!(!accepts(b"\0CS_RaytracingResolve_more_Wrapped\0"));
    assert!(!accepts(b"\0CS_DepthPyramid2_b1139868_Wrapped\0"));
    assert!(!accepts(b"\0unknown\0"));
}

#[test]
#[ignore = "private JAXE_TEST_SHADER_CACHE containing the Polaris flight's material shaders"]
fn polaris_resolve_symbols_cover_the_captured_compute_waits() {
    let data = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = data.strip_prefix(b"VICPSHD1").unwrap();
    let mut matches = HashSet::new();
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, tail) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = tail;
        if polaris_resolve(super::compute_symbol(input)) {
            matches.insert(blake3::hash(input).to_hex()[..16].to_owned());
        }
    }
    for hash in [
        "88d648c905124388", "6741171642c93081", "c4023b5da8f2ce0d",
        "2b7f74908db2fd5e", "154b14f2e16015a1", "2a227f58578215a1",
    ] {
        assert!(matches.contains(hash), "missed {hash}");
    }
    assert!(!matches.contains("caf96a3229145fa6"));
    eprintln!("{} resolve permutations recognized", matches.len());
}

/// `JAXE_COMPUTE_ALL=1`: every listed compute pipeline is made ahead, used or not.
///
/// With `JAXE_LAZY_COMPUTE=0` previously unused pipelines are warmed and
/// released. The override above treats them as used instead.
fn compute_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("JAXE_COMPUTE_ALL").is_some_and(|v| v == "1"))
}

/// Whether an earlier run used this pipeline. With no list yet (first runs) every one counts as used.
fn was_used(key: &str) -> bool {
    static USED: OnceLock<HashSet<String>> = OnceLock::new();
    let used = USED.get_or_init(|| {
        let used = super::created::used();
        if !used.is_empty() {
            tracing::info!(used = used.len(), "pipelines: compute pipelines made ahead only if an earlier run used them (JAXE_COMPUTE_ALL=1 makes all)");
        }
        used
    });
    used.is_empty() || used.contains(key)
}

static ORIGINAL_COMPUTES: AtomicU64 = AtomicU64::new(0);

pub(super) fn note_original_compute() {
    ORIGINAL_COMPUTES.fetch_add(1, Ordering::Relaxed);
}

// Keep preload scheduling intact and use the original program for this run.
// A dispatch records the pipeline key so the next run optimizes it.
pub(super) fn speculative_compute(hash: &str) -> bool {
    if compute_all()
        || on_demand()
        || !preload()
        || super::opening::enabled()
        || PREWARMING.load(Ordering::Relaxed)
        || crate::shader_replace::work_compute(hash)
    {
        return false;
    }
    let key = key_of(std::iter::once(("compute", hash)), None);
    !was_used(&key) && !super::opening::known_for_shader_work(&key)
}

/// At the title's creation of a pipeline: the one with its key, queued for
/// the workers. The first creation starts the listed ones ([`listed`]).
pub(crate) fn created(p: Pending) -> Arc<Pending> {
    static LISTED: std::sync::Once = std::sync::Once::new();
    if on_demand() {
        CREATED[usize::from(p.computes())].fetch_add(1, Ordering::Relaxed);
        static RAN: OnceLock<HashSet<String>> = OnceLock::new();
        let ran = RAN.get_or_init(|| &super::created::used() | &super::created::drawn()).contains(&p.key);
        let p = shared(p);
        if ran && !p.shaders.is_empty() {
            start(&p, QUEUED);
        }
        return p;
    }
    if preload() {
        LISTED.call_once(listed);
    }
    CREATED[usize::from(p.computes())].fetch_add(1, Ordering::Relaxed);
    let p = shared(p);
    queue(&p);
    p
}

/// Queues every pipeline the list of earlier runs names
/// (`super::created`), on a thread of its own, and starts the progress
/// ([`progress`]). The title creates its first pipelines in its first
/// seconds, before its menu; from then the workers have the whole set, the
/// second batch included, which the title itself creates only when its
/// world loads.
///
/// With each listed pipeline the quad mask variant ([`Pending::quad_of`])
/// if it draws to a target set a variant was drawn with. The title sets a
/// quad sample mask for the fading draws of its G-buffer draw lists, LOD
/// cross-fades and entity alpha, and one title pipeline serves its masked
/// and unmasked draws:
/// which pipelines fade is said only at the draw, but a creation
/// says what it draws to. In one run 382 of the 451 pipelines with a
/// variant drew to the two six-target sets, which 6,924 of the listed
/// creations do.
/// `JAXE_PRELOAD=0`: the pipelines earlier runs met are not made ahead: no hold at the menu, no wait at the world's
/// start; each is made when first drawn (from its blob on disk when an earlier run made it, a quick load). The cost:
/// a pipeline never made before is compiled at its first draw (a hitch, or pop-in with smooth compiles).
fn preload() -> bool {
    if strict_start() {
        return true;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("JAXE_PRELOAD").is_none_or(|v| v != "0");
        if !on {
            tracing::info!(
                "pipelines: none made ahead (JAXE_PRELOAD=0); each made at its first draw"
            );
        }
        on
    })
}

/// Whether the quad mask variants of the listed pipelines are made ahead of
/// time ([`listed`]).
///
/// The host driver compiles a quad mask variant as its own pipeline (its own
/// pixel program), so making all of them ahead of time is a compile of every
/// one of them, and a run may never draw most of them (11,217 of the 88,546
/// on a card whose driver takes seconds a pipeline). The reference leaves
/// them out too: its quad prewarm is off by default, and a draw that
/// asks for a variant waits for it then.
///
/// `JAXE_QUAD_PREWARM=1` makes them all ahead of time as before.
fn quad_prewarm() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_QUAD_PREWARM").is_ok_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
        });
        if on {
            tracing::info!(
                "pipelines (JAXE_QUAD_PREWARM): the quad mask variants of every listed pipeline are made ahead of time"
            );
        }
        on
    })
}

fn listed() {
    HOLD.store(true, Ordering::Relaxed);
    let spawned = std::thread::Builder::new()
        .name("jaxe-pipelines-listed".into())
        .spawn(|| {
            let began = Instant::now();
            let list = super::created::list();
            let bytes = super::created::container_bytes();
            let mut stored = super::created::ListedShaders::new(&bytes);
            let hot_order = super::created::hots_ordered();
            let hot_keys: HashSet<String> = if preload_resident_enabled() {
                hot_order.iter().cloned()
                    .take(hot_max())
                    .collect()
            } else {
                HashSet::new()
            };
            let mut hot_marked = 0u64;
            // Pipelines actually drawn with in earlier runs come first: they are the ones
            // the title will need immediately, and on a cold cache they must not wait
            // behind the tens of thousands it never touches.
            let used = super::created::used();
            let mut list = super::created::prepare_list(list, &used);
            let ranked = super::warm::prioritize(&mut list, &hot_order);
            if !PREWARMING.load(Ordering::Relaxed) {
                super::warm::prioritize_recent(&mut list, &ranked, &hot_keys, &used);
            }
            super::wait_rank::prioritize(&mut list, &used);
            let mut candidates = Vec::new();
            if !used.is_empty() {
                tracing::info!(
                    used = used.len(),
                    "pipelines: previously used pipelines prioritized"
                );
            }
            let all_quads = quad_prewarm();
            let slow_quads = if all_quads || PREWARMING.load(Ordering::Relaxed) {
                HashSet::new()
            } else {
                super::wait_rank::slow_quads(&list, quad_key)
            };
            let target_sets: HashSet<String> = if all_quads {
                let with_variant = super::created::quads();
                list.iter()
                    .filter(|p| with_variant.contains(&p.key))
                    .filter_map(|p| Some(p.graphics.as_ref()?.target_set()))
                    .collect()
            } else {
                HashSet::new()
            };
            let [mut queued, mut variants, mut without_shader] = [0u64; 3];
            // Prioritize translation for the pipelines we actually schedule in Play.
            // Standalone precompilation still prepares the full shader catalog.
            let offline = PREWARMING.load(Ordering::Relaxed);
            let mut seen_shaders: HashSet<usize> = HashSet::new();
            let mut unique_shaders: Vec<Arc<Shader>> = Vec::new();
            let listed_count = list.len();
            for listed in list {
                let shaders: Option<Vec<Arc<Shader>>> = listed
                    .shaders
                    .iter()
                    .map(|(stage, hash)| stored.resolve(stage, hash))
                    .collect();
                let Some(shaders) = shaders else {
                    without_shader += 1;
                    continue;
                };
                let variant = slow_quads.contains(&listed.key)
                    || (!target_sets.is_empty()
                        && listed.graphics.as_ref()
                            .is_some_and(|g| target_sets.contains(&g.target_set())));
                let p = shared(Pending::from_listed(shaders, listed));
                if !p.computes() && hot_keys.contains(p.key()) {
                    p.preload_resident.store(true, Ordering::Relaxed);
                    hot_marked += 1;
                }
                let scheduled = queue(&p);
                if offline || scheduled {
                    for shader in &p.shaders {
                        if seen_shaders.insert(Arc::as_ptr(shader) as usize) {
                            unique_shaders.push(Arc::clone(shader));
                        }
                    }
                }
                if scheduled {
                    queued += 1;
                    if ranked.contains(p.key())
                        && p.queue_state.load(Ordering::Relaxed) != NOT_QUEUED
                    {
                        crate::work::WARM.fetch_add(1, Ordering::Relaxed);
                    }
                }
                if candidates.len() < 4096
                    && used.contains(p.key())
                    && if p.computes() {
                        p.lazy.load(Ordering::Relaxed)
                    } else {
                        !p.preload_resident.load(Ordering::Relaxed) && !keep_drawn_pipeline(p.key())
                    }
                    && !p.shaders.is_empty()
                    && super::skipped_shader(&p.shaders).is_none()
                {
                    candidates.push(p.clone());
                }
                // The quad mask variant of a listed pipeline is not made ahead of
                // time unless full or targeted prewarming is enabled. The host driver
                // compiles each variant as its own pipeline (its own pixel
                // program), so making all of them ahead of time is a compile of
                // every one of them that a run may never draw. The reference
                // leaves them out too (its quad prewarm is off by
                // default), and a draw that asks for one waits for it then
                // ([`ready`]), with the frame's budget when it is asked for.
                if variant {
                    let q = shared(Pending::quad_of(&p));
                    if hot_keys.contains(q.key()) {
                        q.preload_resident.store(true, Ordering::Relaxed);
                        hot_marked += 1;
                    }
                    if queue(&q) {
                        variants += 1;
                    }
                }
            }
            // Live creations can already be in flight. They share the same OnceLock.
            let pretranslate = unique_shaders.len();
            if pretranslate > 0 && WORKERS.load(Ordering::Relaxed) != 0 {
                let mut queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
                TRANSLATION_TOTAL.store(pretranslate as u64, Ordering::Relaxed);
                queue.pretranslate.extend(unique_shaders);
                AVAILABLE.notify_all();
            }
            tracing::info!(
                listed = listed_count,
                queued,
                pretranslate_shaders = pretranslate,
                quad_mask_variants = variants,
                hot_resident = hot_marked,
                their_target_sets = target_sets.len(),
                without_a_stored_shader = without_shader,
                ms = began.elapsed().as_millis() as u64,
                "pipelines: those of the title's creations in earlier runs are queued"
            );
            if std::env::var("JAXE_IDLE_PREWARM").as_deref() != Ok("0")
                && !PREWARMING.load(Ordering::Relaxed)
            {
                candidates.reverse();
                IDLE.lock().unwrap_or_else(|e| e.into_inner()).candidates = candidates;
            }
            LISTED_QUEUED.store(true, Ordering::Release);
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread to queue the listed ones");
        LIST_FAILED.store(true, Ordering::Relaxed);
        LISTED_QUEUED.store(true, Ordering::Release);
    }
    if !PREWARMING.load(Ordering::Relaxed) {
        progress();
    }
}

struct Idle {
    candidates: Vec<Arc<Pending>>,
    running: Vec<Arc<Pending>>,
    remaining: usize,
    quiet: u8,
}

static IDLE: Mutex<Idle> = Mutex::new(Idle {
    candidates: Vec::new(),
    running: Vec::new(),
    remaining: 64,
    quiet: 0,
});

fn can_prepare(idle: &mut Idle, busy: bool) -> bool {
    if busy {
        idle.quiet = 0;
        return false;
    }
    idle.quiet = idle.quiet.saturating_add(1);
    idle.quiet >= 2 && idle.remaining > 0 && !idle.candidates.is_empty()
}

/// Called from the existing second sampler. Do not compile inline, wait for
/// a lock on the render thread, or open a second queue for idle work.
pub(crate) fn idle_tick() {
    if !LISTED_QUEUED.load(Ordering::Acquire) || WORKERS.load(Ordering::Relaxed) == 0 {
        return;
    }
    let Ok(mut idle) = IDLE.try_lock() else {
        return;
    };
    idle.running.retain(|p| {
        if let Some(result) = p.made.get() {
            if result.is_some() && p.asked.load(Ordering::Relaxed) == u64::MAX {
                crate::work::IDLE.fetch_add(1, Ordering::Relaxed);
            }
            false
        } else {
            p.queue_state.load(Ordering::Relaxed) != NOT_QUEUED
        }
    });
    let busy = holding_input()
        || waiting() != 0
        || translations_pending()
        || DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
        || crate::cardmem::figures().is_none_or(|f| f.used.saturating_add(256 << 20) > f.target());
    crate::work::idle_state(idle.remaining, idle.candidates.len(), busy);
    if !can_prepare(&mut idle, busy) {
        return;
    }
    let Ok(mut queue) = the_queue().try_lock() else {
        return;
    };
    if waiting() != 0 {
        return;
    }
    for _ in 0..256 {
        let Some(p) = idle.candidates.pop() else {
            break;
        };
        if p.made.get().is_some()
            || p.queue_state.load(Ordering::Relaxed) != NOT_QUEUED
            || p.asked.load(Ordering::Relaxed) != u64::MAX
            || (!p.computes() && !preload_resident_enabled())
        {
            continue;
        }
        // Materialize a previously blob-only pipeline at normal preload priority.
        // A draw arriving now promotes the same entry in the usual way.
        p.lazy.store(false, Ordering::Relaxed);
        p.preload_resident.store(true, Ordering::Relaxed);
        p.warmed.store(false, Ordering::Relaxed);
        if queue.push(&p, QUEUED) == Some(true) {
            count_new(&p);
            idle.running.push(p);
            idle.remaining -= 1;
            AVAILABLE.notify_one();
            if idle.running.len() >= 2 || idle.remaining == 0 {
                break;
            }
        }
    }
}

#[test]
fn requested_pipeline_overtakes_speculation_and_leaves_no_duplicate() {
    let mut queue = Queue::new();
    let warm = Arc::new(Pending::with_key(vec![], None, "warm".into()));
    let urgent = Arc::new(Pending::with_key(vec![], None, "urgent".into()));
    assert_eq!(queue.push(&warm, QUEUED), Some(true));
    assert_eq!(queue.push(&urgent, QUEUED), Some(true));
    assert_eq!(queue.push(&urgent, REQUESTED), Some(false));
    assert!(matches!(queue.pop(23), Some(Work::Pipeline(p)) if Arc::ptr_eq(&p, &urgent)));
    assert!(matches!(queue.pop(0), Some(Work::Pipeline(p)) if Arc::ptr_eq(&p, &warm)));
    assert!(queue.pop(0).is_none());
}

#[test]
fn idle_prewarm_requires_consecutive_quiet_samples_and_stops_at_budget() {
    let mut idle = Idle {
        candidates: Vec::new(),
        running: Vec::new(),
        remaining: 1,
        quiet: 0,
    };
    assert!(!can_prepare(&mut idle, false));
    assert!(!can_prepare(&mut idle, true));
    assert_eq!(idle.quiet, 0);
    assert!(!can_prepare(&mut idle, false));
    assert!(!can_prepare(&mut idle, false)); // no historical work
    assert!(reserve_worker(24, 18, 1));
    assert!(!reserve_worker(24, 17, 1));
    assert!(!reserve_worker(2, 1, 1));
    assert!(!reserve_worker(24, 23, 0));
    idle.candidates
        .push(Arc::new(Pending::with_key(vec![], None, "test".into())));
    assert!(!can_prepare(&mut idle, true));
    assert!(!can_prepare(&mut idle, false));
    assert!(can_prepare(&mut idle, false));
    idle.remaining = 0;
    assert!(!can_prepare(&mut idle, false));
}

/// Whether [`listed`] has queued all it had.
static LIST_FAILED: AtomicBool = AtomicBool::new(false);
static LISTED_QUEUED: AtomicBool = AtomicBool::new(false);

/// Whether the title is kept at its menu ([`holding_input`]).
static HOLD: AtomicBool = AtomicBool::new(false);

/// Hold input once while discovering and preparing the menu batch.
/// Releasing the hold never cancels a job or marks it complete.
pub fn holding_input() -> bool {
    HOLD.load(Ordering::Acquire)
}

/// Benchmarks never dismiss the loading gate on a driver stall: a timeout is not completion.
fn strict_start() -> bool {
    static STRICT: OnceLock<bool> = OnceLock::new();
    *STRICT.get_or_init(|| {
        ["JAXE_DRIVE_BENCH", "JAXE_STRICT_SHADERS"]
            .iter()
            .any(|key| std::env::var_os(key).is_some_and(|v| v == "1"))
    })
}

/// `JAXE_BENCH_ON_DEMAND=1`: only the pipelines earlier runs used are made ahead, in a benchmark too. For comparing
/// shader translations with a cold cache: warm-up laps make the rest of what the route draws. Laps scored this way must show no draw without a pipeline.
fn on_demand() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("JAXE_BENCH_ON_DEMAND").is_some_and(|v| v == "1"))
}

/// A benchmark must see the list queued and the queue drained before it starts.
pub(super) fn ready_for_benchmark() -> bool {
    if on_demand() {
        return !holding_input() && WAITING.load(Ordering::Relaxed) == 0;
    }
    !holding_input() && current_progress(0).active.complete()
}

/// A slow first launch can still have thousands of shaders in progress
/// when the initial hold expires. Extend only while completions continue.
/// Explicit user limits and strict benchmark behavior take precedence.
struct StartupHold {
    limit: Duration,
    progress_grace: bool,
}

impl StartupHold {
    fn new() -> Self {
        let explicit = std::env::var("JAXE_HOLD_MAX_S")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok());
        Self {
            limit: Duration::from_secs(explicit.unwrap_or(120)),
            progress_grace: explicit.is_none()
                && std::env::var("JAXE_PRELOAD_GRACE").as_deref() == Ok("1"),
        }
    }

    fn expired(&self, elapsed: Duration, quiet: Duration) -> bool {
        elapsed >= self.limit
            && (!self.progress_grace
                || quiet >= Duration::from_secs(10)
                || elapsed >= Duration::from_secs(600))
    }
}

#[test]
fn startup_grace_requires_recent_completions_and_always_ends() {
    let secs = Duration::from_secs;
    let hold = StartupHold { limit: secs(120), progress_grace: true };
    assert!(!hold.expired(secs(119), secs(15)));
    assert!(!hold.expired(secs(120), secs(1)));
    assert!(hold.expired(secs(131), secs(10)));
    assert!(hold.expired(secs(600), secs(0)));
    let fixed = StartupHold { limit: secs(12), progress_grace: false };
    assert!(fixed.expired(secs(12), secs(0)));
}

const STALLED: Duration = Duration::from_secs(60);

// The title creates its menu pipelines over the first four seconds. Let
// discovery overlap actual work. After that, confirm the queue stayed
// drained across polls, including jobs started and finished between them.
#[derive(Default)]
struct MenuDrain {
    empty: Option<(u64, Duration)>,
}

impl MenuDrain {
    fn settled(&mut self, elapsed: Duration, batch: Batch) -> bool {
        if !batch.active.complete() {
            self.empty = None;
            return false;
        }
        let total = batch.active.total;
        let (last, since) = *self.empty.get_or_insert((total, elapsed));
        if last != total {
            self.empty = Some((total, elapsed));
            return false;
        }
        let quiet = elapsed - since;
        quiet >= Duration::from_secs(3)
            || (elapsed >= Duration::from_secs(4) && quiet >= Duration::from_millis(250))
    }
}

/// Whether the title stands in [`wait_until_all_made`] (its watchdog is
/// fed meanwhile, [`feeder`]).
static AT_PHASES: AtomicBool = AtomicBool::new(false);

/// Returns when no pipeline is queued or being made: called on the
/// title's thread where the title itself waits for all its pipeline jobs,
/// at the end of the routine that builds its render phases
/// (`frame_render_phases_create`).
/// That routine's constructors create the
/// title's second batch, some 23,500 pipelines, after the start is
/// pressed, and then wait with no limit for the console's compiles; here
/// a creation returns at once, so that wait is over at once and the world
/// started 23 s later with the batch still being made. In a run whose
/// list named the batch ([`listed`]) the queue is empty by then, and this
/// returns at once; in a first run the title stands on its loading screen
/// until the batch is made, the count at the top ([`progress`]).
pub fn wait_until_all_made() {
    if !preload() {
        return;
    }
    let began = Instant::now();
    let waiting = WAITING.load(Ordering::Relaxed);
    feeder();
    AT_PHASES.store(true, Ordering::Relaxed);
    // After 60 s without a pipeline or translation finishing, the title goes on: the remaining pipelines are made
    // when drawn.
    let mut moved = (preload_progress(), Instant::now());
    let hold_policy = StartupHold::new();
    while WAITING.load(Ordering::Relaxed) > 0 || translations_pending() {
        std::thread::sleep(Duration::from_millis(50));
        let progress = preload_progress();
        if progress != moved.0 {
            moved = (progress, Instant::now());
        } else if !strict_start() && moved.1.elapsed() >= STALLED {
            tracing::warn!(
                left = WAITING.load(Ordering::Relaxed),
                "pipelines: no pipeline or shader translation completed for 60 s; remaining pipelines will be made later"
            );
            break;
        }
        if !strict_start() && hold_policy.expired(began.elapsed(), moved.1.elapsed()) {
            tracing::warn!(
                left = WAITING.load(Ordering::Relaxed),
                elapsed_s = began.elapsed().as_secs(),
                "pipelines: hard cap reached; the title goes on, remaining pipelines compiled on-demand"
            );
            break;
        }
    }
    AT_PHASES.store(false, Ordering::Relaxed);
    tracing::info!(
        queued_at_its_start = waiting,
        ms = began.elapsed().as_millis() as u64,
        still_queued = WAITING.load(Ordering::Relaxed),
        "pipelines: the title's render phase preload wait ended"
    );
}

// Jobs are counted when first queued, including ones which finish before
// the list has been read. Promoting or claiming a job never adds to the total.
static ENQUEUED: AtomicU64 = AtomicU64::new(0);
static COMPUTE_PENDING: AtomicU64 = AtomicU64::new(0);
static TRANSLATION_TOTAL: AtomicU64 = AtomicU64::new(0);

fn translations_pending() -> bool {
    TRANSLATED.load(Ordering::Relaxed) < TRANSLATION_TOTAL.load(Ordering::Relaxed)
}

fn current_progress(batch_from: u64) -> Batch {
    let listed = LISTED_QUEUED.load(Ordering::Acquire);
    let made = FINISHED.load(Ordering::Acquire);
    let total = ENQUEUED.load(Ordering::Acquire).max(made);
    Batch::new(
        listed,
        (TRANSLATED.load(Ordering::Relaxed), TRANSLATION_TOTAL.load(Ordering::Relaxed)),
        (made.saturating_sub(batch_from), total.saturating_sub(batch_from)),
    )
}

/// Offline shader preparation. Never describe a timeout as a successful warm.
pub(crate) fn precompile() -> Result<u64, String> {
    PREWARMING.store(true, Ordering::Relaxed);
    struct Offline;
    impl Drop for Offline {
        fn drop(&mut self) {
            PREWARMING.store(false, Ordering::Relaxed);
            HOLD.store(false, Ordering::Release);
        }
    }
    let _offline = Offline;
    let prior_failures = super::blobs::COMPILER_FAILURES.load(Ordering::Relaxed);
    let began = Instant::now();
    listed();
    let mut eta = Estimate::default();
    let mut printed = None;
    let activity = || (preload_progress(), ENQUEUED.load(Ordering::Acquire));
    let mut moved = (activity(), Instant::now());
    loop {
        let batch = current_progress(0);
        let p = batch.active;
        if LIST_FAILED.load(Ordering::Acquire) {
            return Err("could not start the pipeline list reader".into());
        }
        let counts = activity();
        if counts != moved.0 {
            moved = (counts, Instant::now());
        }
        if p.complete() {
            let failures = super::blobs::COMPILER_FAILURES.load(Ordering::Relaxed) - prior_failures;
            if failures != 0 {
                return Err(format!("precompile incomplete after {failures} driver or memory failures"));
            }
            if p.total > 0 {
                println!("precompile: {} {} in {:.1}s", p.title(), p.count(), began.elapsed().as_secs_f64());
            }
            return Ok(p.done);
        }
        if !strict_start() && moved.1.elapsed() > Duration::from_secs(60) {
            return Err(super::offline::stalled(batch));
        }
        let elapsed = began.elapsed();
        let remaining = eta.remaining(elapsed, p, COMPUTE_PENDING.load(Ordering::Relaxed));
        if batch.should_print(printed, elapsed) {
            let workers = WORKERS.load(Ordering::Relaxed);
            let activity = super::compile::driver_activity();
            println!(
                "precompile: {} | {workers} workers, {activity}",
                batch.console(remaining.as_deref())
            );
            printed = Some((batch, elapsed));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Pipelines made of those ever queued (by workers and by title threads).
static FINISHED: AtomicU64 = AtomicU64::new(0);

/// The translation lane can be busy while no pipeline finishes.
fn preload_progress() -> (u64, u64) {
    (
        FINISHED.load(Ordering::Relaxed),
        TRANSLATED.load(Ordering::Relaxed),
    )
}

static TRANSLATED: AtomicU64 = AtomicU64::new(0);

fn count_new(p: &Pending) {
    if p.computes() {
        COMPUTE_PENDING.fetch_add(1, Ordering::Relaxed);
    }
    ENQUEUED.fetch_add(1, Ordering::Release);
    PEAK.fetch_max(WAITING.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
}

/// One left the queue made.
fn finished(p: &Pending) {
    if p.computes() {
        COMPUTE_PENDING.fetch_sub(1, Ordering::Relaxed);
    }
    FINISHED.fetch_add(1, Ordering::Release);
    if WAITING.fetch_sub(1, Ordering::Relaxed) == 1 {
        say_drained();
    }
}

/// Starts the thread that shows the queue's progress across the top of
/// the picture while pipelines are being made, a bar and "made / of" for
/// the batch since the queue was last empty (while the title is held, and
/// later for a batch of [`SHOWN_FROM`] or more), and that ends the hold.
fn progress() {
    /// A batch smaller than this after the hold is not shown: a handful
    /// made in play would flash the bar.
    const SHOWN_FROM: u64 = 10;
    let spawned = std::thread::Builder::new().name("jaxe-pipelines-progress".into()).spawn(|| {
        // What was finished when the batch began, and since when the queue is empty.
        let mut batch_from = 0;
        let began = Instant::now();
        let mut eta = Estimate::default();
        let hold_policy = StartupHold::new();
        let mut drain = MenuDrain::default();
        let mut shown = None;
        let mut stuck = (preload_progress(), Instant::now());
        let mut recorded = false;
        let mut last_counts = Instant::now();
        loop {
            let poll_ms = if shown.is_some() { 100 } else { 250 };
            std::thread::sleep(Duration::from_millis(poll_ms));
            // Snapshot dispatched compute PSOs 600 frames (~10 s at 60 fps) after entering the world.
            if !recorded
                && crate::capture::first_world_frame()
                    .is_some_and(|first| crate::queue::presented().saturating_sub(first) >= 600)
            {
                recorded = true;
                let shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
                let keys = shared
                    .as_ref()
                    .into_iter()
                    .flat_map(|map| map.values())
                    .filter(|p| p.computes() && p.asked.load(Ordering::Relaxed) != u64::MAX)
                    .map(|p| p.key.clone())
                    .collect();
                drop(shared);
                super::opening::record(keys);
            }
            let batch = current_progress(batch_from);
            let p = batch.active;
            let made = p.done;
            if holding_input() {
                let progress = preload_progress();
                if progress != stuck.0 {
                    stuck = (progress, Instant::now());
                }
                let elapsed = began.elapsed();
                let stalled = stuck.1.elapsed() >= STALLED;
                if drain.settled(elapsed, batch) {
                    HOLD.store(false, Ordering::Release);
                    tracing::info!(
                        jobs = made,
                        loaded_with_blob = super::blobs::LOADED.load(Ordering::Relaxed),
                        made_without = super::blobs::MADE.load(Ordering::Relaxed),
                        skipped_on_disk = super::blobs::PASSED_OVER.load(Ordering::Relaxed),
                        speculative_original_compute = ORIGINAL_COMPUTES.load(Ordering::Relaxed),
                        "pipelines: startup preparation complete, the title gets its input"
                    );
                } else if !strict_start() && (hold_policy.expired(elapsed, stuck.1.elapsed()) || stalled) {
                    HOLD.store(false, Ordering::Release);
                    tracing::warn!(
                        elapsed_s = elapsed.as_secs(), stalled, left = waiting(),
                        translations_pending = translations_pending(),
                        listed = LISTED_QUEUED.load(Ordering::Acquire),
                        "pipelines: menu input released at wait limit, preparation continues"
                    );
                } else if stalled {
                    tracing::warn!(left = waiting(), "pipelines: still waiting before menu input");
                    stuck.1 = Instant::now();
                }
            }
            let hold = holding_input();
            if !hold && (p.complete() || p.total < SHOWN_FROM) {
                if p.complete() {
                    batch_from += made;
                }
                if shown.take().is_some() {
                    eta = Estimate::default();
                    crate::overlay::hide_top();
                }
                continue;
            }
            let remaining = eta.remaining(began.elapsed(), p, COMPUTE_PENDING.load(Ordering::Relaxed));
            let display = (batch, remaining);
            if shown.as_ref() != Some(&display) {
                crate::overlay::show_at_top(progress_panel(batch, display.1.as_deref()));
                shown = Some(display);
            }
            // The driver's own compile of a pipeline, said every 10 s while
            // they are being made: the count, the total and the longest, by
            // kind, for the ones made with their blob and without one. This
            // is the number that says whether the queue or the driver is the
            // bottleneck (a driver that takes a second a pipeline needs a
            // different answer than a queue that cannot hand the work out).
            if last_counts.elapsed() >= Duration::from_secs(10) {
                last_counts = Instant::now();
                super::blobs::say("while the pipelines are being made");
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread for their progress, the title is not held at its menu");
        if !strict_start() {
            HOLD.store(false, Ordering::Release);
        }
    }
}

/// Each bar has its own real total. No bar until the list is available.
fn progress_panel(batch: Batch, eta: Option<&str>) -> crate::overlay::Panel {
    use crate::overlay::{Band, Panel, Row, Span, Tone};
    const COLUMNS: u16 = 64;
    let mut rows = Vec::new();
    for p in batch.rows() {
        let mut count = p.count();
        if p == batch.active && let Some(time) = eta {
            count.push_str(&format!("  ETA {time}"));
        }
        let count_w = jaxe_core::i18n::display_width(&count) as u16;
        rows.push(Row {
            band: Band::Plain,
            spans: vec![
                Span { column: 0, text: p.title().into(), tone: Tone::Text },
                Span { column: COLUMNS.saturating_sub(count_w), text: count, tone: Tone::Value },
            ],
        });
        if p.total > 0 {
            rows.push(Row {
                band: Band::Meter {
                    parts: vec![(p.fraction(), [120, 170, 255])],
                    mark: None,
                    thick: 4,
                },
                spans: Vec::new(),
            });
        }
    }
    Panel { columns: COLUMNS, rows }
}

/// Title pipelines created (with shaders): graphics and mesh, compute.
static CREATED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Waits for `p` while frame `frame` has budget left ([`WAIT_BUDGET`]).
///
/// The frame's budget is one for all threads together: a thread that
/// waits takes what is left of it and gives back what it did not use.
/// Counted only when a wait had ended, the budget was one per thread: each
/// of the title's five recording threads began its first wait of a frame
/// with nothing counted yet and waited the whole half second, 2.5 s of
/// waiting in every frame in which pipelines were being made (several runs:
/// "2504 ms waiting for pipelines" in each such frame).
fn run_with_frame_budget(
    p: &Pending,
    spent_lock: &Mutex<(u64, Duration)>,
    budget: Duration,
    frame: u64,
    f: impl FnOnce(Duration),
) {
    let left = {
        let mut spent = spent_lock.lock().unwrap_or_else(|e| e.into_inner());
        if spent.0 != frame {
            *spent = (frame, Duration::ZERO);
        }
        let left = budget.saturating_sub(spent.1);
        spent.1 += left;
        left
    };
    if left.is_zero() {
        return;
    }
    let started = Instant::now();
    f(left);
    let elapsed = started.elapsed();
    note_wait(p, elapsed);
    let waited = elapsed.min(left);
    {
        let mut spent = spent_lock.lock().unwrap_or_else(|e| e.into_inner());
        // A frame that began meanwhile has its own budget.
        if spent.0 == frame {
            spent.1 = spent.1.saturating_sub(left - waited);
        }
    }
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(
        crate::copystat::C::PipelineWaitUs,
        started.elapsed().as_micros() as u64,
    );
}

fn wait(p: &Pending, frame: u64) {
    let _zone = jaxe_tracy::zone!("pipeline: wait in the frame's budget");
    // The frame the budget belongs to, and what was waited of it (or is
    // taken by a thread waiting now).
    static SPENT: Mutex<(u64, Duration)> = Mutex::new((u64::MAX, Duration::ZERO));
    run_with_frame_budget(p, &SPENT, WAIT_BUDGET, frame, |left| {
        // (A graphics pipeline takes a driver well under the budget mostly;
        // one made here can take longer, and the frame's budget is spent then.)
        if !p.computes() && claim(p) {
            make_here(p);
        } else {
            until_made(p, left);
        }
    });
}

/// Waits up to `budget` per title frame (shared across all threads) for a
/// worker to finish `p`, never calling `make_here()` on the title thread.
fn wait_budgeted(p: &Pending, frame: u64, budget: Duration) {
    let _zone = jaxe_tracy::zone!("pipeline: budgeted worker wait");
    static SPENT: Mutex<(u64, Duration)> = Mutex::new((u64::MAX, Duration::ZERO));
    run_with_frame_budget(p, &SPENT, budget, frame, |left| {
        until_made(p, left);
    });
}

/// Where a pipeline stands with the makers.
const NOT_QUEUED: u8 = 0;
/// Listed, or created by the title, and asked for by nothing yet.
const QUEUED: u8 = 1;
/// A draw or dispatch asks for it now ([`ready`]): ahead of the queued.
const REQUESTED: u8 = 2;
const MAKING: u8 = 3;

struct Queue {
    /// The compute pipelines, in their own lane: they are made before the
    /// graphics ones, so the title's dispatches (the ray tracing's, the
    /// simulation's) are ready before the first frame that needs them.
    compute_queued: VecDeque<Arc<Pending>>,
    queued: VecDeque<Arc<Pending>>,
    /// Deferred (`!was_used`) compute pipelines warmed for the driver's cache
    /// and released: popped after used compute and graphics so `note_driver_load`
    /// samples only used compute pipelines and all resident PSOs finish first.
    compute_warm: VecDeque<Arc<Pending>>,
    requested: VecDeque<Arc<Pending>>,
    /// The shaders of the listed pipelines, to be translated ahead of the
    /// pipelines that use them ([`listed`], [`Queue::pop`]): the driver
    /// compiles a shader for the first time at the pipeline it first comes
    /// with, and a shader translated before that is the driver's already
    /// when the pipeline is made. On a cold cache (every shader new, after a
    /// change to the translation) this is the difference between a rebuild
    /// in minutes and one that crawls: with the shader translated at its
    /// pipeline, every pipeline pays for its shaders' first compile, and the
    /// set of shaders the driver is compiling at once (`compiling`) grows
    /// into the thousands, which the graphics lane's scan
    /// ([`Queue::pop_graphics`]) then walks for every pipeline it pops.
    pretranslate: VecDeque<Arc<Shader>>,
    /// Every shader a popped pipeline had ([`Pending::stage_keys`]): the
    /// first pipeline with one has the driver compile it.
    started: std::collections::HashSet<usize>,
    /// Of those, the ones the first pipeline is still being made with, and
    /// by which worker: until that worker pops again ([`Queue::done`]).
    compiling: Vec<(usize, usize)>,
    /// The keys of [`Queue::compiling`], for the graphics lane's lookup
    /// ([`Queue::pop_graphics`]): without it that lookup walks the whole
    /// list for every shader key of every candidate it scans, under the
    /// queue's lock, and with a cold cache's list in the thousands that is
    /// millions of comparisons per pipeline popped.
    compiling_keys: HashSet<usize>,
}

/// How far into the graphics lane [`Queue::pop`] looks for a pipeline whose
/// new shaders no other worker is compiling: a material's variants run to
/// more than 64 in the world's load (a model of the queue over its 22,882
/// pipelines left 441 such starts at 64, 4 at 256).
const GRAPHICS_SCAN: usize = 256;

impl Queue {
    fn new() -> Self {
        Self {
            compute_queued: VecDeque::new(),
            queued: VecDeque::new(),
            compute_warm: VecDeque::new(),
            requested: VecDeque::new(),
            pretranslate: VecDeque::new(),
            started: std::collections::HashSet::new(),
            compiling: Vec::new(),
            compiling_keys: HashSet::new(),
        }
    }

    /// Worker `worker` has finished what it popped last (or leaves).
    fn done(&mut self, worker: usize) {
        self.compiling.retain(|&(w, _)| w != worker);
        self.compiling_keys = self.compiling.iter().map(|&(_, key)| key).collect();
    }

    /// `p`'s shaders new to the driver are compiled by `worker` from now.
    fn starts(&mut self, worker: usize, p: &Pending) {
        for key in p.stage_keys() {
            if self.started.insert(key) {
                self.compiling.push((worker, key));
                self.compiling_keys.insert(key);
            }
        }
    }

    /// Queues a pipeline, or puts a queued one among those asked for.
    /// Returns whether it is new to the queue, or `None` if nothing changed.
    fn push(&mut self, p: &Arc<Pending>, priority: u8) -> Option<bool> {
        let prev = p.queue_state.load(Ordering::Relaxed);
        // The worker can finish and release the entry between queue()'s
        // fast check and taking the queue lock. A draw still needs its PSO.
        if prev >= priority || (priority == QUEUED && p.warmed.load(Ordering::Relaxed)) {
            return None;
        }
        p.queue_state.store(priority, Ordering::Relaxed);
        if priority == REQUESTED {
            self.requested.push_back(p.clone());
        } else if p.computes() {
            if p.lazy.load(Ordering::Relaxed) {
                self.compute_warm.push_back(p.clone());
            } else {
                self.compute_queued.push_back(p.clone());
            }
        } else {
            self.queued.push_back(p.clone());
        }
        Some(prev == NOT_QUEUED)
    }

    fn pop(&mut self, worker: usize) -> Option<Work> {
        self.done(worker);
        // A requested entry can have been claimed by a title thread ([`claim`]).
        let requested = std::iter::from_fn(|| self.requested.pop_front())
            .find(|p| p.queue_state.load(Ordering::Relaxed) == REQUESTED);
        // The requested lane returns alone: the compute lane is only reached
        // when nothing is requested (it must not be popped and dropped).
        if let Some(p) = requested {
            self.starts(worker, &p);
            p.queue_state.store(MAKING, Ordering::Relaxed);
            return Some(Work::Pipeline(p));
        }
        // The shaders of the listed pipelines are translated before the
        // pipelines that use them are made: the driver compiles a shader for
        // the first time at the pipeline it first comes with, and a shader
        // already translated is the driver's already by then. The lane comes
        // before the compute one: the compute pipelines are the ones the
        // title's dispatches wait for, and their shaders are the ones the
        // driver is slowest to compile.
        if let Some(shader) = self.pretranslate.pop_front() {
            return Some(Work::Shader(shader));
        }
        // The compute lane comes first among the queued: the title's
        // dispatches wait for their pipelines, and the graphics ones wait for
        // the frame.
        let compute = std::iter::from_fn(|| self.compute_queued.pop_front())
            .find(|p| p.queue_state.load(Ordering::Relaxed) == QUEUED);
        let p = compute
            .or_else(|| self.pop_graphics())
            .or_else(|| {
                std::iter::from_fn(|| self.compute_warm.pop_front())
                    .find(|p| p.queue_state.load(Ordering::Relaxed) == QUEUED)
            })?;
        self.starts(worker, &p);
        p.queue_state.store(MAKING, Ordering::Relaxed);
        Some(Work::Pipeline(p))
    }

    /// The first queued graphics pipeline none of whose shaders another worker
    /// is compiling for the first time, within [`GRAPHICS_SCAN`] of the front;
    /// else the front one. The host driver compiles each new shader at the
    /// pipeline it first comes with and reuses it whatever the partner or
    /// state, and the title creates a material's variants one after another:
    /// taken in order, workers started pipelines while one of their shaders was
    /// being compiled elsewhere, and the driver compiled it again (-14 %
    /// pipeline CPU on a cold world load). Only the order changes, never what
    /// is made.
    fn pop_graphics(&mut self) -> Option<Arc<Pending>> {
        // A queued entry can have been asked for since, and claimed.
        while self
            .queued
            .front()
            .is_some_and(|p| p.queue_state.load(Ordering::Relaxed) != QUEUED)
        {
            self.queued.pop_front();
        }
        let compiling = &self.compiling_keys;
        let at = if compiling.is_empty() {
            0
        } else {
            self.queued
                .iter()
                .take(GRAPHICS_SCAN)
                .position(|p| {
                    p.queue_state.load(Ordering::Relaxed) == QUEUED
                        && !p.stage_keys().any(|k| compiling.contains(&k))
                })
                .unwrap_or(0)
        };
        let p = self.queued.remove(at)?;
        Some(p)
    }
}

/// What a worker takes from the queue: a pipeline to make, or a shader to
/// translate ahead of the pipelines that use it ([`Queue::pretranslate`]).
enum Work {
    Pipeline(Arc<Pending>),
    Shader(Arc<Shader>),
}

static QUEUE: std::sync::OnceLock<Mutex<Queue>> = std::sync::OnceLock::new();

/// The queue of the pipelines to make, and the shaders the driver is already
/// compiling.
fn the_queue() -> &'static Mutex<Queue> {
    QUEUE.get_or_init(|| Mutex::new(Queue::new()))
}
static AVAILABLE: Condvar = Condvar::new();

/// Queues `p`, or puts it ahead of the queued for a draw that asks. Queue
/// changes and worker claims happen under the same lock.
fn start(p: &Arc<Pending>, priority: u8) {
    // An ask looks under the lock ([`Queue::push`]): a worker may be about
    // to release the pipeline it is making ([`Pending::make`]).
    if priority != REQUESTED && p.queue_state.load(Ordering::Relaxed) >= priority {
        return;
    }
    if !workers() {
        // Thread creation failed. Serialize with release just as Queue::push
        // does, then drop the lock before making the pipeline inline.
        {
            let _queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
            if p.queue_state.load(Ordering::Relaxed) != NOT_QUEUED
                || (priority == QUEUED && p.warmed.load(Ordering::Relaxed))
            {
                return;
            }
            p.queue_state.store(MAKING, Ordering::Relaxed);
            count_new(p);
        }
        p.make(Some(p));
        finished(p);
        return;
    }
    let mut queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(new) = queue.push(p, priority) {
        if new {
            count_new(p);
        }
        AVAILABLE.notify_one();
    }
}

static DEMAND: AtomicU64 = AtomicU64::new(0);
struct Demand;
impl Demand {
    fn begin() -> Self {
        DEMAND.fetch_add(1, Ordering::Relaxed);
        Self
    }
}
impl Drop for Demand {
    fn drop(&mut self) {
        if DEMAND.fetch_sub(1, Ordering::Relaxed) == 1 {
            AVAILABLE.notify_all();
        }
    }
}

fn reserve_worker(workers: usize, worker: usize, demand: u64) -> bool {
    workers >= 4 && demand != 0 && worker >= workers - workers.div_ceil(4)
}

// Six logical processors normally get only three compilers. Keep at least
// one available, even on smaller pools. Requested work bypasses this gate.
fn reserve_for_read(workers: usize, worker: usize) -> bool {
    workers >= 2 && worker == workers - 1 && crate::work::serving_late_read()
}

#[test]
fn overlapping_late_reads_reserve_only_one_background_worker() {
    let a = crate::work::late_read();
    let b = crate::work::late_read();
    drop(a);
    assert!(!reserve_for_read(1, 0));
    for n in [2, 3, 4, 6, 24] {
        assert_eq!((0..n).filter(|&i| reserve_for_read(n, i)).count(), 1);
    }
    drop(b);
    assert!(!reserve_for_read(3, 2));
}

fn next(worker: usize) -> Work {
    let mut queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
    loop {
        // Leave capacity for the next draw to request work. Never defer a
        // requested job or park the last worker. Bound a missed wake to 1 ms.
        let workers = WORKERS.load(Ordering::Relaxed) as usize;
        let storage = reserve_for_read(workers, worker);
        if queue.requested.is_empty()
            && (reserve_worker(workers, worker, DEMAND.load(Ordering::Relaxed)) || storage)
            && (!queue.queued.is_empty()
                || !queue.compute_queued.is_empty()
                || !queue.compute_warm.is_empty()
                || !queue.pretranslate.is_empty())
        {
            if storage {
                crate::work::COMPILE_RESERVES.fetch_add(1, Ordering::Relaxed);
            }
            queue.done(worker);
            crate::work::RESERVED.fetch_add(1, Ordering::Relaxed);
            queue = AVAILABLE
                .wait_timeout(queue, std::time::Duration::from_millis(1))
                .unwrap_or_else(|e| e.into_inner())
                .0;
            continue;
        }
        if let Some(work) = queue.pop(worker) {
            return work;
        }
        queue = AVAILABLE.wait(queue).unwrap_or_else(|e| e.into_inner());
    }
}

/// How many workers make pipelines: three quarters of the logical
/// processors, 2 to 24. A worker is busy for the whole of a compile (the
/// driver's compiler runs on the calling thread), and the whole set is
/// made while the title stands at its menu ([`holding_input`]), where it
/// has little to do itself. On a 32-thread PC (16 cores) the
/// driver's compiles run side by side, at a cost each: the 176 compute
/// pipelines over 0.2 s that one run made one or two at a time took 344 s
/// there, 427 s with eight in flight (1.24 times as long each)
/// and 710 s with 24 (an offline warm of that time on an empty cache, our
/// translation on the same threads, 2.06 times): 8 / 1.24 = 6.5 and
/// 24 / 2.06 = 11.7 compiles' worth at once. Offline, 32 threads made the
/// 83,579 listed pipelines anew in 253 s.
fn worker_count(logical: usize) -> usize {
    let default_workers = if logical <= 12 {
        (logical / 2).clamp(2, 6)
    } else {
        (logical * 3 / 4).clamp(2, 24)
    };
    let env_val = std::env::var("JAXE_PRELOAD_THREADS")
        .or_else(|_| std::env::var("JAXE_PRELOAD_CPU"))
        .ok();
    let asked = env_val.as_deref().map(|s| s.trim().to_ascii_lowercase());
    let mut workers = match asked.as_deref() {
        Some("low") => (logical / 4).max(1),
        Some("medium" | "med") => (logical / 2).max(2),
        Some("high") => (logical * 3 / 4).clamp(2, 24),
        Some("max" | "full") => logical.clamp(2, 32),
        Some(n) => n
            .parse::<usize>()
            .ok()
            .map(|v| v.clamp(1, 32))
            .unwrap_or(default_workers),
        None => default_workers,
    };
    // Retain the original Radeon Auto limit. The driver gate also covers
    // explicit worker counts and the Max preset.
    if asked.is_none() && amd_driver() {
        workers = workers.min(super::compile::AMD_CALLS);
    }
    workers
}

/// Whether the host GPU is an AMD card (read-only use of the existing host detector).
pub(super) fn amd_host() -> bool {
    static AMD: OnceLock<bool> = OnceLock::new();
    *AMD.get_or_init(|| crate::host::host().is_some_and(|h| h.is_amd()))
}

/// AMD's own Windows driver compiles here, so its limit on calls at once holds. RADV's compiler has none.
pub(super) fn amd_driver() -> bool {
    amd_host() && !jaxe_shader::emit::on_vkd3d()
}

/// Sets the calling worker's own priority: `normal` for normal, below normal
/// otherwise. SAFETY: a plain call on our own thread's pseudo handle.
fn set_own_priority(normal: bool) -> bool {
    unsafe {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        let priority = if normal {
            crate::perf_flags::wait_boost_level()
        } else {
            THREAD_PRIORITY_BELOW_NORMAL
        };
        SetThreadPriority(GetCurrentThread(), priority).is_ok()
    }
}

/// Raises this worker to normal priority when the title is waiting for the
/// pipeline it makes: a below-normal worker is otherwise preempted by the
/// title's own threads while the title's render thread waits for it (the
/// priority inversion the reference names). Whether it did raise.
///
/// The waiter's mark: a draw or dispatch asked for the pipeline before this
/// worker took it ([`Pending::asked`]). Only then is the title waiting.
fn raise_for_waiter(p: &Pending) -> bool {
    if p.asked.load(Ordering::Relaxed) == u64::MAX {
        return false;
    }
    set_own_priority(true)
}

/// Starts the workers ([`worker_count`]) on first use.
fn workers() -> bool {
    static RUNNING: OnceLock<bool> = OnceLock::new();
    *RUNNING.get_or_init(|| {
        let mut running = false;
        let logical = crate::work::visible_processors().unwrap_or(4);
        let workers = worker_count(logical);
        let offline = PREWARMING
            .load(Ordering::Relaxed)
            .then(|| super::offline::pool(workers));
        for i in 0..workers {
            let worker = i;
            let record = offline.map(|pool| &pool[i]);
            let spawned = std::thread::Builder::new()
                .name(format!("jaxe-pipelines-{i}"))
                .spawn(move || {
                    // Below the title's own threads (loading, recording), but
                    // only one notch down: at the lowest priority a worker is
                    // preempted by every thread of the running title, and the
                    // title's render thread then waits for a pipeline it is
                    // making (the priority inversion the reference names). The
                    // worker is raised to normal while the title waits for the
                    // pipeline it makes ([`raise_for_waiter`]).
                    // SAFETY: a plain call on our own thread.
                    unsafe {
                        use windows::Win32::System::Threading::*;
                        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                    }
                    let mut phase = crate::frame_lab::Worker::new(worker);
                    loop {
                        phase.set(0);
                        let asked = Instant::now();
                        let work = next(worker);
                        phase.set(if matches!(&work, Work::Shader(_)) {
                            1
                        } else {
                            2
                        });
                        if let Some(record) = record {
                            let key = match &work {
                                Work::Shader(shader) => &shader.hash,
                                Work::Pipeline(p) => p.key(),
                            };
                            record.lock().unwrap_or_else(|e| e.into_inner()).start(key);
                        }
                        match work {
                            // A shader of the listed pipelines, translated ahead
                            // of the pipelines that use it ([`Queue::pretranslate`]):
                            // the driver's own compile of it then happens at a
                            // pipeline that already has the code.
                            Work::Shader(shader) => {
                                let _ = shader.translated();
                                TRANSLATED.fetch_add(1, Ordering::Relaxed);
                                let ns =
                                    |d: Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
                                let took = asked.elapsed();
                                WORKER_NS[0].fetch_add(ns(took), Ordering::Relaxed);
                            }
                            Work::Pipeline(p) => {
                                // A draw asked for it before this worker took it:
                                // the title is waiting for it, so this worker
                                // runs at normal priority until it is made
                                // ([`raise_for_waiter`]).
                                let active = super::inherit::enter(&p, true);
                                let raised = active.is_none() && raise_for_waiter(&p);
                                let began = Instant::now();
                                BUSY.fetch_add(1, Ordering::Relaxed);
                                p.make(Some(&p));
                                drop(active);
                                BUSY.fetch_sub(1, Ordering::Relaxed);
                                if raised {
                                    set_own_priority(false);
                                }
                                let ns =
                                    |d: Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
                                WORKER_NS[0].fetch_add(ns(began - asked), Ordering::Relaxed);
                                WORKER_NS[1].fetch_add(ns(began.elapsed()), Ordering::Relaxed);
                                finished(&p);
                            }
                        }
                        if let Some(record) = record {
                            record.lock().unwrap_or_else(|e| e.into_inner()).finish();
                        }
                    }
                });
            match spawned {
                Err(e) => tracing::warn!(error = %e, "host pipeline workers: one not started"),
                Ok(handle) => {
                    if let Some(record) = record {
                        record.lock().unwrap_or_else(|e| e.into_inner()).handle = Some(handle);
                    }
                    WORKERS.fetch_add(1, Ordering::Relaxed);
                    running = true;
                }
            }
        }
        let started = WORKERS.load(Ordering::Relaxed);
        tracing::info!(
            workers = started, requested = workers, logical, amd = amd_host(),
            "host pipeline workers: started"
        );
        running
    })
}

/// The workers' time since the start, in ns: waiting for a pipeline to
/// make, and making them (of which the translations' and the host's are
/// `TRANSLATION_NS` and the blobs' counts). Read by [`say_drained`].
static WORKER_NS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The most pipelines waiting at once since the workers last ran out.
static PEAK: AtomicU64 = AtomicU64::new(0);

/// The workers ran out of work: the "host pipelines: all made" line, after
/// a batch of 10 or more.
fn say_drained() {
    use super::blobs::{LOADED, MADE};
    if PEAK.swap(0, Ordering::Relaxed) >= 10 {
        tracing::debug!(
            made = MADE.load(Ordering::Relaxed),
            loaded = LOADED.load(Ordering::Relaxed),
            made_by_title_threads = MADE_HERE.load(Ordering::Relaxed),
            kept_for_draws = KEPT_FOR_DRAWS.load(Ordering::Relaxed),
            kept_hot = KEPT_HOT.load(Ordering::Relaxed),
            made_for_driver = MADE_FOR_DRIVER.load(Ordering::Relaxed),
            kept_compute = KEPT_COMPUTE.load(Ordering::Relaxed),
            released_unasked = RELEASED.load(Ordering::Relaxed),
            not_made_blob_on_disk = super::blobs::PASSED_OVER.load(Ordering::Relaxed),
            lasting_waits_kept = KEPT[0].load(Ordering::Relaxed),
            lasting_waits_lost = KEPT[1].load(Ordering::Relaxed),
            lasting_wait_ms = KEPT_MS.load(Ordering::Relaxed),
            created_graphics = CREATED[0].load(Ordering::Relaxed),
            created_compute = CREATED[1].load(Ordering::Relaxed),
            short_wait_episodes = SHORT[0].load(Ordering::Relaxed),
            short_wait_episode_ms = SHORT[1].load(Ordering::Relaxed),
            watchdog_feeds = FEEDS.load(Ordering::Relaxed),
            resident_gb = format_args!("{:.1}", crate::host::private_resident() as f64 / 1e9),
            workers_waiting_s = WORKER_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            workers_making_s = WORKER_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            translating_s = super::TRANSLATION_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            waiting_for_translations_s =
                super::TRANSLATION_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            "host pipelines: all made"
        );
    }
}

/// Breakable-glass alpha prepass pixel shader that crashes AMD's `amdxc64`
/// shader compiler on RX 9060 XT / 9070 XT (RDNA 3/4). Skipped automatically
/// on AMD GPUs unless `JAXE_AMD_GLASS_PREPASS=1`.
const AMD_GLASS_PREPASS: &str = "cad3ecfdcdcf2a7d";

// Adapted from ZonX 539c2dc via clancy-larp 751ec93 (GPL-3.0-or-later).
/// The alpha prepass pixel program of car lamp lenses (PS_AlphaPrepass, `3f1c61d954b46f31`): on
/// AMD cards its pipelines are left out by default ([`lens_prepass_left_out`]), which takes away
/// the "TV static" sparkle on head and tail lamp lenses there (the lens itself is drawn by other
/// programs and stays). Provisional, until the program's translation is fixed on AMD.
const AMD_LENS_PREPASS: &str = "3f1c61d954b46f31";

/// Whether the lamp lens prepass is left out, `asked` being `JAXE_AMD_SKIP_LENS_PREPASS`
/// (`0`/`off`/`false`/`no` keep it): on AMD cards only.
fn lens_prepass_left_out(is_amd: bool, asked: Option<&str>) -> bool {
    let kept = asked.map(str::trim).is_some_and(|v| {
        v == "0"
            || v.eq_ignore_ascii_case("off")
            || v.eq_ignore_ascii_case("false")
            || v.eq_ignore_ascii_case("no")
    });
    is_amd && !kept
}

#[test]
fn the_lens_prepass_is_left_out_on_amd_only_unless_kept() {
    assert!(lens_prepass_left_out(true, None));
    assert!(lens_prepass_left_out(true, Some("1")));
    assert!(lens_prepass_left_out(true, Some("")));
    assert!(!lens_prepass_left_out(true, Some("0")));
    assert!(!lens_prepass_left_out(true, Some(" off ")));
    assert!(!lens_prepass_left_out(false, None));
    assert!(!lens_prepass_left_out(false, Some("1")));
}

#[test]
fn the_amd_lamp_hash_is_distinct_from_the_glass_prepass() {
    assert!(is_lens_prepass("3F1C61D954B46F31"));
    assert!(!is_lens_prepass(AMD_GLASS_PREPASS));
}

fn is_lens_prepass(hash: &str) -> bool {
    hash.eq_ignore_ascii_case(AMD_LENS_PREPASS)
}

fn amd_lens_left_out(shaders: &[Arc<Shader>]) -> bool {
    static OUT: OnceLock<bool> = OnceLock::new();
    let out = *OUT.get_or_init(|| {
        let is_amd = crate::host::host().is_some_and(|h| h.is_amd());
        let asked = std::env::var("JAXE_AMD_SKIP_LENS_PREPASS").ok();
        let out = lens_prepass_left_out(is_amd, asked.as_deref());
        if is_amd {
            tracing::info!(
                left_out = out,
                "pipelines: the lamp lens prepass on this AMD card (JAXE_AMD_SKIP_LENS_PREPASS)"
            );
        }
        out
    });
    out && shaders.iter().any(|s| is_lens_prepass(&s.hash))
}

/// Shader hashes whose pipelines are skipped via `JAXE_LEAVE_OUT=<hash>[,...]`.
fn leave_out() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| {
        std::env::var("JAXE_LEAVE_OUT")
            .unwrap_or_default()
            .split(',')
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .collect()
    })
}

fn amd_glass_left_out(shaders: &[Arc<Shader>]) -> bool {
    static KEEP: OnceLock<bool> = OnceLock::new();
    if *KEEP.get_or_init(|| std::env::var_os("JAXE_AMD_GLASS_PREPASS").is_some_and(|v| v == "1")) {
        return false;
    }
    static IS_AMD: OnceLock<bool> = OnceLock::new();
    let is_amd = *IS_AMD.get_or_init(|| crate::host::host().is_some_and(|h| h.is_amd()));
    is_amd
        && shaders
            .iter()
            .any(|s| s.hash.eq_ignore_ascii_case(AMD_GLASS_PREPASS))
}

/// Mesh program at whose `DispatchMesh` AMD's RX 9000 driver loses the device (page fault, 0x887A0006): GPU crash
/// records with breadcrumbs from RX 9000 cards stopped at it or at [`AMD_MESH_ASKED`] (the gun shop, a party's zoom).
/// Left out by default on an RX 9000 card ([`amd_leave_out`]). (Ported from a GPL-3.0 fork of this layer.)
const AMD_MESH_RX9000: &str = "06a8af4c912176a2";

/// The other mesh program such records stopped at (also the hospital scene's crash, -2005270523 = 0x887A0005):
/// left out on any AMD card by default here, as players' fix for that scene named it.
const AMD_MESH_ASKED: &str = "4cc64e0e379e2541";

/// The draw a player's card hung at in a story mission's dive (two players' crash logs stopped at it); with it
/// left out the dive played to its end.
const AMD_DIVE: &str = "d36148c34da53e8c";

/// Whether an AMD card's PCI device id is an RX 9000 card (RDNA 4: Navi 48 0x7550, Navi 44 0x7590).
fn amd_rx9000(device_id: u32) -> bool {
    device_id & 0xff00 == 0x7500
}

/// The programs `JAXE_AMD_LEAVE_OUT` leaves out on an AMD card: unset or `default`, [`AMD_MESH_ASKED`] on every AMD
/// card and [`AMD_MESH_RX9000`] and [`AMD_DIVE`] too; `off` (or `0`, `none`), none; else a list of `default` and
/// 16-digit hashes. A list without `default` replaces it.
fn amd_leave_out_list(value: Option<&str>, _rx9000: bool) -> Vec<String> {
    let value = value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("default");
    if matches!(value.to_ascii_lowercase().as_str(), "off" | "0" | "none") {
        return Vec::new();
    }
    let mut list: Vec<String> = Vec::new();
    for token in value.split(',').map(|t| t.trim().to_ascii_lowercase()) {
        let adds: Vec<String> = match token.as_str() {
            // Players' crash logs: of the device removals that name the command the card stopped at, 7 of 10 stopped
            // at one of these two, on RX 7600 XT, RX 9070 and RX 9070 XT cards alike: both left out on every AMD card.
            "default" => vec![
                AMD_MESH_RX9000.to_owned(),
                AMD_MESH_ASKED.to_owned(),
                AMD_DIVE.to_owned(),
            ],
            h if h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()) => vec![token.clone()],
            _ => continue,
        };
        for add in adds {
            if !list.contains(&add) {
                list.push(add);
            }
        }
    }
    list
}

/// [`amd_leave_out_list`] for this host: none on a card that is not AMD's.
fn amd_leave_out() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| match crate::host::host().and_then(|h| h.adapter_ids()) {
        Some((0x1002, device)) => {
            let list = amd_leave_out_list(std::env::var("JAXE_AMD_LEAVE_OUT").ok().as_deref(), amd_rx9000(device));
            if !list.is_empty() {
                tracing::info!(programs = ?list, "pipelines: AMD driver crash workarounds: these mesh programs are left out (JAXE_AMD_LEAVE_OUT=off draws them)");
            }
            list
        }
        _ => Vec::new(),
    })
}

const AMD_OMISSION: &str = "AMD driver crash workaround (JAXE_AMD_LEAVE_OUT=off draws it)";

fn left_out(shaders: &[Arc<Shader>]) -> Option<&'static str> {
    if !leave_out().is_empty() && shaders.iter().any(|s| leave_out().contains(&s.hash)) {
        return Some("named in JAXE_LEAVE_OUT");
    }
    if shaders.iter().any(|s| {
        amd_leave_out()
            .iter()
            .any(|h| s.hash.eq_ignore_ascii_case(h))
    }) {
        return Some(AMD_OMISSION);
    }
    let hashes = shaders.iter().map(|s| s.hash.as_str());
    let skip = if shaders.iter().any(|s| s.opposite_focus) {
        crate::nodof::composite_variant(hashes, true)
    } else {
        crate::nodof::composite_left_out(hashes)
    };
    if let Some(why) = skip {
        return Some(why);
    }
    if amd_lens_left_out(shaders) {
        return Some("AMD lamp lens prepass (JAXE_AMD_SKIP_LENS_PREPASS=0 keeps it)");
    }
    if amd_glass_left_out(shaders) {
        return Some(
            "AMD amdxc64 breakable-glass prepass crash workaround (JAXE_AMD_GLASS_PREPASS=1 keeps it)",
        );
    }
    None
}

// RET-B: memory-only non-mesh alternative for AMD weapon reticles (credit: Guru#3934).
// Pending::made stays Some(None). Never dispatch the native MS.
struct RetBMember {
    pending: Arc<Pending>,
    bundle: Arc<RetBHost>,
}
const RET_B_COUNT: usize = RET_B_PROFILES.len();
static RET_B_MEMBERS: [OnceLock<RetBMember>; RET_B_COUNT] =
    [const { OnceLock::new() }; RET_B_COUNT];
static RET_B_CLAIM: [AtomicBool; RET_B_COUNT] = [const { AtomicBool::new(false) }; RET_B_COUNT];
static RET_B_BUILT: AtomicUsize = AtomicUsize::new(0);
static RET_B_EPOCH: [OnceLock<u64>; RET_B_COUNT] = [const { OnceLock::new() }; RET_B_COUNT];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RetBMode {
    Off,
    Standard,
    Extended,
}

fn ret_b_mode(switch: Option<&str>, amd: Option<&std::ffi::OsStr>) -> RetBMode {
    if amd.is_some_and(|v| {
        !v.to_str()
            .is_some_and(|s| s.trim().is_empty() || s.trim().eq_ignore_ascii_case("default"))
    }) {
        return RetBMode::Off;
    }
    match switch
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "0" | "off" | "false" | "no" => RetBMode::Off,
        // The launcher's previous Fixes button persisted "1" for the default.
        "" | "auto" | "1" | "on" | "true" | "yes" | "extended" => RetBMode::Extended,
        // "standard" and unrecognized values retain the original RX 9000 pair.
        _ => RetBMode::Standard,
    }
}

fn ret_b_older_rx(name: &str) -> bool {
    name.to_ascii_uppercase()
        .split_once("RX")
        .is_some_and(|(_, model)| {
            let digits = model
                .trim_start()
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .unwrap_or("");
            digits.len() == 4 && digits.starts_with(['6', '7'])
        })
}

fn ret_b_profile(key: &str) -> Option<usize> {
    RET_B_PROFILES.iter().position(|entry| entry.key == key)
}

fn ret_b_supported(
    mode: RetBMode,
    ids: Option<(u32, u32)>,
    name: &str,
    wine: bool,
    wave32: bool,
    rdna1: bool,
) -> RetBMode {
    let Some((0x1002, device)) = ids else {
        return RetBMode::Off;
    };
    if wine || wave32 {
        return RetBMode::Off;
    }
    if amd_rx9000(device) || (mode == RetBMode::Extended && (rdna1 || ret_b_older_rx(name))) {
        mode
    } else {
        RetBMode::Off
    }
}

// Each color variant needs the mask for its own mesh. A missing or refused
// variant must never disable a working pair or borrow another mesh's mask.
fn ret_b_paired(index: usize, built: usize) -> bool {
    let profile = RET_B_PROFILES[index];
    built & (1 << index) != 0
        && RET_B_PROFILES.iter().enumerate().any(|(i, other)| {
            built & (1 << i) != 0 && other.mesh == profile.mesh && other.plane != profile.plane
        })
}

// Decide once, after device creation. The queue and the worker must agree even
// when the launcher's preferred adapter differs from the one D3D12 selected.
fn ret_b_selected(key: &str) -> Option<usize> {
    static MODE: OnceLock<RetBMode> = OnceLock::new();
    let index = ret_b_profile(key)?;
    let mode = *MODE.get_or_init(|| {
        let Some(host) = crate::host::host() else {
            return RetBMode::Off;
        };
        let switch = std::env::var_os("JAXE_ASTRA_RETICLE_RELAY")
            .or_else(|| std::env::var_os("LARP_ASTRA_RETICLE_RELAY"));
        let requested = ret_b_mode(
            switch.as_deref().and_then(|v| v.to_str()),
            std::env::var_os("JAXE_AMD_LEAVE_OUT").as_deref(),
        );
        let mode = ret_b_supported(
            requested,
            host.adapter_ids(),
            &host.adapter_name(),
            // Windows RADV also uses vkd3d. Its native mesh omission
            // still needs a replacement, just as on the Windows driver.
            crate::host::on_wine(),
            jaxe_shader::emit::host_uses_wave32(),
            jaxe_shader::emit::rdna1(),
        );
        tracing::info!(?requested, ?mode, "RET-B: reticle relay selection");
        mode
    });
    match mode {
        RetBMode::Off => None,
        RetBMode::Standard if RET_B_PROFILES[index].extended_only => None,
        _ => Some(index),
    }
}

fn ret_b_worker(p: &Arc<Pending>, reason: &str) {
    let Some(index) = ret_b_selected(&p.key) else {
        return;
    };
    if let Err(why) = ret_b_compile(p, reason, index) {
        tracing::warn!(
            pipeline = %p.key,
            why,
            "RET-B: no alternate on this worker; native exclusion retained"
        );
    }
}

fn ret_b_compile(p: &Arc<Pending>, reason: &str, index: usize) -> Result<(), &'static str> {
    if PREWARMING.load(Ordering::Relaxed) {
        return Err("not an active gameplay worker");
    }
    if !matches!(p.made.get(), Some(None))
        || p.base.is_some()
        || p.shaders.len() != 2
        || reason != AMD_OMISSION
        || super::skipped_shader(&p.shaders).is_some()
        || amd_glass_left_out(&p.shaders)
        || p.shaders.iter().any(|s| leave_out().contains(&s.hash))
        || amd_leave_out() != amd_leave_out_list(None, true).as_slice()
    {
        return Err("not a sole default AMD omission");
    }
    let g = p
        .graphics
        .as_deref()
        .ok_or("missing original graphics state")?;
    let profile = RET_B_PROFILES[index];
    if key_of(
        p.shaders.iter().map(|s| (s.stage, s.hash.as_str())),
        Some(g),
    ) != profile.key
    {
        return Err("complete graphics identity mismatch");
    }
    if RET_B_CLAIM[index].swap(true, Ordering::AcqRel) {
        return Err("duplicate compile");
    }
    let bundle = RetBHost::new(profile, &p.shaders, g).ok_or("alternate construction refused")?;
    let member = RetBMember {
        pending: Arc::clone(p),
        bundle: Arc::new(bundle),
    };
    RET_B_MEMBERS[index]
        .set(member)
        .map_err(|_| "duplicate bundle")?;
    tracing::info!(
        pipeline = %p.key,
        "RET-B: non-mesh reticle bundle built; native exclusion retained"
    );
    // The last worker to publish either half sees both, even for simultaneous builds.
    let bit = 1 << index;
    let built = RET_B_BUILT.fetch_or(bit, Ordering::AcqRel) | bit;
    let frame = crate::frame::current();
    for (i, epoch) in RET_B_EPOCH.iter().enumerate() {
        if ret_b_paired(i, built) && epoch.set(frame).is_ok() {
            tracing::info!(
                pipeline = RET_B_PROFILES[i].key,
                "RET-B: paired reticle alternative ready from the next frame"
            );
        }
    }
    Ok(())
}

/// Nonblocking lookup for a ready RET-B replacement bundle.
pub(super) fn ret_b_ready(p: &Arc<Pending>) -> Option<Arc<RetBHost>> {
    ret_b_ready_at(p, crate::frame::current())
}

fn ret_b_ready_at(p: &Arc<Pending>, frame: u64) -> Option<Arc<RetBHost>> {
    if RET_B_BUILT.load(Ordering::Acquire) == 0 || !matches!(p.made.get(), Some(None)) {
        return None;
    }
    let index = ret_b_profile(&p.key)?;
    if frame <= *RET_B_EPOCH[index].get()? {
        return None;
    }
    let member = RET_B_MEMBERS[index].get()?;
    Arc::ptr_eq(&member.pending, p).then(|| Arc::clone(&member.bundle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reticle_profiles_cover_both_meshes_and_target_formats() {
        // Per mesh: RGB9E5, RGB9E5 promoted to RGBA16F, native RGBA16F, and motion mask.
        for key in [
            "72e1239a2ae1e2d154d70f61968d01a4",
            "20f163b9fc38382c4015a4c5f22b5025",
            "8e5dc4166b846b52e71d4e65a9d9a961",
            "ece0eb43e4bfacb0961ac6859b9b097b",
            "5e19529dd08d65a7b543421bb4b568db",
            "8debd6164c2bbb3bead20162a2313f7b",
            "b12c79c7634cfa6259e9ba70223d0ffd",
            "7ad1a59960fa927e0181214eeaa83d20",
        ] {
            assert!(
                ret_b_profile(key).is_some(),
                "missing reticle pipeline {key}"
            );
        }
    }

    #[test]
    fn textured_and_unskinned_draws_have_no_reticle_profile() {
        for key in [
            "1809a483199bb8015c220f68d5faa8d4", // 06a8 + d361
            "9db879e98b2f97ab76dfacbea9d55edd", // 4cc6 + 35df
            "a29dc763d4fa5643db5f50b4c99f6277", // unskinned red dot
        ] {
            assert!(ret_b_profile(key).is_none());
        }
    }

    #[test]
    fn reticle_pairing_requires_the_same_mesh_and_both_planes() {
        let bit = |key| 1usize << ret_b_profile(key).unwrap();
        let color = bit("20f163b9fc38382c4015a4c5f22b5025");
        let mask = bit("ece0eb43e4bfacb0961ac6859b9b097b");
        let other_color = bit("8debd6164c2bbb3bead20162a2313f7b");
        let other_mask = bit("7ad1a59960fa927e0181214eeaa83d20");
        let ready = |built| {
            (0..RET_B_COUNT)
                .filter(|&i| ret_b_paired(i, built))
                .fold(0usize, |bits, i| bits | (1 << i))
        };
        assert_eq!(ready(color | other_mask), 0);
        assert_eq!(ready(mask | other_color), 0);
        assert_eq!(ready(color | mask | other_color), color | mask);
        assert_eq!(
            ready(other_color | other_mask | mask),
            other_color | other_mask
        );
        assert_eq!(
            ready(color | mask | other_color | other_mask),
            color | mask | other_color | other_mask
        );
        for i in 0..RET_B_COUNT {
            assert!(!ret_b_paired(i, 1 << i));
            assert!(ret_b_paired(i, usize::MAX));
        }
    }

    #[test]
    fn reticle_defaults_to_both_meshes_and_respects_overrides() {
        use RetBMode::*;
        for switch in [None, Some(""), Some(" Auto "), Some("1"), Some("extended")] {
            assert_eq!(ret_b_mode(switch, None), Extended);
        }
        assert_eq!(ret_b_mode(Some("standard"), None), Standard);
        assert_eq!(ret_b_mode(Some("unknown"), None), Standard);
        assert_eq!(
            ret_b_mode(Some(" Extended "), Some("default".as_ref())),
            Extended
        );
        for off in ["0", "OFF", "false", "no"] {
            assert_eq!(ret_b_mode(Some(off), None), Off);
        }
        for custom in [
            "off",
            "default,06a8af4c912176a2",
            "06a8af4c912176a2,d36148c34da53e8c",
        ] {
            for switch in [None, Some("1"), Some("extended")] {
                assert_eq!(ret_b_mode(switch, Some(custom.as_ref())), Off);
            }
        }
        let standard: Vec<_> = RET_B_PROFILES
            .iter()
            .filter(|p| !p.extended_only)
            .map(|p| p.key)
            .collect();
        assert_eq!(
            standard,
            [
                "72e1239a2ae1e2d154d70f61968d01a4",
                "ece0eb43e4bfacb0961ac6859b9b097b"
            ]
        );
    }

    #[test]
    fn reticle_auto_uses_the_selected_windows_radeon_with_wave64() {
        use RetBMode::*;
        let auto = ret_b_mode(None, None);
        for (device, name) in [
            (0x73bf, "AMD Radeon RX 6800 XT"),
            (0x73f0, "Radeon RX7600M XT"),
            (0x744c, "AMD Radeon RX 7900 XTX"),
            (0x7550, "AMD Radeon RX 9070 XT"),
            (0x7590, "AMD Radeon RX 9060 XT"),
        ] {
            let ids = Some((0x1002, device));
            assert_eq!(ret_b_supported(auto, ids, name, false, false, false), Extended);
            assert_eq!(ret_b_supported(auto, ids, name, true, false, false), Off);
            assert_eq!(ret_b_supported(auto, ids, name, false, true, false), Off);
            assert_eq!(ret_b_supported(Off, ids, name, false, false, false), Off);
            let legacy = if device >= 0x7500 { Standard } else { Off };
            assert_eq!(ret_b_supported(Standard, ids, name, false, false, false), legacy);
        }
        for (ids, name) in [
            (None, "RX 7900 XT"),
            (Some((0x10de, 0x7550)), "RX 6800 XT"),
            (Some((0x1002, 0x731f)), "AMD Radeon RX 5700 XT"),
            (Some((0x1002, 0x1681)), "AMD Radeon 680M"),
            (Some((0x1002, 0)), "RX 70000"),
        ] {
            assert_eq!(ret_b_supported(auto, ids, name, false, false, false), Off);
        }
    }

    #[test]
    fn rx5000_reticle_needs_the_selected_compatibility_path_and_wave64() {
        use RetBMode::*;
        let ids = Some((0x1002, 0x731f));
        let check = |mode, wine, wave32, active| {
            ret_b_supported(mode, ids, "Radeon RX 5700 XT", wine, wave32, active)
        };
        assert_eq!(check(Extended, false, false, true), Extended);
        assert_eq!(check(Extended, false, false, false), Off);
        assert_eq!(check(Extended, false, true, true), Off);
        assert_eq!(check(Extended, true, false, true), Off);
        assert_eq!(check(Off, false, false, true), Off);
        assert_eq!(check(Standard, false, false, true), Off);
    }

    // Run alone. Uses two copied created-*.bin files and never dispatches a mesh.
    // Repeat with JAXE_MESH_COUNTS=exact and JAXE_HEAP_FIRST_LANE=1 (RX 6000 Auto).
    #[test]
    #[ignore = "requires an isolated AMD D3D12 host and copied lists in JAXE_TEST_RETICLE_CACHE"]
    fn reticle_device_accepts_paired_alternatives_and_keeps_native_draws_excluded() {
        check_reticle_device(false);
    }

    #[test]
    #[ignore = "isolated AMD host and copied lists in JAXE_TEST_RETICLE_CACHE"]
    fn rx5000_reticle_builds_all_alternatives_with_mesh_emulation() {
        check_reticle_device(true);
    }

    #[test]
    #[ignore = "isolated Windows RADV Wave64 host with copied lists in JAXE_TEST_RETICLE_CACHE"]
    fn windows_radv_auto_builds_reticle_pairs_without_dispatching_native_meshes() {
        assert!(std::env::var_os("JAXE_ASTRA_RETICLE_RELAY").is_none());
        assert!(std::env::var_os("LARP_ASTRA_RETICLE_RELAY").is_none());
        check_reticle_device(false);
        let h = crate::host::host().expect("D3D12 host");
        assert!(h.is_amd() && !crate::host::on_wine() && jaxe_shader::emit::on_vkd3d());
        assert!(!jaxe_shader::emit::host_uses_wave32());
        assert!(h.is_rdna4() || ret_b_older_rx(&h.adapter_name()));
    }

    fn check_reticle_device(rdna1: bool) {
        use super::super::created;
        let dir = std::path::PathBuf::from(
            std::env::var_os("JAXE_TEST_RETICLE_CACHE").expect("copy the pipeline lists"),
        );
        crate::shader_replace::open().expect("JAXE_SHADER_REPLACE");
        crate::shader_cache::use_shader_cache(dir.join("test-translations"));
        super::super::use_pipeline_cache(dir);
        let h = crate::host::host().expect("D3D12 host");
        if rdna1 {
            jaxe_shader::emit::set_rdna1(false, true, true, false);
            crate::mesh_emu::set_rdna1(8192, true);
            assert!(jaxe_shader::emit::emulate_mesh());
        }
        eprintln!("RET-B on {}", h.adapter_name());
        assert!(h.is_amd());
        let relay = std::env::var("JAXE_ASTRA_RETICLE_RELAY")
            .or_else(|_| std::env::var("LARP_ASTRA_RETICLE_RELAY"))
            .unwrap_or_default();
        assert!(matches!(
            relay.as_str(),
            "" | "auto" | "0" | "1" | "extended" | "standard"
        ));
        let enabled =
            relay != "0" && !jaxe_shader::emit::host_uses_wave32() && !crate::host::on_wine();
        let extended = enabled
            && relay != "standard"
            && (rdna1 || h.is_rdna4() || ret_b_older_rx(&h.adapter_name()));
        let standard_color = "72e1239a2ae1e2d154d70f61968d01a4";
        let standard_mask = "ece0eb43e4bfacb0961ac6859b9b097b";
        let standard = enabled && h.is_rdna4() && relay == "standard";
        assert_eq!(amd_leave_out(), amd_leave_out_list(None, true));
        let bytes = created::container_bytes();
        let mut stored = created::ListedShaders::new(&bytes);
        let mut candidates = Vec::new();
        let mut excluded = 0;
        let mut promoted = 0;
        for record in created::list() {
            if !record
                .shaders
                .iter()
                .any(|(_, hash)| amd_leave_out().contains(hash))
            {
                continue;
            }
            let shaders: Vec<_> = record
                .shaders
                .iter()
                .map(|(stage, hash)| stored.resolve(stage, hash).unwrap())
                .collect();
            let original = Pending::new(shaders, record.graphics());
            // On a device that accepts RGB9E5, also replay the state with
            // the RGBA16F fallback that resource::target_format would use.
            let fallback = record.graphics().and_then(|mut g| {
                use windows::Win32::Graphics::Dxgi::Common::*;
                if g.targets.RTFormats[0] != DXGI_FORMAT_R9G9B9E5_SHAREDEXP {
                    return None;
                }
                g.targets.RTFormats[0] = DXGI_FORMAT_R16G16B16A16_FLOAT;
                promoted += 1;
                Some(Pending::new(original.shaders.clone(), Some(g)))
            });
            for pending in std::iter::once(original).chain(fallback) {
                let p = Arc::new(pending);
                assert!(left_out(&p.shaders).is_some());
                let mut queue = Queue::new();
                assert_eq!(queue.push(&p, REQUESTED), Some(true));
                if (extended && ret_b_profile(&p.key).is_some())
                    || (standard && [standard_color, standard_mask].contains(&p.key.as_str()))
                {
                    // A first draw can race the worker. An inline refusal
                    // would leave made = Some(None) with no relay for this run.
                    assert!(!claim(&p), "title thread took reticle {}", p.key);
                    assert!(!claim_pending(&p, true), "direct claim took {}", p.key);
                    // A worker-only job already queued at background priority
                    // must be promoted on demand. Leave its old entry in
                    // this local queue so only a new request can wake a worker.
                    p.queue_state.store(QUEUED, Ordering::Relaxed);
                    count_new(&p);
                    p.asked.store(1, Ordering::Relaxed);
                    wait_for(&p, 1);
                    assert!(queue.pop(0).is_none());
                } else {
                    // The title can still claim unrelated work and disabled profiles.
                    let control = Pending::with_key(p.shaders.clone(), None, p.key.clone());
                    control.queue_state.store(REQUESTED, Ordering::Relaxed);
                    assert!(claim(&control));
                    let Some(Work::Pipeline(worker)) = queue.pop(0) else {
                        panic!("no worker request for {}", p.key);
                    };
                    worker.make(Some(&worker));
                }
                assert!(matches!(p.made.get(), Some(None)));
                assert!(
                    p.shaders
                        .iter()
                        .filter(|s| s.stage == "mesh")
                        .all(|s| s.translated.get().is_none())
                );
                assert!(ret_b_ready(&p).is_none());
                if ret_b_profile(&p.key).is_some() {
                    candidates.push(p);
                } else {
                    assert!(ret_b_ready_at(&p, u64::MAX).is_none());
                    excluded += 1;
                }
            }
        }
        assert!(excluded > 0);
        assert_eq!(candidates.len(), 6 + promoted);
        // wait_for returns when the native refusal is published. The relay
        // is built afterwards, before the worker calls finished.
        let until = Instant::now() + Duration::from_secs(30);
        while WAITING.load(Ordering::Acquire) != 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(WAITING.load(Ordering::Acquire), 0);
        let standard_pair = standard && candidates.iter().any(|p| p.key == standard_color);
        let mut accepted = 0;
        for p in candidates {
            let expected = extended
                || (standard_pair && [standard_color, standard_mask].contains(&p.key.as_str()));
            if !expected {
                assert!(ret_b_ready_at(&p, u64::MAX).is_none());
                continue;
            }
            let b = ret_b_ready_at(&p, u64::MAX).unwrap_or_else(|| panic!("refused {}", p.key));
            assert_eq!(b.profile.key, p.key);
            accepted += 1;
            eprintln!(
                "{} {:?} target {}",
                p.key, b.profile.plane, b.color_format.0
            );
        }
        if rdna1 && enabled && relay != "standard" {
            assert!(accepted >= 6, "missing RX 5000 mask or color producers");
        }
        eprintln!("{accepted} paired, {excluded} other excluded pipelines kept out");
        eprintln!(
            "pixel shader cache (hits, misses) {:?}",
            crate::shader_cache::counts()
        );
    }

    #[test]
    fn foreground_wait_changes_the_next_worker_pick_only_when_enabled() {
        const CHILD: &str = "JAXE_TEST_RANKED_QUEUE";
        if std::env::var_os(CHILD).is_none() {
            for value in [None, Some("0"), Some("1")] {
                let mut child = std::process::Command::new(std::env::current_exe().unwrap());
                child
                    .args(["--exact", "pipeline::make::tests::foreground_wait_changes_the_next_worker_pick_only_when_enabled"])
                    .env(CHILD, if value == Some("0") { "0" } else { "1" })
                    .env("JAXE_DRIVING_TRIALS", if value == Some("1") { "predict" } else { "0" })
                    .env_remove("JAXE_PREWARM_WAITS");
                if let Some(value) = value {
                    child.env("JAXE_PREWARM_WAITS", value);
                }
                let out = child.output().unwrap();
                let log = String::from_utf8_lossy(&out.stdout);
                assert!(out.status.success() && log.contains("1 passed"), "{log}");
            }
            return;
        }
        let dir = std::env::temp_dir().join(format!("jaxe-wait-queue-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        super::super::use_pipeline_cache(dir.clone());
        let shaders = [b"gfx-1", b"gfx-2"].map(|data| super::super::shader("pixel", data));
        let mut list = shaders
            .clone()
            .map(|shader| super::super::created::Prepared {
                key: Pending::new(vec![shader.clone()], None).key,
                shaders: vec![("pixel", shader.hash.clone())],
                graphics: None,
            });
        let enabled = std::env::var(CHILD).unwrap() == "1";
        let expected = list[usize::from(enabled)].key.clone();
        let pending = Pending::new(vec![shaders[1].clone()], None);
        note_wait(&pending, Duration::from_millis(72));
        super::super::blobs::save_created();
        super::super::wait_rank::prioritize(&mut list, &Default::default());
        let mut queue = Queue::new();
        for item in list {
            let shader = shaders
                .iter()
                .find(|s| s.hash == item.shaders[0].1)
                .unwrap();
            let p = Arc::new(Pending::from_listed(vec![shader.clone()], item));
            assert_eq!(queue.push(&p, QUEUED), Some(true));
        }
        let Some(Work::Pipeline(first)) = queue.pop(0) else {
            panic!("no pipeline work")
        };
        assert_eq!(first.key(), expected);

        // A used topology variant should move ahead of unrelated work,
        // without displacing the pipeline whose first draw actually waited.
        let vertex = super::super::shader("vertex", b"variant vertex");
        let entry = |pixel: usize, topology| {
            let mut graphics = Box::<GraphicsState>::default();
            graphics.topology.0 = topology;
            let stages = vec![("vertex", vertex.hash.clone()), ("pixel", shaders[pixel].hash.clone())];
            let key = key_of(stages.iter().map(|(s, h)| (*s, h.as_str())), Some(&graphics));
            super::super::created::Prepared { key, shaders: stages, graphics: Some(graphics) }
        };
        let mut variants = [entry(0, 3), entry(1, 3), entry(1, 2)];
        let [other, slow, peer] = variants.each_ref().map(|p| p.key.clone());
        assert_ne!(slow, peer);
        super::super::wait_rank::note(&slow, 32_000);
        super::super::blobs::save_created();
        let used = [peer.clone()].into_iter().collect();
        super::super::wait_rank::prioritize(&mut variants, &used);
        let mut queue = Queue::new();
        for item in variants {
            let pixel = shaders.iter().find(|s| s.hash == item.shaders[1].1).unwrap();
            let p = Pending::from_listed(vec![vertex.clone(), pixel.clone()], item);
            assert_eq!(queue.push(&Arc::new(p), QUEUED), Some(true));
        }
        let order = if !enabled {
            [other, slow, peer]
        } else if jaxe_core::config::driving().predict {
            [slow, peer, other]
        } else {
            [slow, other, peer]
        };
        for key in order {
            let Some(Work::Pipeline(p)) = queue.pop(0) else { panic!("missing variant") };
            assert_eq!(p.key(), key);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn listed_pipeline_uses_the_same_key_as_a_live_creation() {
        let shader = super::super::shader("pixel", b"listed pipeline key test");
        let live = Pending::new(vec![shader.clone()], None);
        for stage in ["pixel", "vertex"] {
            let record = super::super::created::Prepared {
                shaders: vec![(stage, shader.hash.clone())],
                graphics: None,
                key: key_of(std::iter::once((stage, shader.hash.as_str())), None),
            };
            let queued = Pending::from_listed(vec![shader.clone()], record);
            assert_eq!(queued.key(), live.key());
        }
    }

    #[test]
    fn panel_shows_concurrent_counts_and_no_full_bar_during_discovery() {
        let listing = progress_panel(Batch::new(false, (0, 0), (0, 0)), None);
        assert_eq!(listing.rows.len(), 1);
        let batch = Batch::new(true, (315, 900), (42, 5000));
        let panel = progress_panel(batch, Some("~5s"));
        assert_eq!(panel.rows.len(), 4);
        assert!(panel.rows[0].spans[1].text.contains("315 / 900  35%  ETA ~5s"));
        assert_eq!(panel.rows[2].spans[1].text, "42 / 5000  0%");
        assert!(!batch.active.complete());
    }

    #[test]
    fn parse_wait_budget_handles_opt_in_values() {
        assert_eq!(parse_wait_budget(None), None);
        assert_eq!(parse_wait_budget(Some("")), None);
        assert_eq!(parse_wait_budget(Some("0")), None);
        assert_eq!(parse_wait_budget(Some(" 0 ")), None);
        assert_eq!(parse_wait_budget(Some("-5")), None);
        assert_eq!(parse_wait_budget(Some("invalid")), None);
        assert_eq!(parse_wait_budget(Some("8")), Some(Duration::from_millis(8)));
        assert_eq!(
            parse_wait_budget(Some(" 12 ")),
            Some(Duration::from_millis(12))
        );
    }

    #[test]
    fn cold_driver_policy_keeps_drawn_graphics_only() {
        assert_eq!(parse_cold_driver(None), ColdDriver::Drawn);
        assert_eq!(parse_cold_driver(Some("off")), ColdDriver::Off);
        assert_eq!(parse_cold_driver(Some("all")), ColdDriver::All);
        assert!(warms_driver_for(ColdDriver::Drawn, false, true, || true));
        assert!(!warms_driver_for(ColdDriver::Drawn, false, true, || false));
        assert!(!warms_driver_for(ColdDriver::Off, false, true, || true));
        assert!(!warms_driver_for(ColdDriver::Drawn, false, false, || true));
        assert!(!warms_driver_for(ColdDriver::All, true, true, || true));
        assert!(warms_driver_for(ColdDriver::All, false, true, || false));
    }

    #[test]
    fn hot_cap_accepts_limits_off_and_unlimited() {
        assert_eq!(parse_hot_max(None), DEFAULT_HOT_MAX);
        assert_eq!(parse_hot_max(Some(" ")), DEFAULT_HOT_MAX);
        assert_eq!(parse_hot_max(Some("off")), 0);
        assert_eq!(parse_hot_max(Some("0")), 0);
        assert_eq!(parse_hot_max(Some("256")), 256);
        assert_eq!(parse_hot_max(Some("all")), usize::MAX);
        assert_eq!(parse_hot_max(Some("invalid")), DEFAULT_HOT_MAX);
    }

    #[test]
    fn drawn_policy_and_commit_floor_match_the_ported_defaults() {
        assert!(parse_keep_drawn_pipelines(None));
        assert!(parse_keep_drawn_pipelines(Some("on")));
        for raw in ["0", "off", "false", "no"] {
            assert!(!parse_keep_drawn_pipelines(Some(raw)));
        }
        assert!(!drawn_commit_headroom_low(DRAWN_LOW_COMMIT_HEADROOM_BYTES));
        assert!(drawn_commit_headroom_low(
            DRAWN_LOW_COMMIT_HEADROOM_BYTES - 1
        ));
        assert!(size_of::<MemoryStatusEx>() == 64);
    }

    #[test]
    fn warm_compute_policy_defaults_to_16gb_vram_24gb_ram_amd_eager_mode() {
        let gib = 1024 * 1024 * 1024u64;
        let vram_16 = 15_724 * 1024 * 1024u64; // RX 9070 XT reported DedicatedVideoMemory
        let vram_12 = 12 * gib;
        let ram_24 = 24 * gib;
        let ram_16 = 16 * gib;

        assert!(warm_compute_enabled_for(None, true, false, false, vram_16, ram_24));
        assert!(!warm_compute_enabled_for(None, true, false, false, vram_12, ram_24));
        assert!(!warm_compute_enabled_for(None, true, false, false, vram_16, ram_16));
        assert!(!warm_compute_enabled_for(None, true, false, true, vram_16, ram_24));
        assert!(!warm_compute_enabled_for(None, true, true, false, vram_16, ram_24));
        assert!(!warm_compute_enabled_for(None, false, false, false, vram_16, ram_24));
        for raw in ["0", "off", "false", "no", " OFF "] {
            assert!(!warm_compute_enabled_for(Some(raw), true, false, false, vram_16, ram_24));
        }
        for raw in ["1", "on", "true", "yes", " ON "] {
            assert!(warm_compute_enabled_for(Some(raw), false, true, true, vram_12, ram_16));
        }
    }

    #[test]
    fn should_keep_made_releases_deferred_compute_and_prewarm() {
        assert!(should_keep_made(true, false));
        assert!(should_keep_made(false, true));
        assert!(!should_keep_made(false, false));
    }

    #[test]
    fn low_commit_mesh_warmup_stays_retryable_for_first_draw() {
        // Make an attempted build observable without a real shader or driver.
        // A known translation failure would publish a permanent refusal.
        let p = Arc::new(Pending::new(
            vec![super::super::shader("mesh", b"low-commit")],
            None,
        ));
        let _ = p.shaders[0].translated.set(None);
        let mut queue = Queue::new();
        assert_eq!(queue.push(&p, QUEUED), Some(true));
        let Some(Work::Pipeline(job)) = queue.pop(0) else {
            panic!("no warmup")
        };
        job.make_with_headroom(Some(&job), || Some(37 << 20));
        assert!(
            p.made.get().is_none(),
            "warmup published a permanent refusal"
        );
        assert_eq!(p.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
        assert_eq!(queue.push(&p, QUEUED), None);
        p.asked.store(1, Ordering::Relaxed);
        assert_eq!(queue.push(&p, REQUESTED), Some(true));
        let Some(Work::Pipeline(draw)) = queue.pop(0) else {
            panic!("lost draw")
        };
        assert!(Arc::ptr_eq(&p, &draw));
        draw.make_with_headroom(Some(&draw), || panic!("draw must bypass the check"));
        assert!(matches!(p.made.get(), Some(None)));
        assert!(queue.pop(0).is_none());
    }

    #[test]
    fn nvidia_mesh_guard_requires_opt_in_and_the_selected_native_adapter() {
        let nv = Some((0x10de, 0x21c4));
        assert!(mesh_guard_supported("1", nv, false, false));
        assert!(!mesh_guard_supported("0", nv, false, false));
        assert!(!mesh_guard_supported("1", nv, true, false));
        assert!(!mesh_guard_supported("1", nv, false, true));
        for ids in [None, Some((0x1002, 0x7550)), Some((0x8086, 0x56a0))] {
            assert!(!mesh_guard_supported("1", ids, false, false));
        }
    }

    #[test]
    fn mesh_warmup_builds_on_recovery_unknown_memory_or_racing_draw() {
        for (free, racing) in [(Some(512 << 20), false), (None, false), (Some(0), true)] {
            let p = Arc::new(Pending::new(
                vec![super::super::shader("mesh", b"warmup-control")],
                None,
            ));
            let _ = p.shaders[0].translated.set(None);
            p.queue_state.store(MAKING, Ordering::Relaxed);
            p.make_with_headroom(Some(&p), || {
                if racing {
                    p.asked.store(1, Ordering::Relaxed);
                }
                free
            });
            assert!(matches!(p.made.get(), Some(None)));
            assert!(!p.warmed.load(Ordering::Relaxed));
        }
    }

    #[test]
    fn late_warmup_after_release_still_allows_a_draw() {
        let p = Arc::new(Pending::new(
            vec![super::super::shader("pixel", b"released")],
            None,
        ));
        let mut q = Queue::new();
        p.warmed.store(true, Ordering::Relaxed);
        assert_eq!(q.push(&p, QUEUED), None);
        assert!(q.queued.is_empty());
        assert_eq!(q.push(&p, REQUESTED), Some(true));
        assert!(matches!(q.pop(0), Some(Work::Pipeline(x)) if Arc::ptr_eq(&x, &p)));
    }

    #[test]
    fn only_a_later_frame_can_promote_a_dropped_pipeline_once() {
        let p = Pending::new(vec![super::super::shader("pixel", b"repeat")], None);
        assert!(!first_repeat(&p, 41));
        p.dropped_since.get_or_init(|| (Instant::now(), 41));
        assert!(!first_repeat(&p, 41));
        assert!(first_repeat(&p, 42));
        assert!(!first_repeat(&p, 42));
        assert!(!first_repeat(&p, 43));
    }

    #[test]
    fn queue_pops_deferred_compute_after_used_compute_and_graphics() {
        let used_cs = Arc::new(Pending::new(
            vec![super::super::shader("compute", b"used-cs")],
            None,
        ));
        let lazy_cs = Arc::new(Pending::new(
            vec![super::super::shader("compute", b"lazy-cs")],
            None,
        ));
        lazy_cs.lazy.store(true, Ordering::Relaxed);
        let gfx = Arc::new(Pending::new(
            vec![super::super::shader("pixel", b"gfx-ps")],
            None,
        ));

        let mut q = Queue::new();
        assert_eq!(q.push(&lazy_cs, QUEUED), Some(true));
        assert_eq!(q.push(&gfx, QUEUED), Some(true));
        assert_eq!(q.push(&used_cs, QUEUED), Some(true));

        let pop_key = |q: &mut Queue| match q.pop(0) {
            Some(Work::Pipeline(p)) => p.key.clone(),
            _ => panic!("expected pipeline work"),
        };
        assert_eq!(pop_key(&mut q), used_cs.key);
        assert_eq!(pop_key(&mut q), gfx.key);
        assert_eq!(pop_key(&mut q), lazy_cs.key);
        assert!(q.pop(0).is_none());
    }

    #[test]
    fn claim_direct_env_parsing() {
        assert!(parse_claim_direct(None));
        assert!(parse_claim_direct(Some("1")));
        assert!(parse_claim_direct(Some("on")));
        assert!(!parse_claim_direct(Some("0")));
        assert!(!parse_claim_direct(Some("off")));
        assert!(!parse_claim_direct(Some("false")));
        assert!(!parse_claim_direct(Some("no")));
        assert!(!parse_claim_direct(Some(" OFF ")));
    }

    #[test]
    fn claim_direct_transitions_and_balances_counters() {
        let p = Pending::new(vec![super::super::shader("compute", b"direct-cs")], None);
        let before_wait = WAITING.load(Ordering::Relaxed);
        let before_enq = ENQUEUED.load(Ordering::Relaxed);
        let before_cs = COMPUTE_PENDING.load(Ordering::Relaxed);

        assert_eq!(p.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
        assert!(!claim(&p), "budgeted claims require prior queueing");
        assert!(claim_pending(&p, true));
        assert_eq!(p.queue_state.load(Ordering::Relaxed), MAKING);
        assert_eq!(WAITING.load(Ordering::Relaxed), before_wait + 1);
        assert_eq!(ENQUEUED.load(Ordering::Relaxed), before_enq + 1);
        assert_eq!(COMPUTE_PENDING.load(Ordering::Relaxed), before_cs + 1);
        assert!(!claim_pending(&p, true), "second claim while MAKING must fail");
        finished(&p);
        assert_eq!(WAITING.load(Ordering::Relaxed), before_wait);
        assert_eq!(COMPUTE_PENDING.load(Ordering::Relaxed), before_cs);

        // Pre-queued items must not double-increment WAITING/ENQUEUED/COMPUTE_PENDING.
        let p2 = Pending::new(vec![super::super::shader("compute", b"queued-cs")], None);
        p2.queue_state.store(REQUESTED, Ordering::Relaxed);
        count_new(&p2);
        assert_eq!(ENQUEUED.load(Ordering::Relaxed), before_enq + 2);
        assert!(claim_pending(&p2, true));
        assert_eq!(p2.queue_state.load(Ordering::Relaxed), MAKING);
        assert_eq!(WAITING.load(Ordering::Relaxed), before_wait + 1);
        assert_eq!(ENQUEUED.load(Ordering::Relaxed), before_enq + 2);
        assert_eq!(COMPUTE_PENDING.load(Ordering::Relaxed), before_cs + 1);
        finished(&p2);
        assert_eq!(WAITING.load(Ordering::Relaxed), before_wait);
        assert_eq!(COMPUTE_PENDING.load(Ordering::Relaxed), before_cs);
    }

    #[test]
    #[ignore = "isolated process, run with JAXE_PIPELINE_CLAIM_DIRECT=0 and 1"]
    fn waited_claim_ownership_and_budget_on_live_workers() {
        // Publish a known translation refusal so only scheduling is measured.
        static HEART: AtomicU64 = AtomicU64::new(0);
        feed_watchdog_at(std::ptr::addr_of!(HEART) as usize);
        assert!(waits_for_all());
        assert!(pipeline_wait_budget().is_some(), "set JAXE_PIPELINE_SMOOTH=1");
        const N: usize = 4096;
        let cs = super::super::shader("compute", b"waited-test");
        let _ = cs.translated.set(None);
        let mut times = Vec::with_capacity(N);
        for _ in 0..N {
            let p = Arc::new(Pending::new(vec![cs.clone()], None));
            let started = Instant::now();
            assert!(ready(&p).is_none());
            times.push(started.elapsed().as_nanos());
            assert!(matches!(p.made.get(), Some(None)));
        }
        let here = MADE_HERE.load(Ordering::Relaxed);
        if claim_direct_enabled() {
            assert_eq!(here, N as u64);
        }
        let ps = super::super::shader("pixel", b"budgeted-test");
        let _ = ps.translated.set(None);
        let draw = Arc::new(Pending::new(vec![ps], None));
        assert!(!draw.lasting());
        assert!(ready(&draw).is_none());
        let until = Instant::now() + Duration::from_secs(5);
        while WAITING.load(Ordering::Relaxed) != 0 && Instant::now() < until {
            std::thread::yield_now();
        }
        assert!(matches!(draw.made.get(), Some(None)));
        assert_eq!(MADE_HERE.load(Ordering::Relaxed), here);
        assert_eq!(WAITING.load(Ordering::Relaxed), 0);
        assert_eq!(COMPUTE_PENDING.load(Ordering::Relaxed), 0);
        assert_eq!(ENQUEUED.load(Ordering::Relaxed), N as u64 + 1);
        assert_eq!(FINISHED.load(Ordering::Relaxed), N as u64 + 1);
        times.sort_unstable();
        eprintln!(
            "claims here={here} workers={} p50_ns={} p99_ns={} max_ns={}",
            N as u64 - here, times[N / 2], times[N * 99 / 100], times[N - 1]
        );
    }
}

/// Run alone with a copied native cache. Only the pipeline history is read
/// from the fixture. The translation cache is private to this process.
#[test]
#[ignore = "requires an isolated native RDNA cache, JAXE_SHADER_WORK=1 eager compute and JAXE_PACKED_SHADERS=0"]
fn speculative_computes_keep_original_code_across_cache_misses_and_hits() {
    use jaxe_shader::emit;
    let input = std::path::PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap());
    let dir = input.parent().unwrap();
    assert!(!crate::shader_cache::packing_enabled());
    assert!(dir.join("used-pipelines.txt").is_file());
    assert!(emit::shader_work() && !super::opening::enabled() && !compute_all());
    assert!(preload() && !on_demand());
    assert!(!emit::emulate_mesh());
    crate::descriptor::host::probe_view_limit();
    emit::set_host_amd(true);
    emit::set_host_rdna(true);
    // A standalone test may lack the launcher's D3D12 feature probes.
    // Pin the same RDNA 4 heap policy as the recorded native fixture.
    emit::set_host_rdna2(false);
    emit::set_host_rx6000(false);
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(true);
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);
    super::use_pipeline_cache(dir.to_owned());
    let cache = std::env::temp_dir().join(format!("jaxe-original-compute-{}", std::process::id()));
    std::fs::create_dir(&cache).unwrap();
    crate::shader_cache::use_shader_cache(cache.clone());
    let used = super::created::used();
    let bytes = std::fs::read(input).unwrap();
    let mut stored = super::created::ListedShaders::new(&bytes);
    crate::shader_replace::open().unwrap();
    assert!(!emit::heap_first_lane() && emit::separate_texture_size_handles());
    let mut candidates = Vec::new();
    let mut protected = 0;
    for p in super::created::list() {
        let [(stage, hash)] = p.shaders.as_slice() else { continue };
        if *stage != "compute" {
            continue;
        }
        let shader = stored.resolve(stage, hash).expect("missing compute input");
        if !speculative_compute(hash) {
            assert!(
                used.contains(&p.key())
                    || super::opening::known_for_shader_work(&p.key())
                    || crate::shader_replace::work_compute(hash)
            );
            protected += 1;
            continue;
        }
        assert!(!used.contains(&p.key()));
        assert!(!crate::shader_replace::work_compute(hash));
        candidates.push(shader);
    }
    assert!(protected > 0 && !candidates.is_empty());
    let mut translated = 0;
    std::thread::scope(|scope| {
        let mut jobs = Vec::new();
        for group in candidates.chunks(candidates.len().div_ceil(24)) {
            let job = std::thread::Builder::new().stack_size(32 * 1024 * 1024);
            jobs.push(job.spawn_scoped(scope, move || {
                let mut count = 0;
                for shader in group {
                    let hash = &shader.hash;
                    let cold = match super::translate(shader, false) {
                        Ok(t) => t,
                        Err(error) => {
                            assert!(
                                super::untranslated(&shader.container, hash, "compute").is_some(),
                                "no replacement for {hash}: {error}"
                            );
                            continue;
                        }
                    };
                    let warm = super::translate(shader, false).unwrap();
                    assert_eq!(cold.host, warm.host);
                    assert!(emit::shader_work());
                    let digest = blake3::hash(&cold.host.dxil).to_hex();
                    println!("original compute {hash} {}", &digest[..18]);
                    count += 1u64;
                }
                count
            }).unwrap());
        }
        for job in jobs {
            translated += job.join().unwrap();
        }
    });
    assert!(translated > 0);
    assert_eq!(ORIGINAL_COMPUTES.load(Ordering::Relaxed), 2 * translated);
    assert_eq!(crate::shader_cache::counts(), (translated, translated));
    // Request the same input outside the preload policy. The first work-mode
    // request must miss even when the resulting bytecode happens to match.
    let (sample, original) = candidates
        .iter()
        .find_map(|s| super::translate(s, false).ok().map(|t| (s, t.host)))
        .unwrap();
    let input = crate::nodof::container(&sample.container, &sample.hash);
    assert_eq!(original, emit::with_original_translation(|| {
        assert!(!emit::shader_work());
        emit::translate(&input).unwrap()
    }));
    assert!(emit::shader_work());
    let work = crate::shader_cache::host_shader(&input).unwrap();
    assert_eq!(work, emit::translate(&input).unwrap());
    assert_eq!(crate::shader_cache::counts(), (translated + 1, translated + 1));
    println!("original compute cache translated={translated} protected={protected}");
    std::fs::remove_dir_all(cache).unwrap();
}
