//! Optional Radeon pass measurements. Command lists own their sample buffers
//! through reset. Never wait for the GPU and never save texture contents.
use crate::{descriptor::View, host::HostList, pipeline::host::HostPipeline};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};
use windows::Win32::Graphics::Direct3D12::*;

pub(crate) mod budget;
pub(crate) mod borg;
mod chain;
pub(crate) mod guard;
mod edge;
pub(crate) mod injection;
pub(crate) mod stats;
pub(crate) mod trace;
pub(crate) use chain::{chain_enabled, dispatch_status, ray_status};
pub(crate) struct Named {
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    pub(crate) stage: &'static str,
    pub(crate) slot: u8,
    pub(crate) entry: u32,
    pub(crate) view: View,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::flash::monitor()
        && *ON.get_or_init(|| std::env::var("JAXE_LIGHTING_PROBES").as_deref() == Ok("1"))
}

// Diagnostic only. Resolving every compute table is expensive, so limit discovery
// to the first 120 frames after seeing an atlas, then follow matching shaders.
fn deep() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_LIGHTING_DEEP").as_deref() == Ok("1"))
}

#[derive(Default)]
struct AtlasTrace {
    textures: Vec<std::sync::Weak<crate::resource::HostTexture>>,
    writers: Vec<String>,
    until: u64,
}
static ATLAS_TRACE: Mutex<Option<AtlasTrace>> = Mutex::new(None);

fn remember_atlas(tex: &Arc<crate::resource::HostTexture>) {
    let mut trace = lock(&ATLAS_TRACE);
    let t = trace.get_or_insert_with(AtlasTrace::default);
    t.textures.retain(|w| w.strong_count() != 0);
    if t.textures.iter().any(|w| w.as_ptr() == Arc::as_ptr(tex)) || t.textures.len() >= 8 {
        return;
    }
    t.textures.push(Arc::downgrade(tex));
    t.until = crate::queue::presented() + 120;
    tracing::info!(
        until = t.until,
        "AMD lighting: scanning compute UAVs for FinalGather atlas writers"
    );
}

fn scan_writer(hash: &str) -> bool {
    lock(&ATLAS_TRACE).as_ref().is_some_and(|t| {
        crate::queue::presented() <= t.until || t.writers.iter().any(|s| s == hash)
    })
}

fn matches_atlas(hash: &str, tex: &Arc<crate::resource::HostTexture>, n: &Named) -> bool {
    let mut trace = lock(&ATLAS_TRACE);
    let Some(t) = trace.as_mut() else {
        return false;
    };
    if !t.textures.iter().any(|w| w.as_ptr() == Arc::as_ptr(tex)) {
        return false;
    }
    if !t.writers.iter().any(|s| s == hash) {
        tracing::info!(
            hash,
            slot = n.slot,
            entry = n.entry,
            frame = crate::queue::presented() + 1,
            "AMD lighting: candidate atlas writer (matching UAV binding)"
        );
        t.writers.push(hash.to_owned());
    }
    true
}

// Keep the four strips in memory only, never dump them with the frame.
#[derive(Default)]
struct ShadowPairs(Vec<[u8; 2]>);
struct RayRecords(Vec<[u32; 3]>);
impl std::fmt::Debug for RayRecords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("record_count").field(&self.0.len()).finish()
    }
}
impl std::fmt::Debug for ShadowPairs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("pair_count").field(&self.0.len()).finish()
    }
}
fn asymmetric_updates(prev: &ShadowPairs, now: &ShadowPairs) -> Option<(usize, usize, bool)> {
    if prev.0.len() != now.0.len() || now.0.is_empty() {
        return None;
    }
    let mut changed = [0usize; 2];
    for (a, b) in prev.0.iter().zip(&now.0) {
        for i in 0..2 {
            changed[i] += usize::from(a[i] != b[i]);
        }
    }
    let [even, odd] = changed;
    // A stationary scene alone cannot trigger the warning.
    let suspect = even.max(odd) >= 16 && even.max(odd) >= 4 * even.min(odd);
    Some((even, odd, suspect))
}

static UI: Mutex<Option<&'static str>> = Mutex::new(None);
/// Supplied by the input poller, including when native mouse control is off.
pub fn set_lighting_ui(reason: Option<&'static str>) {
    *lock(&UI) = reason;
}

#[derive(Default, Debug)]
struct Frame {
    // Recording time, not GPU completion. Index 1 is DenoiseShadowMaskLDSPacked.
    recorded: [u32; 3],
    chain: BTreeMap<String, u32>,
    commands: BTreeMap<String, u32>,
    edges: edge::Capture,
    borg: BTreeMap<&'static str, borg::Strip>,
    branch_stats: BTreeMap<String, stats::Pair>,
    pending_tiles: BTreeMap<String, [u64; 16]>,
    reflections: BTreeMap<String, u32>,
    // Per sampled light binding: exact strip fingerprint and fraction of black samples.
    records: BTreeMap<String, RayRecords>,
    shadow_pairs: BTreeMap<String, ShadowPairs>,
    light_samples: BTreeMap<String, (u64, f32)>,
    ui: Option<&'static str>,
    picture: Option<f32>,
    pre_exposure: Option<f32>,
    reset: bool,
    values: BTreeMap<String, f32>,
    failed: BTreeMap<String, u32>,
}
#[derive(Debug)]
struct Event {
    middle: u64,
    lag: u64,
    dark: usize,
    bright: usize,
    peak: f32,
    edge_motion: f32,
}
#[derive(Default)]
struct History {
    frames: BTreeMap<u64, Frame>,
    pending: Option<Event>,
    chain_bursts: BTreeMap<u64, (u64, bool)>,
    edge_scan: edge::Scan,
    borg: borg::Detector,
    inspected_through: u64,
    injection_through: u64,
    last: u64,
    failures: BTreeMap<String, u64>,
    filtered: [u64; 3],
    measured: u64,
    coverage: BTreeMap<&'static str, u64>,
}
static HISTORY: Mutex<Option<History>> = Mutex::new(None);
fn history<T>(f: impl FnOnce(&mut History) -> T) -> T {
    f(lock(&HISTORY).get_or_insert_with(History::default))
}
static ACTIVE: AtomicU64 = AtomicU64::new(0);
pub(crate) fn present(frame: u64) {
    if !crate::flash::monitor() {
        return;
    }
    let ui = *lock(&UI);
    history(|h| {
        let row = h.frames.entry(frame).or_default();
        row.ui = ui.or_else(|| {
            (frame.saturating_sub(ACTIVE.load(Relaxed)) > 4 || ACTIVE.load(Relaxed) == 0)
                .then_some("no_recent_lighting")
        });
        while h.frames.len() > 150 {
            h.frames.pop_first();
        }
    });
}
pub(crate) fn active(pass: usize) {
    let frame = crate::queue::presented() + 1;
    ACTIVE.store(frame, Relaxed);
    if enabled() {
        history(|h| h.frames.entry(frame).or_default().recorded[pass] += 1);
    }
}
pub(crate) fn reflection(role: &'static str, hash: &str) {
    let frame = crate::queue::presented() + 1;
    history(|h| {
        let key = format!("{role}_{hash}");
        *h.frames
            .entry(frame)
            .or_default()
            .reflections
            .entry(key)
            .or_default() += 1;
        *h.coverage.entry(role).or_default() += 1;
    });
}
pub(crate) fn picture(frame: u64, means: &[f32]) {
    history(|h| h.frames.entry(frame).or_default().picture = mean(means.iter().copied()));
}
// Independent of the motion/luminance filter. Never score a hue change as
// a verified flicker or alter the existing brightness monitor's counters.
pub(crate) fn color_candidate(frame: u64, c: crate::flash::color::Counts) {
    history(|h| {
        let row = h.frames.entry(frame).or_default();
        tracing::info!(
            frame, magenta = c.magenta, green = c.green, sampled = c.total,
            failed = ?row.failed, reset = row.reset, pre_exposure = ?row.pre_exposure,
            ui = ?row.ui, "AMD lighting: color candidate"
        );
        if chain_enabled() && h.chain_bursts.len() < 12 {
            h.chain_bursts.insert(frame, (frame + 18, true));
        }
    });
}
pub(crate) fn failed(hash: &str) {
    let frame = crate::queue::presented() + 1;
    history(|h| {
        let n = h.failures.entry(hash.into()).or_default();
        *n += 1;
        if *n == 1 {
            tracing::warn!(
                hash,
                record_frame = frame,
                "AMD lighting: dispatch skipped after failed bind"
            );
        }
        if !crate::flash::monitor() {
            return;
        }
        *h.frames
            .entry(frame)
            .or_default()
            .failed
            .entry(hash.into())
            .or_default() += 1;
    });
}
static POOL_FULL: AtomicU64 = AtomicU64::new(0);
static REJECTIONS: Mutex<BTreeMap<(String, &'static str), u64>> = Mutex::new(BTreeMap::new());
static NO_OUTPUT: AtomicU64 = AtomicU64::new(0);
static FILTER_COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
static BAD_MAP: AtomicU64 = AtomicU64::new(0);
static MISSED: AtomicU64 = AtomicU64::new(0);
pub(crate) fn report() {
    crate::rt::current::report();
    guard::report();
    if !crate::flash::monitor() && lock(&HISTORY).is_none() {
        return;
    }
    let (failures, [ui, motion, gap], measured, coverage) = history(|h| {
        (
            std::mem::take(&mut h.failures),
            std::mem::take(&mut h.filtered),
            std::mem::take(&mut h.measured),
            std::mem::take(&mut h.coverage),
        )
    });
    edge::report();
    let rejected = std::mem::take(&mut *lock(&REJECTIONS));
    if !rejected.is_empty() {
        tracing::info!(
            ?rejected,
            "AMD lighting: unsampled outputs by shader and reason"
        );
    }
    let [samples, ran, candidates, rejected, clamped] =
        FILTER_COUNTS.each_ref().map(|x| x.swap(0, Relaxed));
    if samples > 0 {
        tracing::info!(
            samples,
            ran,
            candidates,
            rejected,
            clamped,
            "AMD reflection filter GPU results"
        );
    }
    let missed = MISSED.swap(0, Relaxed);
    if !failures.is_empty() || measured + ui + motion + gap + missed > 0 {
        tracing::info!(
            ?failures,
            ui,
            motion,
            gap,
            measured,
            ?coverage,
            missed,
            pool_full = POOL_FULL.swap(0, Relaxed),
            irradiance_full = IRRADIANCE_FULL.swap(0, Relaxed),
            no_output = NO_OUTPUT.swap(0, Relaxed),
            read_failed = BAD_MAP.swap(0, Relaxed),
            "AMD lighting: shader failures, rejected windows and pass samples"
        );
    }
}
fn filter(h: &History, middle: u64, lag: u64, edge: f32) -> Option<usize> {
    for n in middle - lag..=middle + lag {
        let Some(row) = h.frames.get(&n) else {
            return Some(2);
        };
        if row.ui.is_some() {
            return Some(0);
        }
        if row.picture.is_none() {
            return Some(2);
        }
    }
    if edge > 0.18 {
        return Some(1);
    }
    None
}
pub(crate) fn candidate(
    middle: u64,
    lag: usize,
    dark: usize,
    bright: usize,
    peak: f32,
    edge_motion: f32,
) -> bool {
    let lag = lag as u64;
    history(|h| {
        if let Some(i) = filter(h, middle, lag, edge_motion) {
            h.filtered[i] += 1;
            return false;
        }
        let end = middle + lag;
        // The long cooldown for full frame dumps otherwise hides brief, severe
        // dips. Keep a smaller +/-1 frame trace for each separate burst.
        if chain_enabled()
            && dark >= 20
            && dark > bright
            && peak >= 0.12
            && h.chain_bursts.len() < 12
            && h.chain_bursts
                .range(middle.saturating_sub(3)..=middle + 3)
                .next()
                .is_none()
        {
            h.chain_bursts.insert(middle, (end + 18, false));
        }
        // Keep the strongest observation in a burst, then allow time for
        // samples and frames after the event to arrive.
        let e = Event {
            middle,
            lag,
            dark,
            bright,
            peak,
            edge_motion,
        };
        if let Some(old) = &h.pending {
            if end <= h.last + 6 && dark + bright > old.dark + old.bright {
                h.pending = Some(e);
            }
        } else if h.last == 0 || end >= h.last + 90 {
            h.last = end;
            h.pending = Some(e);
        }
        true
    })
}
fn mean(v: impl Iterator<Item = f32>) -> Option<f32> {
    let (sum, n) = v
        .filter(|v| v.is_finite())
        .fold((0f64, 0usize), |(s, n), v| (s + f64::from(v), n + 1));
    (n > 0).then(|| (sum / n as f64) as f32)
}
// Compare each signal with its own neighbours, never compare raw HDR
// luminance to SDR or packed mask values. A missing measurement is unknown.
fn change(x: f32, y: f32, z: f32) -> Option<f32> {
    if ![x, y, z].iter().all(|v| v.is_finite()) {
        return None;
    }
    let baseline = (x + z) * 0.5;
    let scale = baseline.abs().max(0.05);
    if (x - z).abs() > scale * 0.15 {
        return None;
    }
    Some((y - baseline) / scale)
}
fn compare(h: &History, a: u64, b: u64, c: u64) -> BTreeMap<String, f32> {
    let mut deltas = BTreeMap::new();
    if let (Some(x), Some(y), Some(z)) = (h.frames.get(&a), h.frames.get(&b), h.frames.get(&c)) {
        for (k, v) in &y.values {
            if k != "motion_px"
                && let (Some(&l), Some(&r)) = (x.values.get(k), z.values.get(k))
                && let Some(d) = change(l, *v, r)
            {
                deltas.insert(k.clone(), d);
            }
        }
        for (k, l, m, r) in [
            (
                "pre_exposure",
                x.pre_exposure,
                y.pre_exposure,
                z.pre_exposure,
            ),
            ("picture", x.picture, y.picture, z.picture),
        ] {
            if let (Some(l), Some(m), Some(r)) = (l, m, r)
                && let Some(d) = change(l, m, r)
            {
                deltas.insert(k.into(), d);
            }
        }
    }
    deltas
}
fn hint(d: &BTreeMap<String, f32>, moving: bool, reset: bool) -> &'static str {
    let jumped = |prefix: &str| {
        d.iter()
            .any(|(k, v)| k.starts_with(prefix) && v.abs() > 0.2)
    };
    if moving {
        return "motion detected";
    }
    if reset {
        return "FSR reset in window";
    }
    if jumped("exposure") || jumped("pre_exposure") {
        return "exposure changed";
    }
    if jumped("shadow_") {
        return "shadow pass output changed";
    }
    if jumped("denoise_") {
        return "denoiser binding changed";
    }
    if jumped("atlas_writer_") {
        return "candidate atlas writer output changed";
    }
    if jumped("fg_atlas_") {
        return "probe atlas changed";
    }
    if jumped("fg_no_reservoir_") {
        return "empty reservoir fraction changed";
    }
    if jumped("fg_diffuse_") || jumped("fg_packed_") {
        return "FinalGather diffuse changed";
    }
    if jumped("fg_spec") {
        return "FinalGather specular changed";
    }
    if jumped("indirect_") {
        return "indirect lighting binding changed";
    }
    if jumped("fsr_in") {
        return "change visible before FSR";
    }
    if jumped("fsr_out") && d.get("fsr_in").is_some_and(|v| v.abs() < 0.05) {
        return "FSR output changed with stable sampled input";
    }
    "unresolved"
}
fn log_window(h: &History, e: Event) {
    let Event {
        middle,
        lag,
        dark,
        bright,
        peak,
        edge_motion,
    } = e;
    let (a, c) = (middle - lag, middle + lag);
    if chain_enabled() {
        for (&frame, row) in h.frames.range(middle.saturating_sub(1)..=middle + 1) {
            tracing::info!(middle, frame, recorded=?row.chain, "AMD probe chain: recorded dispatches and RT views");
        }
    }
    for frame in middle..=middle + 1 {
        if let (Some(prev), Some(now)) = (h.frames.get(&(frame - 1)), h.frames.get(&frame)) {
            for (key, pairs) in &now.shadow_pairs {
                if let Some((even, odd, suspect)) = prev
                    .shadow_pairs
                    .get(key)
                    .and_then(|p| asymmetric_updates(p, pairs))
                {
                    tracing::info!(
                        frame,
                        key,
                        even,
                        odd,
                        pairs = pairs.0.len(),
                        possible_stale = suspect,
                        "AMD shadow: adjacent pixel update counts"
                    );
                }
            }
        }
    }
    let resets: Vec<_> = h
        .frames
        .range(a..=c)
        .filter_map(|(&k, r)| r.reset.then_some(k))
        .collect();
    let mut keys = vec![
        a.saturating_sub(3),
        a,
        middle - 1,
        middle,
        middle + 1,
        c,
        c + 3,
    ];
    keys.sort_unstable();
    keys.dedup();
    let failures: Vec<_> = h
        .frames
        .range(a..=c)
        .filter(|(_, r)| !r.failed.is_empty())
        .map(|(k, r)| (k, &r.failed))
        .collect();
    let motion_sampled = h
        .frames
        .range(a..=c)
        .any(|(_, r)| r.values.contains_key("motion_px"));
    let moving = h
        .frames
        .range(a..=c)
        .any(|(_, r)| r.values.get("motion_px").is_some_and(|v| *v > 3.0));
    let shadow_without_denoise: Vec<_> = h
        .frames
        .range(a..=c)
        .filter(|(_, r)| r.recorded[0] > 0 && r.recorded[1] == 0)
        .map(|(&n, _)| n)
        .collect();
    // Keep absolute fractions separate from normalized change scores (0.05 floor).
    let probe_history: Vec<_> = h
        .frames
        .range(middle.saturating_sub(4)..=middle + 6)
        .map(|(&n, r)| {
            let value = |prefix: &str| {
                r.values
                    .iter()
                    .find(|(k, _)| k.starts_with(prefix))
                    .map(|(_, v)| *v)
            };
            (
                n,
                r.picture,
                value("fsr_in"),
                value("fg_no_reservoir_2dc"),
                value("fg_no_reservoir_940"),
                value("fg_atlas_"),
            )
        })
        .collect();
    tracing::info!(
        middle,
        ?probe_history,
        "AMD lighting history (frame, picture, FSR input, empty fractions 0/1, atlas)"
    );
    if crate::lighting::reflection_probes() {
        let series: Vec<_> = h
            .frames
            .range(middle.saturating_sub(2)..=middle + 2)
            .map(|(&n, r)| {
                let light: Vec<_> = r
                    .values
                    .iter()
                    .filter(|(k, _)| k.starts_with("reflection_") && k.contains("_rgb9e5"))
                    .collect();
                (n, &r.reflections, light)
            })
            .collect();
        tracing::info!(
            middle,
            ?series,
            "AMD reflection history (recorded dispatches, packed light samples)"
        );
    }
    if crate::lighting::reflection_probes() {
        for n in middle.saturating_sub(1)..=middle + 1 {
            let Some(row) = h.frames.get(&n) else {
                continue;
            };
            let prev = h.frames.get(&n.saturating_sub(1));
            let status: Vec<_> = row
                .light_samples
                .iter()
                .map(|(key, (fingerprint, black))| {
                    let same = prev
                        .and_then(|r| r.light_samples.get(key))
                        .map(|(old, _)| old == fingerprint);
                    (key, black, same)
                })
                .collect();
            tracing::info!(
                middle,
                frame = n,
                ?status,
                "AMD sampled light (black fraction, unchanged from prior frame)"
            );
        }
    }
    let deltas = compare(h, a, middle, c);
    let observation = hint(&deltas, moving, !resets.is_empty());
    tracing::info!(
        observation,
        ?shadow_without_denoise,
        ?deltas,
        middle,
        lag,
        dark,
        bright,
        peak,
        edge_motion,
        moving,
        motion_sampled,
        ?resets,
        ?failures,
        "AMD lighting: candidate context (motion is an estimate)"
    );
    for n in keys {
        if let Some(row) = h.frames.get(&n) {
            let (changes, writes) = strip_changes(h, n, row);
            if let Some(prev) = h.frames.get(&n.saturating_sub(1)) {
                for (key, guide) in row.values.iter().filter(|(k, _)| {
                    k.starts_with("reflection_spatial_")
                        && k.contains("_t1+10_fmt10_hit_x_")
                        && k.ends_with("_out")
                }) {
                    let Some(old) = prev.values.get(key) else {
                        continue;
                    };
                    if (*guide - *old).abs() < 0.25 * old.abs().max(0.001) {
                        continue;
                    }
                    let prefix = key.split("_t1+").next().unwrap();
                    let strip = |r: &Frame, entry: &str| {
                        r.values
                            .iter()
                            .find(|(k, _)| k.starts_with(prefix) && k.contains(entry))
                            .map(|(_, x)| *x)
                    };
                    tracing::info!(frame=n,prefix,old,guide,input=?[strip(prev,"_t1+8_"),strip(row,"_t1+8_")],output=?[strip(prev,"_t1+9_"),strip(row,"_t1+9_")],"AMD reflection guide discontinuity");
                }
            }
            tracing::info!(
                middle,
                frame = n,
                ?changes,
                ?writes,
                ?row,
                "AMD lighting: rolling sample"
            );
        }
    }
}
// Exact per-word and whole-record changes. Only compare matching suballocations.
fn record_changes(old: &[[u32; 3]], new: &[[u32; 3]]) -> Option<[usize; 5]> {
    if old.len() != new.len() || new.is_empty() {
        return None;
    }
    let mut counts = [new.len(), 0, 0, 0, 0];
    for (a, b) in old.iter().zip(new) {
        counts[1] += usize::from(a != b);
        for i in 0..3 {
            counts[i + 2] += usize::from(a[i] != b[i]);
        }
    }
    Some(counts)
}

fn strip_changes<'a>(
    h: &History,
    frame: u64,
    row: &'a Frame,
) -> (BTreeMap<&'a String, [usize; 5]>, BTreeMap<&'a String, u8>) {
    let prev = h.frames.get(&frame.saturating_sub(1));
    let changes: BTreeMap<_, _> = row
        .records
        .iter()
        .filter_map(|(k, r)| Some((k, record_changes(&prev?.records.get(k)?.0, &r.0)?)))
        .collect();
    let writes: BTreeMap<_, _> = row
        .light_samples
        .iter()
        .filter_map(|(key, (hash, _))| {
            let prefix = key.strip_suffix("_out")?;
            let old = row.light_samples.get(&format!("{prefix}_before"))?;
            Some((key, u8::from(old.0 != *hash)))
        })
        .collect();
    (changes, writes)
}

pub(crate) fn poll() {
    if !crate::flash::monitor() {
        return;
    }
    let now = crate::queue::presented();
    let mut done = std::mem::take(&mut *lock(&DONE));
    for item in done.drain(..) {
        if budget::is_sample(&item.name) {
            if budget::retire(&item).is_none() {
                BAD_MAP.fetch_add(1, Relaxed);
                MISSED.fetch_add(1, Relaxed);
            }
        } else if let Some(region) = item.region {
            match region {
                Region::Edge(r) => edge::retire(now, &item, r),
                Region::Borg(grid) => borg::retire(now, &item, grid),
            }
        } else if now.saturating_sub(item.frame) < 145 {
            let mut pairs = ShadowPairs::default();
            let mut extra = BTreeMap::new();
            let mut records = Vec::new();
            let mut counters = None;
            let mut tiles = None;
            if let Some((value, stats)) = item.read(
                &mut pairs,
                &mut records,
                &mut extra,
                &mut counters,
                &mut tiles,
            ) {
                history(|h| {
                    let r = h.frames.entry(item.frame).or_default();
                    if let Some(tiles) = tiles {
                        let k = &item.name;
                        if let Some(stem) =
                            k.strip_suffix("_before").or_else(|| k.strip_suffix("_out"))
                        {
                            if let Some(peer) = r.pending_tiles.remove(stem) {
                                let mask = tiles
                                    .iter()
                                    .zip(peer)
                                    .enumerate()
                                    .fold(0u16, |m, (i, (&a, b))| m | (u16::from(a != b) << i));
                                r.values
                                    .insert(format!("{stem}_changed_tiles"), f32::from(mask));
                            } else if k.ends_with("_before")
                                || stem.starts_with("fg_")
                                || stem.starts_with("probe_temporal_")
                                || stem.starts_with("reflection_spatial_")
                            {
                                r.pending_tiles.insert(stem.to_owned(), tiles);
                            }
                        }
                    }
                    if let Some(data) = counters {
                        stats::record(r, &item.name, data, item.frame);
                        h.measured += 1;
                        return;
                    }
                    if !records.is_empty() {
                        r.records.insert(item.name.clone(), RayRecords(records));
                    }
                    if let Some(stats) = stats {
                        r.light_samples.insert(item.name.clone(), stats);
                    }
                    if !pairs.0.is_empty() {
                        r.shadow_pairs.insert(item.name.clone(), pairs);
                    }
                    r.values.extend(extra);
                    r.values.insert(item.name.clone(), value);
                    h.measured += 1;
                    let group = [
                        "fsr_in",
                        "fsr_out",
                        "motion_px",
                        "exposure",
                        "shadow",
                        "indirect",
                        "atlas_writer",
                        "probe_",
                        "tile_lights",
                        "fg_atlas",
                        "fg_unknown_atlas",
                        "fg_no_reservoir",
                        "fg_spec1",
                        "fg_spec2",
                        "fg_diffuse",
                        "fg_uint_occupancy",
                        "fg_packed",
                        "reflection_",
                    ]
                    .into_iter()
                    .find(|k| item.name.starts_with(k))
                    .unwrap_or(if item.name.ends_with("_in") {
                        "denoise_in"
                    } else {
                        "denoise_out"
                    });
                    *h.coverage.entry(group).or_default() += 1;
                });
            } else {
                BAD_MAP.fetch_add(1, Relaxed);
                MISSED.fetch_add(1, Relaxed);
            }
        }
        recycle(item);
    }
    edge::inspect(now);
    history(|h| {
        if borg::requested() {
            borg::inspect(h, now);
        }
        if chain_enabled() {
            injection::inspect(h, now);
        }
        if stats::requested() {
            stats::report_drops(h, now);
        }
        while let Some((&middle, &(_, color))) = h.chain_bursts.iter().find(|(_, (due, _))| now >= *due) {
            h.chain_bursts.remove(&middle);
            for (&frame, row) in h.frames.range(middle.saturating_sub(1)..=middle + 1) {
                // Include every binding even when the rolling candidate was suppressed.
                let mut samples = row.values.clone();
                samples.insert("history_reset".into(), u8::from(row.reset) as f32);
                if let Some(pre) = row.pre_exposure {
                    samples.insert("pre_exposure".into(), pre);
                }
                if let Some(picture) = row.picture {
                    samples.insert("picture".into(), picture);
                }
                let fingerprints: BTreeMap<_, _> = row
                    .light_samples
                    .iter()
                    .filter(|(k, _)| {
                        k.starts_with("probe_")
                            || k.starts_with("pass_buffer_b48d48f8304e5bd3_")
                            || k.starts_with("fg_")
                            || k.starts_with("reflection_spatial_")
                            || k.starts_with("atlas_writer_")
                    })
                    .map(|(k, (digest, _))| (k, *digest))
                    .collect();
                let (changes, writes) = strip_changes(h, frame, row);
                tracing::info!(middle,frame,recorded=?row.chain,failed=?row.failed,?changes,?writes,
                    commands=?row.commands,?fingerprints,?samples,
                    "AMD probe chain: {} burst", if color { "color" } else { "dark" });
            }
        }
        if h.pending
            .as_ref()
            .is_some_and(|e| now >= e.middle + e.lag + 18)
            && let Some(e) = h.pending.take()
        {
            log_window(h, e);
        }
    });
}

// Each buffer holds four strips of up to 4096 RGBA16F texels or four edge windows.
const ROW: usize = 32768;
const SIZE: usize = ROW * 4;
static DONE: Mutex<Vec<Sample>> = Mutex::new(Vec::new());

// Edge copies are optional. Never let them consume slots needed for the
// existing pass measurements. At most 12 planes x 8 frames x 128 KiB.
const EDGE_LIMIT: u64 = 12 * 8;
struct Pool {
    free: Mutex<Vec<ID3D12Resource>>,
    allocated: AtomicU64,
}

impl Pool {
    const fn new() -> Self {
        Self {
            free: Mutex::new(Vec::new()),
            allocated: AtomicU64::new(0),
        }
    }

    fn reserve(&self, limit: u64) -> bool {
        self.allocated
            .fetch_update(Relaxed, Relaxed, |n| (n < limit).then_some(n + 1))
            .is_ok()
    }

    fn take(&self, limit: u64, full: Option<&AtomicU64>) -> Option<ID3D12Resource> {
        if let Some(b) = lock(&self.free).pop() {
            return Some(b);
        }
        if !self.reserve(limit) {
            if let Some(full) = full {
                full.fetch_add(1, Relaxed);
            }
            return None;
        }
        let b = crate::flash::buffer(
            D3D12_HEAP_TYPE_READBACK,
            SIZE as u64,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        if b.is_none() {
            self.allocated.fetch_sub(1, Relaxed);
        }
        b
    }
}
static PASS_POOL: Pool = Pool::new();
static EDGE_POOL: Pool = Pool::new();
// 36 before/after argument observations + 10 consumer views + 2 argument
// snapshots + 2 execution queries per frame in the apartment captures.
// Allow four frames plus headroom. Lazily allocated, at most 32 MiB.
const IRRADIANCE_LIMIT: u64 = 256;
static IRRADIANCE_FULL: AtomicU64 = AtomicU64::new(0);
static IRRADIANCE_POOL: Pool = Pool::new();

fn irradiance_sample(name: &str) -> bool {
    name.starts_with("probe_irradiance_")
        || name.starts_with("probe_args_f607780aa8e502d0_")
        || name.starts_with("probe_exec_f607780aa8e502d0_")
        || (name.starts_with("probe_writer_") && name.contains("_len12_"))
}

fn acquire_trace(name: &str) -> Option<ID3D12Resource> {
    if irradiance_sample(name) {
        IRRADIANCE_POOL.take(IRRADIANCE_LIMIT, Some(&IRRADIANCE_FULL))
    } else {
        acquire()
    }
}

fn recycle(item: Sample) {
    let pool = if matches!(item.region, Some(Region::Borg(_))) {
        &borg::POOL
    } else if item.region.is_some() {
        &EDGE_POOL
    } else if item.format == 0 && irradiance_sample(&item.name) {
        &IRRADIANCE_POOL
    } else {
        &PASS_POOL
    };
    lock(&pool.free).push(item.buffer);
}

fn acquire() -> Option<ID3D12Resource> {
    let limit = if trace::enabled() {
        768
    } else if chain_enabled() {
        512
    } else {
        256
    };
    PASS_POOL.take(limit, Some(&POOL_FULL))
}
pub(crate) fn filter_stats(list: &HostList, src: &ID3D12Resource) {
    let Some(buffer) = acquire() else {
        MISSED.fetch_add(1, Relaxed);
        return;
    };
    // SAFETY: the source gate is retained by this list, destination by Probe.
    unsafe {
        list.list.CopyBufferRegion(&buffer, 0, src, 0, 16);
    }
    list.lighting_probe(Probe(Some(Sample {
        region: None,
        buffer,
        frame: 0,
        name: "reflection_filter_gpu".into(),
        format: 0,
        width: 4,
        rows: 1,
        depth: 1,
        bpp: 4,
        motion: None,
    })));
}

#[derive(Clone, Copy)]
enum Region {
    Edge(edge::Region),
    Borg(borg::Grid),
}

struct Sample {
    region: Option<Region>,
    buffer: ID3D12Resource,
    frame: u64,
    name: String,
    format: u32,
    width: usize,
    rows: usize,
    depth: usize,
    bpp: usize,
    motion: Option<[f32; 2]>,
}
pub(crate) struct Probe(Option<Sample>);
impl Probe {
    pub(crate) fn submitted(&mut self, frame: u64) {
        if let Some(s) = &mut self.0 {
            s.frame = frame;
        }
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        // Deferred releases the list's references only when reset after
        // execution or discarded. Never inspect a never-submitted copy.
        if let Some(s) = self.0.take() {
            if s.frame != 0 {
                lock(&DONE).push(s)
            } else {
                recycle(s);
            }
        }
    }
}
fn bpp(f: u32) -> Option<usize> {
    match f {
        10 | 16 => Some(8),
        67 | 24 | 26 | 28 | 29 | 34 | 41 | 42 | 87 | 91 => Some(4),
        54 | 56 | 57 => Some(2),
        62 | 61 => Some(1),
        _ => None,
    }
}
// State 224 combines depth-read and both shader-read bits. On a
// non-depth texture the generic-read mapping includes COPY_SOURCE (barriers::side).
fn readable(state: u32) -> bool {
    matches!(state, 64 | 128 | 192 | 224)
}
fn signal(format: u32, view: u32, prior_cast: bool, out: bool) -> &'static str {
    match format {
        67 => "_rgb9e5",
        42 if view == 67 || (out && prior_cast) => "_rgb9e5",
        42 => "_uint_occupancy",
        _ => "",
    }
}
fn decode(name: &str, f: u32, p: &[u8], motion: Option<[f32; 2]>) -> f32 {
    if f == 0 {
        // Packed records are not luminance. Measure the nonempty fraction only.
        return f32::from(p.iter().any(|&v| v != 0));
    }
    if name.contains("_mask_bit2") && f == 42 {
        return f32::from((p[0] >> 2) & 1);
    }
    if name.contains("_hit_x") && f == 10 {
        return crate::flash::half(u16::from_le_bytes([p[0], p[1]])).abs();
    }
    if name.starts_with("fg_half_")
        || (name.starts_with("probe_temporal_")
            && ["_t1+10_", "_t1+12_", "_t1+26_"]
                .iter()
                .any(|k| name.contains(k)))
    {
        return f32::from(p.iter().any(|&v| v != 0));
    }
    if name.starts_with("fg_no_reservoir_") {
        return ((p[0] >> 7) & 1) as f32;
    }
    if f == 67 || (f == 42 && name.contains("_rgb9e5")) || name.starts_with("fg_packed_") {
        let w = u32::from_le_bytes(p[..4].try_into().unwrap());
        let m = |shift: u32| ((w >> shift) & 511u32) as f32;
        return (0.2126 * m(0) + 0.7152 * m(9) + 0.0722 * m(18)) * 2f32.powi((w >> 27) as i32 - 24);
    }
    if f == 62 {
        return p[0] as f32;
    }
    pixel(f, p, motion)
}
fn pixel(f: u32, p: &[u8], motion: Option<[f32; 2]>) -> f32 {
    let u = |i: usize| u16::from_le_bytes([p[i], p[i + 1]]);
    let float = |i: usize| f32::from_le_bytes(p[i..i + 4].try_into().unwrap());
    let half = |i| crate::flash::half(u(i));
    if let Some([sx, sy]) = motion {
        let (x, y) = match f {
            34 => (half(0), half(2)),
            16 => (float(0), float(4)),
            _ => return f32::NAN,
        };
        return (sx * x).hypot(sy * y);
    }
    match f {
        61 => p[0] as f32 / 255.,
        56 => u(0) as f32 / 65535.,
        57 => u(0).count_ones() as f32 / 16.,
        54 | 34 => half(0),
        41 | 16 => float(0),
        // Packed uint masks are reported as bit occupancy, not radiance.
        42 => u32::from_le_bytes(p[..4].try_into().unwrap()).count_ones() as f32 / 32.,
        26 => {
            let x = u32::from_le_bytes(p[..4].try_into().unwrap());
            let h = |v: u32| crate::flash::half(v as u16);
            0.2126 * h((x & 2047) << 4)
                + 0.7152 * h(((x >> 11) & 2047) << 4)
                + 0.0722 * h((x >> 22) << 5)
        }
        _ => crate::flash::luma(f, p),
    }
}
fn fingerprint(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(blake3::hash(bytes).as_bytes()[..8].try_into().unwrap())
}
fn screen_samples(key: &str) -> bool {
    matches!(key, "fsr_in" | "fsr_out")
        || key.starts_with("fg_diffuse_")
        || key.starts_with("fg_spec")
        || key.starts_with("fg_half_")
        || (key.starts_with("probe_temporal_")
            && [3, 5, 9, 10, 11, 12, 15, 22, 24, 26]
                .iter()
                .any(|slot| key.contains(&format!("_t1+{slot}_"))))
        || (key.starts_with("reflection_spatial_")
            && (key.contains("_t1+8_") || key.contains("_t1+9_")))
        || (key.starts_with("reflection_resolve_") && key.contains("_t1+16_"))
}
// The producer contains twelve mask bins. Until the header and plane order
// are verified, report raw word statistics without assigning light indices.
#[derive(Clone, Default)]
struct TileWords {
    zero: u32,
    ones: u32,
    bits: u32,
    example: Option<u32>,
}
impl TileWords {
    fn add(&mut self, w: u32) {
        self.zero += u32::from(w == 0);
        self.ones += u32::from(w == u32::MAX);
        self.bits += w.count_ones();
        if w != 0 && self.example.is_none() {
            self.example = Some(w);
        }
    }
    fn report(&self, name: &str, z: usize, n: f32, extra: &mut BTreeMap<String, f32>) {
        let w = self.example.unwrap_or_default();
        for (k, v) in [
            ("zero", self.zero as f32 / n),
            ("all_ones", self.ones as f32 / n),
            ("set_bits", self.bits as f32 / (32. * n)),
            ("first_nonzero_lo", (w & 65535) as f32),
            ("first_nonzero_hi", (w >> 16) as f32),
        ] {
            extra.insert(format!("{name}_slice{z}_{k}"), v);
        }
    }
}

fn word_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
// 17e7 shares the filter label but writes mips at t1+2 through +8.
fn pinned_entries(hash: &str) -> &'static [u32] {
    match hash {
        "8cb27ccf2d50c606" => &[10, 11, 12, 13, 14],
        "34fb51b8a0312e82" => &[1, 3, 4, 5, 9, 10, 11, 12, 15, 17, 26],
        _ => &[],
    }
}
fn buffer_metrics(name: &str, bytes: &[u8], extra: &mut BTreeMap<String, f32>) {
    let mut store = |key: &str, v: f32| {
        extra.insert(format!("{name}_{key}"), v);
    };
    if name.starts_with("probe_irradiance_") && name.contains("_t1+2_") && name.ends_with("_in") {
        // This SRV is indexed by the root constant in each dispatch.
        // Capture only counts, never infer a missing selector or a missing word.
        for (i, w) in bytes.chunks_exact(4).take(32).enumerate() {
            store(&format!("count{i}"), u32::from_le_bytes(w.try_into().unwrap()) as f32);
        }
    } else if name.starts_with("probe_writer_") && bytes.len() == 12 && name.contains("_len12_") {
        for (i, w) in bytes.chunks_exact(4).enumerate() {
            store(&format!("word{i}"), u32::from_le_bytes(w.try_into().unwrap()) as f32);
        }
    } else if name.starts_with("probe_args_") {
        for (i, key) in ["x", "y", "z"].iter().enumerate() {
            if let Some(v) = word_at(bytes, 4 * i) {
                store(key, v as f32);
            }
        }
    } else if name.starts_with("probe_exec_") {
        let at = std::mem::offset_of!(D3D12_QUERY_DATA_PIPELINE_STATISTICS, CSInvocations);
        if let Some(v) = bytes.get(at..at + 8) {
            store(
                "cs_invocations",
                u64::from_le_bytes(v.try_into().unwrap()) as f32,
            );
        }
    } else if name.ends_with("_constants_in") {
        let fields: &[(usize, &str)] = if name.starts_with("probe_gather_") {
            &[(504, "checkerboard"), (44, "packed")]
        } else {
            &[
                (32, "reproject"),
                (132, "max_history_a"),
                (136, "max_history_b"),
            ]
        };
        for &(at, key) in fields {
            if let Some(v) = word_at(bytes, at) {
                store(key, v as i32 as f32);
            }
        }
        if name.starts_with("probe_temporal_") {
            for (at, label) in [
                (124, "depth_slow"),
                (140, "normal_rejection"),
                (184, "rough_min"),
                (188, "rough_max"),
                (220, "rough_gate"),
                (264, "depth_fast"),
                (268, "depth_bias"),
                (400, "material_gate"),
                (404, "material_scale"),
                (488, "spec_history_scale"),
                (520, "rough_scale"),
            ] {
                if let Some(bits) = word_at(bytes, at) {
                    let v = f32::from_bits(bits);
                    if v.is_finite() {
                        store(label, v)
                    } else {
                        store(&format!("{label}_invalid"), 1.)
                    }
                }
            }
        }
        if name.starts_with("probe_gather_")
            && let Some(v) = word_at(bytes, 40)
        {
            store("frame_parity", (v & 1) as f32);
            if let Some(bits) = word_at(bytes, 128) {
                let exponent = f32::from_bits(bits);
                if exponent.is_finite() {
                    store("age_exponent", exponent);
                } else {
                    store("age_exponent_invalid", 1.);
                }
            }
        }
    } else if name.ends_with("_exposure_in") {
        for (i, key) in ["scale", "inverse"]
            .iter()
            .enumerate()
            .take(if name.contains("_t0+38_") { 1 } else { 2 })
        {
            if let Some(bits) = word_at(bytes, i * 4) {
                let v = f32::from_bits(bits);
                if v.is_finite() && v > 0. {
                    store(key, v);
                } else {
                    store("invalid", 1.);
                }
            }
        }
    }
}

impl Sample {
    fn read(
        &self,
        pairs: &mut ShadowPairs,
        records: &mut Vec<[u32; 3]>,
        extra: &mut BTreeMap<String, f32>,
        counters: &mut Option<stats::Counters>,
        tile_hashes: &mut Option<[u64; 16]>,
    ) -> Option<(f32, Option<(u64, f32)>)> {
        let mut data = std::ptr::null_mut();
        let range = D3D12_RANGE {
            Begin: 0,
            End: self.rows * ROW,
        };
        // SAFETY: this buffer belongs exclusively to a retired list. Only
        // the copied texels are read, never the padding between strips.
        unsafe {
            self.buffer.Map(0, Some(&range), Some(&mut data)).ok()?;
        }
        if data.is_null() {
            return None;
        }
        let mut slices = vec![TileWords::default(); if self.depth > 1 { self.depth } else { 0 }];
        let mut signs = [0usize; 4];
        let mut quadrant = [[0usize; 2]; 4];
        let mut counts = [0u32; 16];
        let age_meta = self.format == 62
            && ((self.name.starts_with("fg_no_reservoir_") && self.name.contains("_t1+11_"))
                || (self.name.starts_with("probe_temporal_") && self.name.contains("_t1+6_")));
        let mut depths = [0u32; 3];
        let mut raw = 0xcbf29ce484222325u64;
        let colors = crate::flash::color::enabled()
            && matches!(self.name.as_str(), "fsr_in" | "fsr_out")
            && matches!(self.format, 10 | 24 | 26 | 28 | 29 | 87 | 91);
        let mut tint = crate::flash::color::Counts::default();
        let regions = self.rows == 4
            && self.width >= 64
            && self.format != 0
            && trace::enabled()
            && screen_samples(&self.name);
        let mut tiles = [0u64; 16];
        let mut values = Vec::new();
        for row in 0..self.rows {
            let bytes = unsafe {
                std::slice::from_raw_parts(data.cast::<u8>().add(row * ROW), self.width * self.bpp)
            };
            if colors {
                for pixel in bytes.chunks_exact(self.bpp) {
                    tint.observe(self.format, pixel);
                }
            }
            if self.format == 0 && row == 0 {
                if self.name.starts_with("probe_stats_") {
                    *counters = stats::decode(bytes);
                }
                buffer_metrics(&self.name, bytes, extra);
            }
            if age_meta {
                for &x in bytes {
                    counts[usize::from(x & 15)] += 1;
                }
            }
            if self.name.starts_with("probe_temporal_") {
                if self.format == 62
                    && (self.name.contains("_t1+17_") || self.name.contains("_t1+4_"))
                {
                    for &x in bytes {
                        counts[(x & 15) as usize] += 1;
                    }
                }
                if self.format == 54 && self.name.contains("_t1+1_") {
                    for w in bytes.chunks_exact(2) {
                        let d = crate::flash::half(u16::from_le_bytes([w[0], w[1]]));
                        depths[if !d.is_finite() || d == 0. {
                            0
                        } else if d < 0. {
                            1
                        } else {
                            2
                        }] += 1;
                    }
                }
            }
            if !slices.is_empty() {
                let pitch = bytes.len().div_ceil(256) * 256;
                for (z, stats) in slices.iter_mut().enumerate() {
                    // CopyTextureRegion wrote one pitched row per depth plane.
                    let slice = unsafe {
                        std::slice::from_raw_parts(
                            data.cast::<u8>().add(row * ROW + z * pitch),
                            bytes.len(),
                        )
                    };
                    for word in slice.chunks_exact(4) {
                        let w = u32::from_le_bytes(word.try_into().unwrap());
                        stats.add(w);
                        raw = (raw ^ u64::from(w)).wrapping_mul(0x100000001b3);
                    }
                }
                continue;
            }
            // Preserve packed bits even when different RGB or 6-5-5 values
            // decode to identical luminance or occupancy.
            if self.format != 0 {
                raw = (raw ^ fingerprint(bytes)).wrapping_mul(0x100000001b3);
            }
            if regions {
                for col in 0..4 {
                    let i = 4 * row + col;
                    let a = (col * self.width / 4) * self.bpp;
                    let b = ((col + 1) * self.width / 4) * self.bpp;
                    tiles[i] = fingerprint(&bytes[a..b]);
                    // Same normalized locations in full and half resolution.
                    let samples = (0..16)
                        .map(|k| {
                            let x = ((2 * (col * 16 + k) + 1) * self.width / 128) * self.bpp;
                            decode(&self.name, self.format, &bytes[x..x + self.bpp], None)
                        })
                        .filter(|x| x.is_finite());
                    if let Some(avg) = mean(samples) {
                        extra.insert(format!("{}_tile{i}", self.name), avg);
                    }
                }
            }
            if self.name.contains("_hit_x_")
                || (self.name.starts_with("reflection_spatial_")
                    && self.name.contains("_t1+2_fmt34_"))
            {
                for (i, pixel) in bytes.chunks_exact(self.bpp).enumerate() {
                    let x = crate::flash::half(u16::from_le_bytes([pixel[0], pixel[1]]));
                    let q =
                        2 * usize::from(row * 2 >= self.rows) + usize::from(i * 2 >= self.width);
                    quadrant[q][0] += 1;
                    quadrant[q][1] += usize::from(x.is_finite() && x != 0.);
                    signs[if !x.is_finite() {
                        3
                    } else if x < 0. {
                        2
                    } else if x > 0. {
                        1
                    } else {
                        0
                    }] += 1;
                }
            }
            if self.format == 0
                && (self.name.starts_with("probe_response_")
                    || self.name.starts_with("probe_writer_")
                    || self.name.starts_with("probe_filter_")
                    || self.name.starts_with("probe_inject_"))
                && self.name.contains("_word_nonzero_")
            {
                let mut bits = 0;
                let mut ones = 0;
                let mut lanes = [0u32; 4];
                for w in bytes.chunks_exact(4) {
                    let x = u32::from_le_bytes(w.try_into().unwrap());
                    bits += x.count_ones();
                    ones += u32::from(x == u32::MAX);
                    for i in 0..4 {
                        lanes[i] += u32::from(w[i]);
                    }
                }
                let n = self.width as f32;
                extra.insert(
                    format!("{}_words", self.name),
                    (self.width * self.rows) as f32,
                );
                extra.insert(
                    format!("{}_strip{row}_set_bits", self.name),
                    bits as f32 / (32. * n),
                );
                extra.insert(
                    format!("{}_strip{row}_all_ones", self.name),
                    ones as f32 / n,
                );
                for (i, v) in lanes.iter().enumerate() {
                    extra.insert(format!("{}_strip{row}_byte{i}", self.name), *v as f32 / n);
                }
            }
            if self.name == "reflection_filter_gpu" {
                FILTER_COUNTS[0].fetch_add(1, Relaxed);
                for (n, w) in bytes.chunks_exact(4).enumerate() {
                    FILTER_COUNTS[n + 1].fetch_add(
                        u64::from(u32::from_le_bytes(w.try_into().unwrap())),
                        Relaxed,
                    );
                }
                for (key, w) in ["ran", "candidates", "rejected", "clamped"]
                    .iter()
                    .zip(bytes.chunks_exact(4))
                {
                    extra.insert(
                        format!("reflection_filter_{key}"),
                        u32::from_le_bytes(w.try_into().unwrap()) as f32,
                    );
                }
            }
            if deep() && self.name.starts_with("shadow_559d9f0184e15fe3_") && self.format == 62 {
                pairs.0.extend(
                    bytes
                        .chunks_exact(2)
                        .step_by((self.width / 128).max(1))
                        .map(|pair| [pair[0], pair[1]]),
                );
            }
            if self.format == 0 {
                for word in bytes.chunks_exact(4) {
                    raw = (raw ^ u64::from(u32::from_le_bytes(word.try_into().unwrap())))
                        .wrapping_mul(0x100000001b3);
                }
                if self.bpp == 12 {
                    records.extend(bytes.chunks_exact(12).map(|p| {
                        std::array::from_fn(|i| {
                            u32::from_le_bytes(p[i * 4..i * 4 + 4].try_into().unwrap())
                        })
                    }));
                }
            }
            values.extend(
                bytes
                    .chunks_exact(self.bpp)
                    .enumerate()
                    .filter(|(x, _)| {
                        if self.format == 0 {
                            true
                        } else if self.name.starts_with("fg_")
                            || self.name.starts_with("atlas_writer_")
                            || self.name.starts_with("probe_")
                        {
                            (x / 2) % (self.width / 128).max(1) == 0
                        } else {
                            x % (self.width / 64).max(1) == 0
                        }
                    })
                    .map(|(_, p)| decode(&self.name, self.format, p, self.motion))
                    .filter(|v| v.is_finite()),
            );
        }
        unsafe {
            self.buffer
                .Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        }
        if tint.total > 0 {
            extra.insert(format!("{}_magenta", self.name), tint.magenta as f32 / tint.total as f32);
            extra.insert(format!("{}_green", self.name), tint.green as f32 / tint.total as f32);
        }
        if !slices.is_empty() {
            let n = (self.width * self.rows) as f32;
            let mut zero = 0;
            for (z, r) in slices.iter().enumerate() {
                r.report(&self.name, z, n, extra);
                zero += r.zero;
            }
            let missing = zero as f32 / (n * self.depth as f32);
            return Some((1. - missing, Some((raw, missing))));
        }
        if regions {
            *tile_hashes = Some(tiles);
        }
        let total = counts.iter().sum::<u32>();
        if total > 0 {
            for (bucket, n) in counts.iter().enumerate() {
                extra.insert(
                    if age_meta {
                        format!("{}_age_nibble{bucket}", self.name)
                    } else {
                        format!("{}_history_count{bucket}", self.name)
                    },
                    *n as f32 / total as f32,
                );
            }
        }
        let total = depths.iter().sum::<u32>();
        if total > 0 {
            for (k, n) in ["invalid_depth", "spec_depth", "non_spec_depth"]
                .iter()
                .zip(depths)
            {
                extra.insert(format!("{}_{k}", self.name), n as f32 / total as f32);
            }
        }
        for (i, [n, active]) in quadrant.iter().copied().enumerate() {
            if n > 0 {
                extra.insert(
                    format!("{}_q{i}_finite_nonzero", self.name),
                    active as f32 / n as f32,
                );
            }
        }
        let count = signs.iter().sum::<usize>();
        if count > 0 {
            let hits = signs[1] + if self.format == 10 { signs[2] } else { 0 };
            for (key, v) in [
                ("hits", hits),
                ("misses", count - hits - signs[3]),
                ("negative", signs[2]),
                ("nonfinite", signs[3]),
            ] {
                extra.insert(format!("{}_{key}", self.name), v as f32 / count as f32);
            }
        }
        if self.motion.is_some() && !values.is_empty() {
            let mid = values.len() / 2;
            return Some((*values.select_nth_unstable_by(mid, f32::total_cmp).1, None));
        }
        let stats = if !values.is_empty()
            && (self.format == 0
                || self.name.starts_with("probe_response_")
                || self.name.starts_with("tile_lights_")
                || self.name.contains("_rgb9e5")
                || self.name.starts_with("fg_spec")
                || self.name.starts_with("fg_diffuse_")
                || regions
                || age_meta
                || self.name.starts_with("fg_half_")
                || self.name.starts_with("probe_temporal_")
                || (self.name.starts_with("reflection_") && self.format == 26))
        {
            let black = values.iter().filter(|&&v| v == 0.).count() as f32 / values.len() as f32;
            Some((raw, black))
        } else {
            None
        };
        mean(values.into_iter()).map(|v| (v, stats))
    }
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn copy_region(
    list: &ID3D12GraphicsCommandList,
    tex: &ID3D12Resource,
    buffer: &ID3D12Resource,
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    mip: u32,
    region: D3D12_BOX,
    offset: u64,
    pitch: u32,
) {
    // SAFETY: borrowed COM pointers remain live through command list reset.
    // Each strip occupies a disjoint 512-byte-aligned footprint.
    unsafe {
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(tex),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: mip,
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: offset,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: region.right - region.left,
                        Height: region.bottom - region.top,
                        Depth: region.back - region.front,
                        RowPitch: pitch,
                    },
                },
            },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&region));
    }
}

fn capture(
    list: &HostList,
    tex: &ID3D12Resource,
    name: String,
    state: u32,
    area: [u32; 2],
    motion: Option<[f32; 2]>,
    mip: u32,
) -> bool {
    capture_rows(list, tex, name, state, area, motion, mip, None)
}

fn capture_rows(
    list: &HostList,
    tex: &ID3D12Resource,
    name: String,
    state: u32,
    area: [u32; 2],
    motion: Option<[f32; 2]>,
    mip: u32,
    trace: Option<borg::Tap>,
) -> bool {
    // SAFETY: the source belongs to the bound dispatch.
    let d = unsafe { tex.GetDesc() };
    let format = d.Format.0 as u32;
    let Some(bpp) = bpp(format) else { return false };
    if name.starts_with("tile_lights_11eeb27c") && name.ends_with("_out") {
        static DESC: std::sync::Once = std::sync::Once::new();
        DESC.call_once(|| {
            tracing::info!(
                dimension = d.Dimension.0,
                width = d.Width,
                height = d.Height,
                depth = d.DepthOrArraySize,
                format,
                mip,
                "AMD tile-light output descriptor"
            )
        });
    }
    let volume = d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D
        && format == 42
        && name.starts_with("tile_lights_11eeb27c");
    if (!volume && (d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || d.DepthOrArraySize != 1))
        || d.SampleDesc.Count != 1
        || d.Flags.0 & 2 != 0
        || (state != 8 && !readable(state))
    {
        return false;
    }
    if motion.is_some() && !matches!(format, 16 | 34) {
        return false;
    }
    if mip >= u32::from(d.MipLevels) || mip >= 32 {
        return false;
    }
    let w = ((d.Width as u32) >> mip).max(1).min(area[0]);
    let h = (d.Height >> mip).max(1).min(area[1]);
    if w == 0 || h == 0 {
        return false;
    }
    let depth = if volume {
        (u32::from(d.DepthOrArraySize) >> mip).max(1)
    } else {
        1
    };
    if depth > 128 {
        return false;
    }
    let width = w
        .min(4096)
        .min((ROW as u32 / depth / 256) * 256 / bpp as u32);
    let pitch = if volume {
        (width * bpp as u32).div_ceil(256) * 256
    } else {
        ROW as u32
    };
    if volume {
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| {
            tracing::info!(
                w,
                h,
                depth,
                width,
                format,
                "AMD tile-light volume: sampled dimensions"
            )
        });
    }
    let mut left = (w - width) / 2;
    if deep() && name.starts_with("shadow_559d9f0184e15fe3_") {
        left &= !1;
    }
    let rows = h.min(4);
    let (buffer, grid) = if let Some(tap) = trace {
        let Some(grid) = tap.grid(format, [w, h], left) else { return false };
        let Some(buffer) = borg::acquire() else { return false };
        (buffer, Some(grid))
    } else {
        let Some(buffer) = acquire() else { return false };
        (buffer, None)
    };
    let mut moved = crate::barriers::read_first(tex, state, false);
    if let Some(pair) = &mut moved {
        for barrier in pair {
            barrier.sub[0] = mip;
        }
    }
    if let Some([a, _]) = &moved {
        crate::barriers::record_textures(&list.list, std::slice::from_ref(a));
    }
    for i in 0..rows {
        let y = grid.map_or_else(|| (2 * i + 1) * h / (2 * rows), |g| g.y(i));
        let region = D3D12_BOX {
            left,
            top: y,
            front: 0,
            right: left + width,
            bottom: y + 1,
            back: depth,
        };
        copy_region(&list.list, tex, &buffer, d.Format, mip, region, i as u64 * ROW as u64, pitch);
    }
    if grid.is_none() && mip == 0 && !volume && edge::enabled() {
        edge::sample(list, tex, &name, &d, [w, h], motion);
    }
    if let Some([_, b]) = &moved {
        crate::barriers::record_textures(&list.list, std::slice::from_ref(b));
    }
    list.lighting_probe(Probe(Some(Sample {
        region: grid.map(Region::Borg),
        buffer,
        frame: 0,
        name,
        format,
        width: width as usize,
        rows: rows as usize,
        depth: depth as usize,
        bpp,
        motion,
    })));
    true
}

pub(crate) fn fsr(
    list: &HostList,
    host: &[Option<&ID3D12Resource>],
    pre: f32,
    reset: bool,
    render: [u32; 2],
    scale: [f32; 2],
) {
    if !crate::flash::monitor() {
        return;
    }
    let frame = crate::queue::presented() + 1;
    history(|h| {
        let r = h.frames.entry(frame).or_default();
        r.reset |= reset;
        r.pre_exposure = Some(pre);
    });
    if reset {
        tracing::info!(
            record_frame = frame,
            ?render,
            pre,
            "AMD lighting: FSR history reset"
        );
    }
    if borg::requested() && let Some(tex) = host[0] {
        borg::fsr(list, tex, render, false);
    }
    if !enabled() {
        return;
    }
    if edge::enabled() {
        edge::auxiliary(list, host, render);
    }
    for (i, key) in [(0, "fsr_in"), (2, "motion_px"), (3, "exposure")] {
        if let Some(tex) = host[i] {
            let area = if i == 3 { [1, 1] } else { render };
            if !capture(
                list,
                tex,
                key.into(),
                64,
                area,
                (i == 2).then_some(scale),
                0,
            ) {
                MISSED.fetch_add(1, Relaxed);
            }
        }
    }
}
pub(crate) fn output(list: &HostList, tex: &ID3D12Resource, size: [u32; 2]) {
    if borg::requested() && crate::flash::monitor() {
        borg::fsr(list, tex, size, true);
    }
    if enabled() && !capture(list, tex, "fsr_out".into(), 8, size, None, 0) {
        MISSED.fetch_add(1, Relaxed);
    }
}

type Output = (Arc<crate::resource::HostTexture>, String, u32);
pub(crate) struct Targets {
    regular: Option<Regular>,
    borg: Vec<borg::Output>,
}

struct Regular(Vec<Output>, Vec<chain::Buffer>, Option<trace::Query>, Option<Box<budget::Pending>>);

fn gather_role(slot: u8, entry: u32, out: bool) -> Option<&'static str> {
    Some(match (slot, entry, out) {
        (0, 79, false) => "fg_atlas",
        (1, 11, true) => "fg_no_reservoir",
        (1, 12, true) => "fg_spec1",
        (1, 13, true) => "fg_spec2",
        (1, 14, true) => "fg_diffuse",
        (1, 15, true) => "fg_packed",
        (1, 16, true) => "fg_half",
        _ => return None,
    })
}
pub(crate) fn before(
    list: &HostList,
    p: &HostPipeline,
    work: trace::Work<'_>,
    views: impl FnOnce() -> Vec<Named>,
) -> Option<Targets> {
    if borg::requested() && p.stages.first()?.shader.hash == guard::TEMPORAL && crate::flash::monitor() {
        let named = views();
        let borg = borg::before(list, &named);
        let regular = regular_before(list, p, work, || named);
        return Some(Targets { regular, borg });
    }
    regular_before(list, p, work, views).map(|regular| Targets { regular: Some(regular), borg: Vec::new() })
}

fn regular_before(
    list: &HostList,
    p: &HostPipeline,
    work: trace::Work<'_>,
    views: impl FnOnce() -> Vec<Named>,
) -> Option<Regular> {
    if budget::enabled() {
        let hash = p.stages.first()?.shader.hash.as_str();
        if budget::entries(hash).next().is_some() {
            let pending = budget::begin(list, hash, &views())?;
            return Some(Regular(Vec::new(), Vec::new(), None, Some(Box::new(pending))));
        }
    }
    if guard::enabled() && !chain_enabled() && p.stages.first()?.shader.hash == guard::TEMPORAL {
        let [a, b] = stats::samples(guard::TEMPORAL, chain::dispatch_id())?;
        chain::copy_buffers(list, vec![a]);
        return Some(Regular(Vec::new(), vec![b], None, None));
    }
    if !enabled() {
        return None;
    }
    let hash = p.stages.first()?.shader.hash.as_str();
    let gather = matches!(hash, "2dc364df5d3278b8" | "940c2635dc1312f4");
    let role = p.stages.first()?.shader.reflection;
    let scan = deep() && scan_writer(hash);
    let chain = chain_enabled()
        .then(|| crate::lighting::chain_role(hash))
        .flatten();
    let pass = if chain.is_some() && !gather && role.is_none() {
        5
    } else if role.is_some() && crate::lighting::reflection_probes() {
        3
    } else if let Some(pass) = crate::lighting::pass(hash) {
        pass
    } else if deep() && hash == "4e816e1ef600ddcf" {
        0
    } else if deep() && matches!(hash, "b1eb5db361c10621" | "c07823591d4c66c0") {
        1
    } else if scan || (trace::watching() && p.stages.first()?.translated().stores) {
        4
    } else {
        return None;
    };
    let label = if pass == 5 {
        chain?
    } else if pass == 4 {
        "atlas_writer"
    } else {
        role.unwrap_or_else(|| ["shadow", "denoise", "indirect"][pass])
    };

    let mut reason = "no UAV";
    let mut outputs: Vec<Output> = Vec::new();
    let mut inputs = 0;
    let spatial = role == Some("reflection_spatial");
    let mut bindings = views();
    let id = chain::dispatch_id();
    let mut buffers = if chain_enabled() {
        let buffer_role = if trace::enabled() && hash == "f607780aa8e502d0" {
            Some("probe_irradiance")
        } else {
            chain
        };
        chain::buffers(list, hash, buffer_role, &bindings, id)
    } else {
        Vec::new()
    };
    if pass == 4 && !scan && buffers.is_empty() {
        return None;
    }
    if chain == Some("probe_temporal") {
        bindings.sort_by_key(|n| {
            (
                n.slot != 1,
                !matches!(n.entry, 15 | 11 | 9 | 5 | 3 | 17 | 10 | 12 | 26),
            )
        });
    } else if chain == Some("probe_filter") {
        bindings.sort_by_key(|n| n.slot != 1);
    }
    let watched_slots = pinned_entries(hash);
    let mut missing = BTreeMap::new();
    if trace::enabled() {
        for &entry in watched_slots {
            missing.insert(entry, "missing view");
        }
    }
    if trace::enabled() && hash == "8cb27ccf2d50c606" {
        for entry in 10..=14 {
            let view = bindings.iter().find(|n| n.slot == 1 && n.entry == entry);
            let kind = match view.map(|n| &n.view) {
                Some(v) if v.is_buffer() => "buffer",
                Some(View::Unordered(..) | View::Placed(true, ..)) => "texture",
                Some(_) => "wrong_type",
                None => "missing",
            };
            list.lighting_op(format!("{hash}_dispatch{id}_t1+{entry}_{kind}"));
        }
    }
    if matches!(
        chain,
        Some("probe_response" | "tile_lights" | "probe_filter")
    ) {
        static LOGGED: OnceLock<Mutex<std::collections::BTreeSet<String>>> = OnceLock::new();
        let mut logged = lock(LOGGED.get_or_init(Default::default));
        if !logged.contains(hash) {
            logged.insert(hash.to_owned());
            let uavs: Vec<_> = p
                .stages
                .first()?
                .translated()
                .used
                .iter()
                .filter(|u| u.kind == jaxe_shader::ResourceType::Uav)
                .map(|u| (u.slot, u.table_offset_dwords))
                .collect();
            let found: Vec<_> = bindings
                .iter()
                .filter(|n| matches!(n.view, View::Unordered(..) | View::Placed(true, ..)))
                .map(|n| (n.slot, n.entry))
                .collect();
            tracing::info!(
                hash,
                ?uavs,
                ?found,
                buffers = buffers.len(),
                "AMD lighting: expected UAVs (slot, word), bound UAVs (slot, entry), sampled buffers"
            );
        }
    }
    if spatial {
        // Keep the reflection table ahead of unrelated global texture views.
        bindings.sort_by_key(|n| (n.slot != 1, n.entry));
    } else if pass == 3 {
        // Prefer known HDR views before auxiliary masks in the bounded readback budget.
        bindings.sort_by_key(|n|!matches!(&n.view,View::Shader(_,Some(d))|View::Unordered(_,_,Some(d)) if matches!(crate::resource::pc_format(d[0]),67|26|10)));
    }
    for n in &bindings {
        if gather && !matches!((n.slot, n.entry), (0, 79) | (1, 11..=16)) {
            continue;
        }
        let pinned = n.slot == 1 && missing.contains_key(&n.entry);
        if pinned {
            if n.view.is_buffer() {
                // Buffer rejection is recorded separately in chain::buffers.
                missing.remove(&n.entry);
            } else {
                missing.insert(n.entry, "unresolved texture");
            }
        }
        let placed = crate::descriptor::host::placed_texture(&n.view);
        let (r, out, desc) = match placed.as_ref().unwrap_or(&n.view) {
            View::Unordered(r, _, desc) => (*r, true, desc),
            View::Shader(r, desc)
                if gather
                    || (pass == 5
                        && inputs
                            < if chain == Some("probe_temporal") {
                                20
                            } else {
                                10
                            })
                    || (spatial && inputs < 12)
                    || (matches!(pass, 1 | 3) && inputs < 2) =>
            {
                (*r, false, desc)
            }
            _ => continue,
        };
        if crate::resource::buffer_bytes(r as crate::object::This).is_some() {
            if out {
                reason = "buffer without sample";
            }
            continue;
        }
        let Some(tex) = crate::resource::host_copy_made(r as crate::object::This) else {
            if pinned {
                missing.insert(n.entry, "no host texture");
            }
            if out {
                reason = "no host texture";
            }
            continue;
        };
        let writer = out && scan && matches_atlas(hash, &tex, n);
        if pass == 4 && !writer {
            continue;
        }
        let mip = chain::view_mip(desc.as_ref(), out);
        if tex.flags() & 2 != 0 {
            if pinned {
                missing.insert(n.entry, "depth");
            }
            if out {
                reason = "depth";
            }
            continue;
        }
        if out
            && let Some((_, origin, _)) = outputs
                .iter()
                .find(|(t, _, m)| Arc::ptr_eq(t, &tex) && *m == mip)
        {
            if pinned {
                list.lighting_op(format!(
                    "{hash}_dispatch{id}_t1+{}_same_resource_mip_as_{origin}",
                    n.entry
                ));
                // An alternate UAV may interpret identical bytes differently.
                // Keep both keys for the pinned views.
            } else {
                reason = "duplicate";
                continue;
            }
        }
        let view = desc
            .as_ref()
            .map_or(0, |v| crate::resource::pc_format(v[0]));
        let last = list.last_use(&tex);
        if gather && !out {
            if deep() && n.slot == 0 && n.entry == 79 {
                remember_atlas(&tex);
            }
            static ATLAS: OnceLock<()> = OnceLock::new();
            ATLAS.get_or_init(|| {
                // SAFETY: tex retains the live resource.
                let d = unsafe { tex.texture.GetDesc() };
                tracing::info!(
                    ?last,
                    view,
                    width = d.Width,
                    height = d.Height,
                    format = d.Format.0,
                    layers = d.DepthOrArraySize,
                    "AMD lighting: atlas binding"
                );
            });
        }
        let Some(state) = last else {
            if pinned {
                missing.insert(n.entry, "unknown state");
            }
            if out {
                reason = "unknown state";
            }
            continue;
        };
        if state == 224 && list.kind != crate::allocators::DIRECT {
            continue;
        }
        if (out && state != 8) || (!out && !readable(state)) {
            if pinned {
                missing.insert(n.entry, "wrong state");
            }
            if out {
                reason = "wrong state";
            }
            continue;
        }
        // SAFETY: the retained texture owns a live resource.
        let d = unsafe { tex.texture.GetDesc() };
        if (chain.is_none() && (d.Width < 32 || d.Height < 16)) || bpp(d.Format.0 as u32).is_none()
        {
            if pinned {
                missing.insert(n.entry, "format or extent");
            }
            if out {
                reason = "format or extent";
            }
            continue;
        }
        let tag = if writer || pass == 3 || pass == 5 || gather {
            signal(d.Format.0 as u32, view, tex.viewed_as_rgb9e5(), out)
        } else {
            ""
        };
        let label = if writer {
            "atlas_writer"
        } else if gather {
            let Some(role) = gather_role(n.slot, n.entry, out) else {
                continue;
            };
            match role {
                "fg_no_reservoir" if !matches!(d.Format.0, 41 | 42 | 62) => continue,
                // Integer occupancy cannot establish diffuse brightness. The resource
                // can be an inactive alias. Keep this signal out of luminance hints.
                "fg_diffuse" if tag == "_uint_occupancy" => "fg_uint_occupancy",
                "fg_atlas" if tag == "_uint_occupancy" => "fg_unknown_atlas",
                "fg_packed" if !matches!(d.Format.0, 41 | 42 | 67) => continue,
                _ => role,
            }
        } else {
            label
        };
        let key = format!("{label}_{hash}_t{}+{}_fmt{}", n.slot, n.entry, d.Format.0);
        let key = if deep() && hash == "559d9f0184e15fe3" && out {
            // Different backing allocations or resolutions cannot establish stale pixels.
            format!(
                "{key}_{}x{}_resource{:p}",
                d.Width,
                d.Height,
                Arc::as_ptr(&tex)
            )
        } else if spatial && !out && tag == "_uint_occupancy" && view == 42 {
            // One candidate mask bit, not an assertion of the material's identity.
            format!("{key}_mask_bit2")
        } else if spatial && d.Format.0 == 10 && out {
            format!("{key}_hit_x")
        } else {
            key
        };
        let tag = if key.ends_with("_mask_bit2") { "" } else { tag };
        let key = if writer || pass == 3 || pass == 5 || gather {
            format!("{key}_{}x{}_view{view}{tag}", d.Width, d.Height)
        } else {
            key
        };
        // A filtered atlas SRV can expose several levels to SampleLevel.
        // Capture every visible level independently (the base is handled below).
        if chain_enabled() && gather && !out && n.slot == 0 && n.entry == 79 {
            let count = desc.as_ref().map_or(u32::MAX, |v| v[5]);
            let end = mip.saturating_add(count).min(u32::from(d.MipLevels));
            for level in mip.saturating_add(1)..end {
                if !capture(
                    list,
                    &tex.texture,
                    format!("{key}_mip{level}_in"),
                    state,
                    [u32::MAX; 2],
                    None,
                    level,
                ) {
                    MISSED.fetch_add(1, Relaxed);
                }
            }
        }
        let key = if chain.is_some() || writer || mip != 0 {
            format!("{key}_mip{mip}")
        } else {
            key
        };
        if out
            && outputs.len()
                < if chain.is_some() || gather || spatial {
                    8
                } else {
                    2
                }
        {
            if (matches!(
                chain,
                Some("probe_inject" | "probe_filter" | "probe_response" | "tile_lights")
            ) || (chain_enabled() && (gather || hash == "34fb51b8a0312e82" || spatial)))
                && !capture(
                    list,
                    &tex.texture,
                    format!("{key}_before"),
                    state,
                    [u32::MAX; 2],
                    None,
                    mip,
                )
            {
                MISSED.fetch_add(1, Relaxed);
            }
            if pinned {
                missing.remove(&n.entry);
            }
            outputs.push((tex, format!("{key}_out"), mip));
        } else if !out
            && capture(
                list,
                &tex.texture,
                format!("{key}_in"),
                state,
                [u32::MAX; 2],
                None,
                mip,
            )
        {
            if pinned {
                missing.remove(&n.entry);
            }
            inputs += 1;
        } else if pinned {
            missing.insert(n.entry, "copy unavailable");
        }
    }
    for (entry, why) in missing {
        *lock(&REJECTIONS)
            .entry((format!("{hash}_t1+{entry}"), why))
            .or_default() += 1;
        MISSED.fetch_add(1, Relaxed);
    }
    if pass == 4 && outputs.is_empty() && buffers.is_empty() {
        return None;
    }
    if outputs.is_empty()
        && buffers.is_empty()
        && chain_enabled()
        && !matches!(
            chain,
            Some(
                "probe_response" | "probe_trace" | "probe_inject" | "tile_lights" | "probe_filter"
            )
        )
    {
        buffers = chain::buffers(list, hash, Some("pass_buffer"), &bindings, id);
    }
    if outputs.is_empty() && buffers.is_empty() {
        *lock(&REJECTIONS)
            .entry((hash.to_owned(), reason))
            .or_default() += 1;
        // An input-only dispatch has no readback request to lose.
        if reason != "no UAV" {
            NO_OUTPUT.fetch_add(1, Relaxed);
            MISSED.fetch_add(1, Relaxed);
        }
        if pass == 5 {
            static SKIPS: OnceLock<Mutex<std::collections::BTreeSet<String>>> = OnceLock::new();
            if lock(SKIPS.get_or_init(Default::default)).insert(hash.to_owned()) {
                tracing::info!(
                    hash,
                    inputs,
                    ?label,
                    "AMD probe: no eligible output binding"
                );
            }
        }
        if !trace::enabled() || chain.is_none() {
            return None;
        }
    }
    let query = if trace::enabled() && (chain.is_some() || spatial || !buffers.is_empty()) {
        trace::begin(list, &format!("{hash}_dispatch{id}"), work)
    } else {
        None
    };
    Some(Regular(outputs, buffers, query, None))
}
pub(crate) fn after(list: &HostList, targets: Option<Targets>) {
    let Some(targets) = targets else { return };
    borg::after(list, targets.borg);
    if let Some(Regular(outputs, buffers, query, budget)) = targets.regular {
        if let Some(pending) = budget {
            pending.finish(list);
            return;
        }
        if let Some(query) = query {
            query.finish(list);
        }
        chain::copy_buffers(list, buffers);
        for (tex, name, mip) in outputs {
            let label = name
                .split('_')
                .find(|k| k.len() == 16 && k.bytes().all(|b| b.is_ascii_hexdigit()))
                .unwrap_or("unknown")
                .to_owned();
            if !capture(list, &tex.texture, name, 8, [u32::MAX; 2], None, mip) {
                *lock(&REJECTIONS)
                    .entry((label, "output copy unavailable"))
                    .or_default() += 1;
                MISSED.fetch_add(1, Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn edge_budget_does_not_consume_pass_slots() {
        let edges = Pool::new();
        let passes = Pool::new();
        for _ in 0..EDGE_LIMIT {
            assert!(edges.reserve(EDGE_LIMIT));
        }
        assert!(!edges.reserve(EDGE_LIMIT));
        assert_eq!(passes.allocated.load(Relaxed), 0);
        for _ in 0..768 {
            assert!(passes.reserve(768));
        }
        assert!(!passes.reserve(768));
        assert_eq!(EDGE_LIMIT * SIZE as u64, 12 * 1024 * 1024);
    }

    #[test]
    fn volume_phase_and_plane_are_distinct() {
        let mut words = TileWords::default();
        for w in [0, 0xdead_beef, 1, u32::MAX] {
            words.add(w);
        }
        let mut values = BTreeMap::new();
        words.report("vol_before", 1, 4., &mut values);
        TileWords::default().report("vol_out", 1, 4., &mut values);
        assert_eq!(
            values["vol_before_slice1_first_nonzero_lo"],
            0xbeefu32 as f32
        );
        assert_eq!(
            values["vol_before_slice1_first_nonzero_hi"],
            0xdeadu32 as f32
        );
        assert_eq!(values["vol_before_slice1_zero"], 0.25);
        assert_eq!(values["vol_out_slice1_zero"], 0.);
    }
    #[test]
    fn isolate_irradiance_copies_and_queries() {
        for name in [
            "probe_irradiance_f607780aa8e502d0_dispatch8_t1+2_buf12_off0_len88_word_nonzero_in",
            "probe_args_f607780aa8e502d0_dispatch8",
            "probe_exec_f607780aa8e502d0_dispatch9",
            "probe_writer_unknown_dispatch3_t1+0_buf1_off640_len12_word_nonzero_before",
            "probe_writer_copy_dispatch2_t0+0_buf1_off608_len12_word_nonzero_out",
        ] {
            assert!(irradiance_sample(name), "{name}");
        }
        assert!(!irradiance_sample("probe_writer_x_dispatch8_t1+2_buf3_off12_len128_word_nonzero_out"));
        assert!(!irradiance_sample("probe_exec_51b2cf55e244b3f5_dispatch9"));
        assert!(!irradiance_sample("fsr_in"));
    }
    #[test]
    fn metrics_decode_bounded_records() {
        let mut data = BTreeMap::new();
        let name = "probe_irradiance_f607780aa8e502d0_dispatch7_t1+2_buf3_off0_len68_word_nonzero_in";
        let mut words = [0; 68];
        words[64..].copy_from_slice(&33111u32.to_le_bytes());
        buffer_metrics(name, &words, &mut data);
        assert_eq!(data[&format!("{name}_count16")], 33111.);
        assert!(!data.contains_key(&format!("{name}_count17")));
        buffer_metrics("probe_args_example", &[7, 0, 0, 0], &mut data);
        assert_eq!(data["probe_args_example_x"], 7.);
        assert!(!data.contains_key("probe_args_example_z"));
        let mut cb = [0u8; 512];
        cb[504] = 1;
        cb[40] = 7;
        buffer_metrics("probe_gather_x_constants_in", &cb, &mut data);
        assert_eq!(data["probe_gather_x_constants_in_frame_parity"], 1.);
        assert_eq!(data["probe_gather_x_constants_in_checkerboard"], 1.);
        assert_eq!(data["probe_gather_x_constants_in_age_exponent"], 0.);
        assert_eq!(decode("fg_half_binding", 57, &[0, 128], None), 1.);
    }
    #[test]
    fn exact_program_owns_required_views_and_temporal_scales() {
        assert_eq!(pinned_entries("8cb27ccf2d50c606"), &[10, 11, 12, 13, 14]);
        assert!(pinned_entries("17e736204a05a105").is_empty());
        let mut bytes = [0u8; 544];
        let mut data = BTreeMap::new();
        bytes[488..492].copy_from_slice(&0.625f32.to_le_bytes());
        bytes[140..144].copy_from_slice(&f32::NAN.to_le_bytes());
        buffer_metrics("probe_temporal_x_constants_in", &bytes, &mut data);
        assert_eq!(
            data["probe_temporal_x_constants_in_spec_history_scale"],
            0.625
        );
        assert_eq!(
            data["probe_temporal_x_constants_in_normal_rejection_invalid"],
            1.
        );
    }

    #[test]
    fn records_change_with_constant_occupancy() {
        assert_eq!(
            format!("{:?}", RayRecords(vec![[1234, 22, 44]])),
            "record_count(1)"
        );
        assert_eq!(
            record_changes(&[[1, 2, 3], [2, 3, 4]], &[[1, 3, 3], [2, 3, 4]]),
            Some([2, 1, 0, 1, 0])
        );
        assert_eq!(record_changes(&[], &[[1, 2, 3]]), None);
    }
    #[test]
    fn shadow_pair_detection() {
        let prev = ShadowPairs(vec![[0, 0]; 32]);
        for (pair, result) in [
            ([1, 0], true),
            ([0, 1], true),
            ([1, 1], false),
            ([0, 0], false),
        ] {
            assert_eq!(
                asymmetric_updates(&prev, &ShadowPairs(vec![pair; 32]))
                    .unwrap()
                    .2,
                result
            );
        }
        assert!(asymmetric_updates(&prev, &ShadowPairs::default()).is_none());
    }
    #[test]
    fn light_signatures_preserve_position() {
        let a = fingerprint(&[0, 1, 0, 1]);
        assert_ne!(a, fingerprint(&[1, 0, 1, 0]));
        assert_eq!(a, fingerprint(&[0, 1, 0, 1]));
    }
    #[test]
    fn hit_channel_is_not_luminance() {
        assert_eq!(decode("spatial_mask_bit2", 42, &[4, 0, 0, 0], None), 1.);
        assert_eq!(decode("spatial_mask_bit2", 42, &[3, 0, 0, 0], None), 0.);
        assert_eq!(
            decode(
                "reflection_spatial_test_hit_x",
                10,
                &[0, 60, 0, 0, 0, 0, 0, 0],
                None
            ),
            1.
        );
    }
    #[test]
    fn packed_reflection_light() {
        assert!(readable(224));
        assert!(!readable(32));
        assert!(!readable(8));
        assert_eq!(signal(42, 67, false, false), "_rgb9e5");
        assert_eq!(signal(42, 42, true, true), "_rgb9e5");
        assert_eq!(signal(42, 42, true, false), "_uint_occupancy");
        assert_eq!(signal(42, 42, false, true), "_uint_occupancy");
        let p = ((16u32 << 27) | 256).to_le_bytes();
        assert!((decode("reflection_resolve_rgb9e5_out", 42, &p, None) - 0.2126).abs() < 0.0001);
    }
    #[test]
    fn gather_decode() {
        assert_eq!(gather_role(0, 79, false), Some("fg_atlas"));
        assert_eq!(gather_role(1, 79, false), None);
        assert_eq!(gather_role(1, 15, true), Some("fg_packed"));
        assert_eq!(decode("fg_no_reservoir_", 62, &[128], None), 1.);
        assert_eq!(decode("fg_no_reservoir_", 62, &[127], None), 0.);
        let white = (16u32 << 27) | (256 << 18) | (256 << 9) | 256;
        assert!((decode("fg_packed_", 42, &white.to_le_bytes(), None) - 1.).abs() < 1e-5);
    }
    use super::*;
    #[test]
    fn packed_values_with_equal_occupancy_have_distinct_fingerprints() {
        assert_ne!(fingerprint(&[1, 0, 1, 0]), fingerprint(&[1, 0, 2, 0]));
        assert!(screen_samples("probe_temporal_hash_t1+15_fmt26_in"));
        assert!(!screen_samples("probe_temporal_hash_t1+150_fmt26_in"));
    }
    #[test]
    fn rejects_menu_between_anchors_motion_and_gaps() {
        let mut h = History::default();
        for n in 1..=9 {
            h.frames.entry(n).or_default().picture = Some(0.3);
        }
        assert_eq!(filter(&h, 5, 4, 0.0), None);
        assert_eq!(filter(&h, 5, 4, 0.4), Some(1));
        h.frames.get_mut(&3).unwrap().ui = Some("map");
        assert_eq!(filter(&h, 5, 4, 0.), Some(0));
        h.frames.remove(&3);
        assert_eq!(filter(&h, 5, 4, 0.), Some(2));
    }
    #[test]
    fn signatures_require_matching_inputs() {
        let mut h = History::default();
        for (n, v) in [(1, 0.5), (2, 0.1), (3, 0.5)] {
            h.frames
                .entry(n)
                .or_default()
                .values
                .insert("fsr_out".into(), v);
        }
        assert_eq!(hint(&compare(&h, 1, 2, 3), false, false), "unresolved");
        for r in h.frames.values_mut() {
            r.values.insert("fsr_in".into(), 0.75);
        }
        let d = compare(&h, 1, 2, 3);
        assert!(hint(&d, false, false).starts_with("FSR output"));
        assert_eq!(hint(&d, true, false), "motion detected");
        assert_eq!(hint(&d, false, true), "FSR reset in window");
        assert_eq!(change(0.1, 0.6, 0.7), None);
    }
    #[test]
    fn pixel_units() {
        assert_eq!(pixel(42, &0x55555555u32.to_le_bytes(), None), 0.5);
        assert_eq!(pixel(41, &0.75f32.to_le_bytes(), None), 0.75);
        assert_eq!(pixel(34, &[0, 60, 0, 60], Some([3., 4.])), 5.);
        let white = (960u32 | (960 << 11) | (480 << 22)).to_le_bytes();
        assert!((pixel(26, &white, None) - 1.).abs() < 0.0001);
        assert_eq!(mean([1., f32::NAN, 3.].into_iter()), Some(2.));
    }
}
