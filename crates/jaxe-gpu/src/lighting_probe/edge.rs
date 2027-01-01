//! Opt-in tests for short-lived outlines. Copy four small 2-D neighborhoods
//! while each source is already readable. Keep pixels in RAM only. A trail
//! candidate is an old edge visible in a stage's output on now-flat input.
//! This is an association, not proof of bad history (especially on glossy surfaces).
use super::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

const N: usize = 64;
const CENTERS: [[u32; 2]; 4] = [[2, 4], [4, 4], [6, 4], [4, 2]];
const LEN: usize = CENTERS.len() * N * N;
const PITCH: usize = N * 8;
const _: () = assert!(PITCH % 256 == 0 && LEN * 8 <= SIZE);
const LAG: u64 = 18;

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_LIGHTING_EDGES").as_deref() == Ok("1"))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Pass {
    GiIn,
    GiOut,
    GiDepth,
    GiVector,
    ReflectionIn,
    ReflectionOut,
    FsrIn,
    FsrOut,
    Motion,
    Depth,
    Reactive,
    Transparency,
}
use Pass::*;

fn pass(name: &str) -> Option<Pass> {
    match name {
        "fsr_in" => Some(FsrIn),
        "fsr_out" => Some(FsrOut),
        "motion_px" => Some(Motion),
        _ => {
            let (prefix, _) = name.split_once("_fmt")?;
            let out = name.ends_with("_out");
            if !out && !name.ends_with("_in") {
                return None;
            }
            match (prefix, out) {
                ("probe_temporal_34fb51b8a0312e82_t1+15", false) => Some(GiIn),
                (
                    "probe_temporal_34fb51b8a0312e82_t1+22"
                    | "probe_temporal_34fb51b8a0312e82_t1+23",
                    true,
                ) => Some(GiOut),
                ("probe_temporal_34fb51b8a0312e82_t1+16", true) => Some(GiDepth),
                ("probe_temporal_34fb51b8a0312e82_t0+65", false) => Some(GiVector),
                ("reflection_resolve_71883e40620a567a_t1+13", false) => Some(ReflectionIn),
                ("reflection_resolve_71883e40620a567a_t1+16", true) => Some(ReflectionOut),
                _ => None,
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Region {
    pass: Pass,
    size: [u32; 2],
}
fn origin(size: [u32; 2], tile: usize) -> [u32; 2] {
    std::array::from_fn(|i| {
        (size[i] * CENTERS[tile][i] / 8)
            .saturating_sub(N as u32 / 2)
            .min(size[i] - N as u32)
    })
}

fn reject(p: Pass, why: &'static str) {
    *lock(&REJECTIONS)
        .entry((format!("edge_{p:?}"), why))
        .or_default() += 1;
}

// Optional masks can legitimately be absent. Never request a partial copy
// from a depth-stencil allocation. Signed GI linear depth remains available.
pub(super) fn auxiliary(list: &HostList, host: &[Option<&ID3D12Resource>], size: [u32; 2]) {
    for (i, p) in [(1, Depth), (4, Reactive), (5, Transparency)] {
        let Some(tex) = host[i] else {
            reject(p, "unbound");
            continue;
        };
        // SAFETY: FSR holds these resources for this dispatch.
        let d = unsafe { tex.GetDesc() };
        if d.Flags.0 & 2 != 0
            || d.SampleDesc.Count != 1
            || d.DepthOrArraySize != 1
            || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
            || d.Width < u64::from(size[0])
            || d.Height < size[1]
        {
            reject(p, "unsupported layout");
            continue;
        }
        let format = d.Format.0;
        if !(if p == Depth {
            matches!(format, 41 | 54 | 56)
        } else {
            matches!(format, 61 | 54 | 56 | 41 | 28)
        }) {
            reject(p, "unsupported format");
            continue;
        }
        copy(list, tex, Region { pass: p, size }, d.Format, None);
    }
}

pub(super) fn sample(
    list: &HostList,
    tex: &ID3D12Resource,
    name: &str,
    d: &D3D12_RESOURCE_DESC,
    size: [u32; 2],
    motion: Option<[f32; 2]>,
) {
    let Some(p) = pass(name) else { return };
    if (d.Format.0 == 42 && !name.contains("_rgb9e5") && !name.contains("_t1+23_"))
        || (matches!(p, GiVector | Motion) && !matches!(d.Format.0, 16 | 34))
    {
        reject(p, "unsupported encoding");
        return;
    }
    copy(list, tex, Region { pass: p, size }, d.Format, motion);
}

fn copy(
    list: &HostList,
    tex: &ID3D12Resource,
    r: Region,
    fmt: DXGI_FORMAT,
    motion: Option<[f32; 2]>,
) {
    let Some(bytes) = bpp(fmt.0 as u32) else {
        reject(r.pass, "unknown stride");
        return;
    };
    if r.size.iter().any(|&v| v < N as u32) || bytes * N > PITCH {
        reject(r.pass, "extent");
        return;
    }
    let Some(buffer) = EDGE_POOL.take(EDGE_LIMIT, None) else {
        reject(r.pass, "pool");
        return;
    };
    for tile in 0..CENTERS.len() {
        let [left, top] = origin(r.size, tile);
        let rect = D3D12_BOX {
            left,
            top,
            front: 0,
            right: left + N as u32,
            bottom: top + N as u32,
            back: 1,
        };
        copy_region(
            &list.list,
            tex,
            &buffer,
            fmt,
            0,
            rect,
            (tile * N * PITCH) as u64,
            PITCH as u32,
        );
    }
    list.lighting_probe(Probe(Some(Sample {
        region: Some(super::Region::Edge(r)),
        buffer,
        frame: 0,
        name: format!("edge_{:?}", r.pass),
        format: fmt.0 as u32,
        width: N,
        rows: N,
        depth: 1,
        bpp: bytes,
        motion,
    })));
}

struct Plane {
    size: [u32; 2],
    x: Vec<f32>,
    y: Vec<f32>,
    scale: Option<[f32; 2]>,
}
impl Plane {
    fn at(&self, i: usize) -> f32 {
        self.x[i]
    }
    fn vector(&self, i: usize) -> [f32; 2] {
        [self.x[i], self.y[i]]
    }
    fn read(item: &Sample, r: Region) -> Option<Self> {
        let mut ptr = std::ptr::null_mut();
        let vector = matches!(r.pass, Motion | GiVector);
        let mut x = Vec::with_capacity(LEN);
        let mut y = Vec::with_capacity(if vector { LEN } else { 0 });
        // SAFETY: the command list retired, each padded row belongs to this
        // readback and only its N copied pixels are accessed.
        unsafe {
            item.buffer
                .Map(
                    0,
                    Some(&D3D12_RANGE {
                        Begin: 0,
                        End: LEN * 8,
                    }),
                    Some(&mut ptr),
                )
                .ok()?;
            if ptr.is_null() {
                return None;
            }
            for row in 0..N * CENTERS.len() {
                let bytes =
                    std::slice::from_raw_parts(ptr.cast::<u8>().add(row * PITCH), N * item.bpp);
                for p in bytes.chunks_exact(item.bpp) {
                    if vector {
                        let v = vector_xy(item.format, p);
                        x.push(v[0]);
                        y.push(v[1]);
                    } else if item.format == 28 && matches!(r.pass, Reactive | Transparency) {
                        x.push(f32::from(p[0]) / 255.);
                    } else {
                        x.push(decode("edge_rgb9e5", item.format, p, None));
                    }
                }
            }
            item.buffer
                .Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        }
        Some(Self {
            size: r.size,
            x,
            y,
            scale: item.motion,
        })
    }
}
fn vector_xy(format: u32, p: &[u8]) -> [f32; 2] {
    std::array::from_fn(|i| {
        if format == 34 {
            crate::flash::half(u16::from_le_bytes([p[i * 2], p[i * 2 + 1]]))
        } else {
            f32::from_le_bytes(p[i * 4..i * 4 + 4].try_into().unwrap())
        }
    })
}

#[derive(Default)]
pub(super) struct Capture(BTreeMap<Pass, Option<Plane>>);
impl std::fmt::Debug for Capture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}
impl Capture {
    fn get(&self, p: Pass) -> Option<&Plane> {
        self.0.get(&p)?.as_ref()
    }
    fn same(&self, p: Pass, size: [u32; 2]) -> Option<&Plane> {
        self.get(p).filter(|v| v.size == size)
    }
    fn insert(&mut self, p: Pass, data: Plane) {
        // Overlapping lists/duplicate passes cannot be paired unambiguously.
        match self.0.entry(p) {
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(Some(data));
            }
            std::collections::btree_map::Entry::Occupied(mut e) => {
                e.insert(None);
            }
        }
    }
}
pub(super) fn retire(now: u64, item: &Sample, r: Region) {
    if now.saturating_sub(item.frame) > LAG {
        reject(r.pass, "late");
        return;
    }
    let Some(data) = Plane::read(item, r) else {
        reject(r.pass, "map");
        return;
    };
    history(|h| {
        if item.frame > h.edge_scan.through {
            h.frames
                .entry(item.frame)
                .or_default()
                .edges
                .insert(r.pass, data);
        } else {
            reject(r.pass, "late");
        }
    });
}

#[derive(Default)]
pub(super) struct Scan {
    through: u64,
    previous: Option<Snapshot>,
}
struct Snapshot {
    frame: u64,
    data: Capture,
    reset: bool,
    ui: bool,
    luma: Option<f32>,
    reuse: Option<f32>,
    motion: Option<f32>,
    pre: Option<f32>,
}
impl Snapshot {
    fn take(frame: u64, r: &mut Frame) -> Self {
        Self {
            frame,
            data: std::mem::take(&mut r.edges),
            reset: r.reset,
            ui: r.ui.is_some(),
            luma: r.values.get("fsr_in").copied(),
            reuse: stats::reuse(r),
            motion: r.values.get("motion_px").copied(),
            pre: r.pre_exposure,
        }
    }
    fn follows(&self, old: &Self) -> bool {
        self.frame == old.frame + 1
            && !self.reset
            && !old.reset
            && !self.ui
            && !old.ui
            && matches!((self.pre,old.pre),(Some(a),Some(b)) if a.is_finite() && b.is_finite() && b>0. && (a/b-1.).abs()<0.02)
            && self
                .data
                .get(FsrIn)
                .zip(old.data.get(FsrIn))
                .is_some_and(|(a, b)| a.size == b.size)
            && self
                .data
                .get(FsrOut)
                .zip(old.data.get(FsrOut))
                .is_some_and(|(a, b)| a.size == b.size)
    }
}
pub(super) fn inspect(now: u64) {
    if !enabled() {
        return;
    }
    let end = now.saturating_sub(LAG);
    // Keep pixel processing out of the global history mutex. The poller
    // serializes retirement. Only one preceding frame survives each scan.
    let pending = history(|h| {
        let scan = &mut h.edge_scan;
        if scan.through >= end {
            return None;
        }
        let mut batch = Vec::new();
        for (&id, r) in h.frames.range_mut(scan.through + 1..=end) {
            if !r.edges.0.is_empty() {
                batch.push(Snapshot::take(id, r))
            }
        }
        scan.through = end;
        Some((scan.previous.take(), batch))
    });
    let Some((mut prev, batch)) = pending else {
        return;
    };
    for frame in batch {
        if let Some(old) = prev.as_ref().filter(|v| frame.follows(v)) {
            analyze(old, &frame);
        } else {
            SKIPS.fetch_add(1, Relaxed);
        }
        prev = Some(frame);
    }
    history(|h| {
        if h.edge_scan.through == end {
            h.edge_scan.previous = prev
        }
    });
}

static PAIRS: AtomicU64 = AtomicU64::new(0);
static SKIPS: AtomicU64 = AtomicU64::new(0);
static MOVING: AtomicU64 = AtomicU64::new(0);
static EVENTS: AtomicU64 = AtomicU64::new(0);
static COVER: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];
pub(super) fn report() {
    if !enabled() {
        return;
    }
    let pairs = PAIRS.swap(0, Relaxed);
    let skipped = SKIPS.swap(0, Relaxed);
    if pairs + skipped == 0 {
        return;
    }
    let [
        gi_in,
        gi_out,
        linear_depth,
        gi_mv,
        reflection_in,
        reflection_out,
        fsr_in,
        fsr_out,
        mv,
        fsr_depth,
        reactive,
        transparency,
    ] = COVER.each_ref().map(|n| n.swap(0, Relaxed));
    tracing::info!(
        pairs,
        skipped,
        moving = MOVING.swap(0, Relaxed),
        candidates = EVENTS.swap(0, Relaxed),
        gi_in,
        gi_out,
        linear_depth,
        gi_mv,
        reflection_in,
        reflection_out,
        fsr_in,
        fsr_out,
        mv,
        fsr_depth,
        reactive,
        transparency,
        "AMD edges: paired frame coverage"
    );
}

fn remap(i: usize, src: [u32; 2], dst: [u32; 2]) -> Option<usize> {
    if src == dst {
        return Some(i);
    }
    let tile = i / (N * N);
    let a = origin(src, tile);
    let b = origin(dst, tile);
    let mut at = tile * N * N;
    for (axis, step) in [1, N].into_iter().enumerate() {
        let u = a[axis] + ((i / step) % N) as u32;
        let v = (2 * u + 1) * dst[axis] / (2 * src[axis]);
        let n = v.checked_sub(b[axis])? as usize;
        if n >= N {
            return None;
        }
        at += n * step;
    }
    Some(at)
}
fn local(i: usize, dx: f32, dy: f32) -> Option<usize> {
    let x = (i % N) as f32 + dx.round();
    let y = (i / N % N) as f32 + dy.round();
    if !(0.0..N as f32).contains(&x) || !(0.0..N as f32).contains(&y) {
        return None;
    }
    Some(i / (N * N) * N * N + y as usize * N + x as usize)
}

#[derive(Default, Debug)]
struct Counts {
    eligible: u32,
    bright: u32,
    dark: u32,
    revealed: u32,
    checked_depth: u32,
    depth_mismatch: u32,
    mask_samples: u32,
    reactive: u32,
    transparency: u32,
}
impl Counts {
    fn hits(&self) -> u32 {
        self.bright + self.dark
    }
    fn candidate(&self) -> bool {
        self.hits() >= 8 && self.hits() * 10 >= self.eligible
    }
}
struct Context<'a> {
    mv: &'a Plane,
    scale: [f32; 2],
    z: Option<&'a Plane>,
    old_z: Option<&'a Plane>,
    reactive: Option<&'a Plane>,
    transparency: Option<&'a Plane>,
}
impl Context<'_> {
    fn delta(&self, i: usize) -> [f32; 2] {
        let [x, y] = self.mv.vector(i);
        [x * self.scale[0], y * self.scale[1]]
    }
    fn count(&self, c: &mut Counts, i: usize, dx: f32, dy: f32) {
        if let (Some(a), Some(b)) = (self.old_z, self.z) {
            let z = b.at(i).abs();
            let prev = a.at(i).abs();
            if z.is_finite() && z > 0. && prev.is_finite() && prev > 0. && z > prev * 1.1 {
                c.revealed += 1;
            }
            if let Some(j) = local(i, dx, dy) {
                let oz = a.at(j).abs();
                if z.is_finite() && z > 0. && oz.is_finite() && oz > 0. {
                    c.checked_depth += 1;
                    c.depth_mismatch += u32::from((oz - z).abs() > z * 0.1);
                }
            }
        }
        if let (Some(a), Some(b)) = (self.reactive, self.transparency) {
            if a.at(i).is_finite() && b.at(i).is_finite() {
                c.mask_samples += 1;
                c.reactive += u32::from(a.at(i) > 0.1);
                c.transparency += u32::from(b.at(i) > 0.1);
            }
        }
    }
}

fn stage(
    old: &Capture,
    cur: &Capture,
    ctx: &Context<'_>,
    input: Pass,
    output: Pass,
) -> Option<Counts> {
    let size = ctx.mv.size;
    let a = old.same(input, size)?;
    let b = cur.same(input, size)?;
    let out = cur.get(output)?;
    if output != FsrOut && out.size != size {
        return None;
    }
    let mut c = Counts::default();
    for i in 0..LEN {
        // Require an old contrast edge and a flat current neighborhood.
        // A uniform brightness change alone must never pass this test.
        let x = i % N;
        let y = i / N % N;
        if x < 2 || y < 2 || x >= N - 2 || y >= N - 2 {
            continue;
        }
        let before = a.at(i);
        let now = b.at(i);
        let diff = before - now;
        let contrast = diff.abs();
        if !diff.is_finite() || before < 0. || now < 0. || contrast < 0.01 + 0.3 * before.max(now) {
            continue;
        }
        let [dx, dy] = ctx.delta(i);
        if !dx.is_finite() || !dy.is_finite() || dx * dx + dy * dy < 4. {
            continue;
        }
        let near = [
            i - 2,
            i + 2,
            i - 2 * N,
            i + 2 * N,
            i - 1,
            i + 1,
            i - N,
            i + N,
        ];
        if !near
            .iter()
            .any(|&j| a.at(j).is_finite() && (a.at(j) - before).abs() > contrast * 0.4)
            || !near
                .iter()
                .all(|&j| (b.at(j) - now).abs() < contrast * 0.12)
        {
            continue;
        }
        let Some(j) = remap(i, size, out.size) else {
            continue;
        };
        let v = out.at(j);
        if !v.is_finite() || v < 0. {
            continue;
        }
        c.eligible += 1;
        let residual = (v - now) / diff;
        if !(0.18..=1.1).contains(&residual) {
            continue;
        }
        if diff > 0. {
            c.bright += 1
        } else {
            c.dark += 1
        }
        ctx.count(&mut c, i, dx, dy);
    }
    Some(c)
}
fn analyze(old: &Snapshot, cur: &Snapshot) {
    for (&pass, plane) in &cur.data.0 {
        if plane.is_some() {
            COVER[pass as usize].fetch_add(1, Relaxed);
        }
    }
    PAIRS.fetch_add(1, Relaxed);
    let Some(mv) = cur.data.get(Motion) else {
        return;
    };
    let size = mv.size;
    let Some(scale) = mv.scale else { return };
    let ctx = Context {
        mv,
        scale,
        z: cur.data.same(GiDepth, size),
        old_z: old.data.same(GiDepth, size),
        reactive: cur.data.same(Reactive, size),
        transparency: cur.data.same(Transparency, size),
    };
    let gi_mv = cur.data.same(GiVector, size);
    let depth = cur.data.same(Depth, size);
    let (mut moving, mut invalid_mv, mut vector_diff, mut bad_depth, mut masked, mut transparent) =
        (0u32, 0u32, 0u32, 0u32, 0u32, 0u32);
    for i in 0..LEN {
        let [x, y] = ctx.delta(i);
        if !x.is_finite() || !y.is_finite() {
            invalid_mv += 1;
            continue;
        }
        if x * x + y * y >= 4. {
            moving += 1;
        }
        if let Some(g) = gi_mv {
            let [u, v] = g.vector(i);
            vector_diff += u32::from(
                !u.is_finite()
                    || !v.is_finite()
                    || (x - u * scale[0]).abs() > 1.
                    || (y - v * scale[1]).abs() > 1.,
            );
        }
        if let Some(d) = depth {
            bad_depth += u32::from(!d.at(i).is_finite());
        }
        if let Some(m) = ctx.reactive {
            masked += u32::from(m.at(i) > 0.1);
        }
        if let Some(m) = ctx.transparency {
            transparent += u32::from(m.at(i) > 0.1);
        }
    }
    let drop = old
        .luma
        .zip(cur.luma)
        .filter(|(a, _)| *a > 0.001)
        .map(|(a, b)| 1. - b / a);
    let dip = drop.is_some_and(|d| d >= 0.25);
    if moving >= 32 {
        MOVING.fetch_add(1, Relaxed);
    } else if !dip && invalid_mv == 0 {
        return;
    }
    let gi = stage(&old.data, &cur.data, &ctx, GiIn, GiOut);
    let reflection = stage(&old.data, &cur.data, &ctx, ReflectionIn, ReflectionOut);
    let fsr = stage(&old.data, &cur.data, &ctx, FsrIn, FsrOut);
    let candidate = [&gi, &reflection, &fsr]
        .into_iter()
        .flatten()
        .any(Counts::candidate);
    if candidate {
        EVENTS.fetch_add(1, Relaxed);
    }
    if candidate
        || dip
        || invalid_mv > 0
        || cur.frame % 30 == 0
        || cur.reuse.is_some_and(|v| v < 0.35)
    {
        tracing::info!(frame=cur.frame,candidate,dip,?drop,fsr_in=?cur.luma,gi_reuse=?cur.reuse,motion=?cur.motion,
            moving,invalid_mv,?scale,gi_vector_diff= ?gi_mv.map(|_|vector_diff),
            invalid_fsr_depth=?depth.map(|_|bad_depth),reactive=?ctx.reactive.map(|_|masked),transparency=?ctx.transparency.map(|_|transparent),
            ?gi,?reflection,?fsr,"AMD edges: old-edge residuals");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SZ: [u32; 2] = [1968, 1104];

    fn plane(value: f32) -> Plane {
        Plane {
            size: SZ,
            x: vec![value; LEN],
            y: Vec::new(),
            scale: None,
        }
    }
    fn snapshot(n: u64) -> Snapshot {
        let mut data = Capture::default();
        for p in [FsrIn, FsrOut] {
            data.insert(p, plane(0.1));
        }
        Snapshot {
            frame: n,
            data,
            reset: false,
            ui: false,
            luma: Some(0.1),
            reuse: None,
            motion: None,
            pre: Some(1.),
        }
    }
    #[test]
    fn actual_bindings_exclude_prior_contents() {
        assert_eq!(
            pass("probe_temporal_34fb51b8a0312e82_t1+15_fmt42_1968x1104_view67_rgb9e5_mip0_in"),
            Some(GiIn)
        );
        assert_eq!(
            pass("probe_temporal_34fb51b8a0312e82_t1+22_fmt42_1968x1104_view42_rgb9e5_mip0_before"),
            None
        );
        assert_eq!(
            pass("probe_temporal_34fb51b8a0312e82_t1+22_fmt42_1968x1104_view42_rgb9e5_mip0_out"),
            Some(GiOut)
        );
        assert_eq!(
            pass("reflection_resolve_71883e40620a567a_t1+13_fmt26_1968x1104_view26_in"),
            Some(ReflectionIn)
        );
        assert_eq!(
            pass("reflection_resolve_71883e40620a567a_t1+16_fmt42_1968x1104_view42_rgb9e5_out"),
            Some(ReflectionOut)
        );
    }

    #[test]
    fn rejects_gaps_resets_resizes_and_ambiguous_dispatches() {
        let a = snapshot(100);
        let mut b = snapshot(101);
        assert!(b.follows(&a));
        b.frame = 102;
        assert!(!b.follows(&a));
        b.frame = 101;
        b.ui = true;
        assert!(!b.follows(&a));
        b.ui = false;
        b.reset = true;
        assert!(!b.follows(&a));
        b.reset = false;
        b.pre = Some(0.2);
        assert!(!b.follows(&a));
        b.pre = Some(1.);
        b.data.0.get_mut(&FsrOut).unwrap().as_mut().unwrap().size = [2560, 1440];
        assert!(!b.follows(&a));
        b.data.insert(FsrIn, plane(1.));
        assert!(b.data.get(FsrIn).is_none());
    }
    #[test]
    fn mapped_centers_and_bounds() {
        for t in 0..4 {
            let i = t * N * N + 32 * N + 32;
            assert_eq!(remap(i, SZ, [2560, 1440]), Some(i));
            assert_eq!(remap(t * N * N, SZ, [2560, 1440]), None);
            assert_eq!(local(i, -1., 2.), Some(i + N * 2 - 1));
            assert_eq!(local(i, 32., 0.), None);
            assert_eq!(local(i, 0., f32::NAN), None);
        }
        assert_eq!(vector_xy(34, &[0, 60, 0, 188]), [1., -1.]);
        assert_eq!(vector_xy(16, &[0, 0, 128, 63, 0, 0, 128, 191]), [1., -1.]);
    }

    fn scan(before: f32, now: f32, after: f32, movement: f32, has_edge: bool) -> Counts {
        let mut a = Capture::default();
        let mut b = Capture::default();
        let mut old = plane(if has_edge { now } else { before });
        let mut out = plane(now);
        for row in 0..N {
            old.x[row * N + 32] = before;
            out.x[row * N + 32] = after;
        }
        a.insert(GiIn, old);
        b.insert(GiIn, plane(now));
        b.insert(GiOut, out);
        let mut mv = plane(movement);
        mv.y = vec![0.; LEN];
        let z = plane(10.);
        let prev = plane(2.);
        let mask = plane(1.);
        let ctx = Context {
            mv: &mv,
            scale: [1., 1.],
            z: Some(&z),
            old_z: Some(&prev),
            reactive: Some(&mask),
            transparency: Some(&mask),
        };
        stage(&a, &b, &ctx, GiIn, GiOut).unwrap()
    }
    #[test]
    fn identifies_either_trail_polarity_on_a_revealed_surface() {
        let c = scan(1., 0.1, 0.5, 8., true);
        assert!(c.candidate());
        assert_eq!(c.bright, 60);
        assert_eq!(
            (c.dark, c.revealed, c.checked_depth, c.depth_mismatch),
            (0, 60, 60, 60)
        );
        assert_eq!((c.reactive, c.transparency), (60, 60));
        let c = scan(0.1, 1., 0.5, -50., true);
        assert!(c.candidate());
        assert_eq!((c.bright, c.dark, c.checked_depth), (0, 60, 0));
    }
    #[test]
    fn no_false_alarm_for_current_output_uniform_dip_or_still_camera() {
        for c in [
            scan(1., 0.1, 0.1, 8., true),
            scan(1., 0.1, 0.5, 8., false),
            scan(1., 0.1, 0.5, 0., true),
            scan(1., 0.1, 0.5, f32::NAN, true),
        ] {
            assert_eq!(c.hits(), 0);
            assert!(!c.candidate());
        }
    }
}
