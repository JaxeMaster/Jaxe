//! Opt-in components of the parallel native recorder. Only enable these
//! after the engine has accepted worker recording on an enhanced list.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Default)]
pub(crate) struct Options {
    pub draws: bool,
    pub bind: bool,
    pub transfer: bool,
    pub barriers: bool,
    pub geometry: bool,
    pub tiles: bool,
    pub submit: bool,
    pub uploads: bool,
    pub recover: bool,
    pub dynamic: bool,
    pub sync: bool,
    pub gpu_profile: bool,
    pub roots: bool,
    pub state: bool,
    pub textures: bool,
    pub retire: bool,
    pub fixed: bool,
    pub slots: bool,
    pub commands: bool,
}

fn select(value: Option<&str>, default: bool) -> bool {
    value.map_or(default, |v| v.trim() == "1")
}

static OPTIONS: OnceLock<Options> = OnceLock::new();
static OFF: Options = Options {
    draws: false,
    bind: false,
    transfer: false,
    barriers: false,
    geometry: false,
    tiles: false,
    submit: false,
    uploads: false,
    recover: false,
    dynamic: false,
    sync: false,
    gpu_profile: false,
    roots: false,
    state: false,
    textures: false,
    retire: false,
    fixed: false,
    slots: false,
    commands: false,
};

pub(crate) fn options() -> &'static Options {
    OPTIONS.get().unwrap_or(&OFF)
}

#[inline]
pub(crate) fn retention() -> bool {
    let o = options();
    o.recover || o.retire
}

#[inline]
pub(crate) fn profile() -> bool {
    cfg!(feature = "bench") && options().gpu_profile
}

pub(crate) fn start() {
    if cfg!(feature = "diagnostics") || jaxe_tracy::ON {
        return;
    }
    OPTIONS.get_or_init(|| {
        let all = select(std::env::var("JAXE_NATIVE_TRIALS").ok().as_deref(), false);
        let flag = |name| select(std::env::var(name).ok().as_deref(), all);
        // The original umbrella is also the reference for the follow-ups.
        // Leave these independently selectable on the same binary.
        let experiment = |name| select(std::env::var(name).ok().as_deref(), false);
        let o = Options {
            draws: flag("JAXE_NATIVE_DRAWS"),
            bind: flag("JAXE_NATIVE_BINDINGS"),
            transfer: flag("JAXE_NATIVE_TRANSFERS"),
            barriers: flag("JAXE_NATIVE_BARRIERS"),
            geometry: flag("JAXE_NATIVE_GEOMETRY"),
            tiles: flag("JAXE_NATIVE_TILES"),
            roots: experiment("JAXE_NATIVE_ROOTS"),
            state: experiment("JAXE_NATIVE_STATE"),
            textures: experiment("JAXE_NATIVE_TEXTURES"),
            retire: experiment("JAXE_NATIVE_RETIRE"),
            fixed: experiment("JAXE_NATIVE_FIXED"),
            slots: experiment("JAXE_NATIVE_SLOTS"),
            commands: std::env::var("JAXE_NATIVE_COMMANDS")
                .is_ok_and(|v| matches!(v.trim(), "1" | "auto")),
            submit: experiment("JAXE_NATIVE_SUBMIT"),
            uploads: experiment("JAXE_NATIVE_UPLOADS"),
            recover: experiment("JAXE_NATIVE_RECOVER"),
            dynamic: experiment("JAXE_NATIVE_DYNAMIC"),
            sync: experiment("JAXE_NATIVE_SYNC"),
            gpu_profile: cfg!(feature = "bench") && experiment("JAXE_NATIVE_GPU_PROFILE"),
        };
        if o.slots {
            tracing::info!("native descriptor slot batches requested");
        }
        if o.roots || o.state || o.textures || o.retire || o.fixed {
            tracing::info!(
                roots = o.roots,
                state = o.state,
                textures = o.textures,
                retire = o.retire,
                fixed = o.fixed,
                "native D3D12 paths"
            );
        }
        if o.uploads || o.submit || o.recover || o.dynamic || o.sync || o.gpu_profile {
            tracing::info!(
                submit = o.submit,
                uploads = o.uploads,
                recover = o.recover,
                dynamic = o.dynamic,
                sync = o.sync,
                gpu_profile = o.gpu_profile,
                "native follow-up experiments"
            );
        }
        if o.draws || o.bind || o.transfer || o.barriers || o.geometry || o.tiles {
            tracing::info!(
                draws = o.draws,
                bindings = o.bind,
                transfers = o.transfer,
                barriers = o.barriers,
                geometry = o.geometry,
                tiles = o.tiles,
                "native recording trials"
            );
        }
        o
    });
}

use crate::readers::Tally;
pub(crate) static BLOCKS: Tally = Tally::new();
pub(crate) static COMMANDS: Tally = Tally::new();
pub(crate) static DESCRIPTORS: Tally = Tally::new();
pub(crate) static HITS: Tally = Tally::new();
pub(crate) static BUFFERS: Tally = Tally::new();
pub(crate) static DRAWS: Tally = Tally::new();
pub(crate) static TRANSFERS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
pub(crate) static JOINED: AtomicU64 = AtomicU64::new(0);
pub(crate) static RANGES: AtomicU64 = AtomicU64::new(0);
pub(crate) static PROVEN: AtomicU64 = AtomicU64::new(0);
pub(crate) static REUSED: AtomicU64 = AtomicU64::new(0);
pub(crate) static FIT: AtomicU64 = AtomicU64::new(0);
pub(crate) static MOVED: AtomicU64 = AtomicU64::new(0);

pub(crate) static UPLOAD_OPS: Tally = Tally::new();
pub(crate) static SAME_TARGET: Tally = Tally::new();
pub(crate) static UAV_ELIGIBLE: Tally = Tally::new();
pub(crate) static UAV_ADJACENT: Tally = Tally::new();
pub(crate) static OVERWRITTEN: AtomicU64 = AtomicU64::new(0);
pub(crate) static WAKE_SAVED: AtomicU64 = AtomicU64::new(0);
pub(crate) static SYNC_SAVED: Tally = Tally::new();
pub(crate) static RECOVERED: AtomicU64 = AtomicU64::new(0);
pub(crate) static SAVED: AtomicU64 = AtomicU64::new(0);
pub(crate) static DYNAMIC: AtomicU64 = AtomicU64::new(0);

pub(crate) static DIRECT_ROOTS: Tally = Tally::new();
pub(crate) static DIRECT_STATE: Tally = Tally::new();
pub(crate) static RECTANGLES: AtomicU64 = AtomicU64::new(0);
pub(crate) static RELEASED: AtomicU64 = AtomicU64::new(0);
pub(crate) static CANDIDATES: AtomicU64 = AtomicU64::new(0);
pub(crate) static ROOM_DENIED: AtomicU64 = AtomicU64::new(0);
pub(crate) static PENDING: AtomicU64 = AtomicU64::new(0);
pub(crate) static IN_USE: AtomicU64 = AtomicU64::new(0);
pub(crate) static FIXED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn report() {
    let o = options();
    if profile() || o.slots {
        crate::slotfree::report();
    }
    if o.roots || o.state || o.textures || o.retire || o.fixed {
        tracing::info!(
            direct_roots = DIRECT_ROOTS.get(),
            raster_state = DIRECT_STATE.get(),
            texture_joins = RECTANGLES.load(Relaxed),
            pending_retirements = PENDING.load(Relaxed),
            released = RELEASED.load(Relaxed),
            retirement_candidates = CANDIDATES.load(Relaxed),
            low_memory = ROOM_DENIED.load(Relaxed),
            still_busy = IN_USE.load(Relaxed),
            fixed_build_changes = FIXED.load(Relaxed),
            "native D3D12 totals"
        );
    }
    if profile() && (o.uploads || o.sync) {
        tracing::info!(
            batch_uploads = UPLOAD_OPS.get(),
            adjacent_same_target = SAME_TARGET.get(),
            uav_candidates = UAV_ELIGIBLE.get(),
            adjacent_uav = UAV_ADJACENT.get(),
            "native ordering candidates"
        );
    }
    if o.uploads || o.submit || o.recover || o.retire || o.dynamic || o.sync {
        tracing::info!(
            suppressed_wakes = WAKE_SAVED.load(Relaxed),
            overwritten_mips = OVERWRITTEN.load(Relaxed),
            repeated_uav = SYNC_SAVED.get(),
            retained = SAVED.load(Relaxed),
            recovered = RECOVERED.load(Relaxed),
            dynamic_changes = DYNAMIC.load(Relaxed),
            "native follow-up totals"
        );
    }
    if o.bind || o.transfer || o.barriers || o.geometry || o.tiles {
        tracing::info!(
            blocks = BLOCKS.get(),
            commands = COMMANDS.get(),
            descriptors = DESCRIPTORS.get(),
            unchanged = HITS.get(),
            buffers = BUFFERS.get(),
            work = DRAWS.get(),
            copies = TRANSFERS[0].load(Relaxed),
            clears = TRANSFERS[1].load(Relaxed),
            queries = TRANSFERS[2].load(Relaxed),
            ranges = RANGES.load(Relaxed),
            joined = JOINED.load(Relaxed),
            proven = PROVEN.load(Relaxed),
            reused = REUSED.load(Relaxed),
            tile_fits = FIT.load(Relaxed),
            tile_changes = MOVED.load(Relaxed),
            "native recording totals"
        );
    }
}

#[test]
fn individual_native_settings_can_disable_a_trial_or_run_it_alone() {
    assert!(!select(None, false));
    assert!(select(None, true));
    assert!(select(Some("1"), false));
    for v in ["0", "off", "", "invalid"] {
        assert!(!select(Some(v), true));
    }
}
