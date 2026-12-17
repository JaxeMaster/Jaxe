//! Frame warp (`JAXE_FRAME_WARP=1`): the idea of NVIDIA's Reflex 2 Frame Warp, on any card. When the frame
//! is put on screen, the scene plane is turned by the mouse movement the title has not read yet (it reaches
//! the picture one frame later otherwise), so a turn shows a frame sooner. NVIDIA's own runtime
//! (`nvngx_latewarp.dll`) is CUDA only; this is a plain D3D12 pixel-shader lookup in the present pass
//! (`planes.rs`).
//!
//! Rotation only, no depth: a turn of the camera moves every point of the picture the same way whatever its
//! distance, so it is exact for turns; the camera's own movement is not predicted. The interface plane is
//! not warped. The strip a turn uncovers at an edge repeats the edge's pixels (the sampler clamps).
//!
//! Where the mouse movement comes from: `jaxe-hle` gives [`set_pending_source`] a function that returns the
//! mouse movement not yet read by the title's look code, as the radians it will turn the camera by (yaw
//! right, pitch up). Nothing moved (menus, cutscenes, a pad): no warp.
//!
//! The field of view is not read from the title here: a wide one is assumed (`JAXE_FRAME_WARP_FOV`,
//! vertical degrees, 70 by default). A narrower real one (aiming) makes the warp smaller than the turn,
//! never larger or the wrong way.

use std::sync::OnceLock;

/// Mouse movement not yet read by the title: (yaw right, pitch up), radians.
static PENDING: OnceLock<fn() -> (f32, f32)> = OnceLock::new();

/// The last turn the present applied, degrees (f32 bits), and when (ms since start): the F9 panel's row.
static LAST_TURN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static LAST_AT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn now_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// F9 panel: `None` when frame warp is off; else the largest turn applied in the last half second, degrees.
pub(crate) fn status() -> Option<f32> {
    if !on() {
        return None;
    }
    let recent = now_ms().saturating_sub(LAST_AT_MS.load(std::sync::atomic::Ordering::Relaxed)) < 500;
    Some(if recent { f32::from_bits(LAST_TURN.load(std::sync::atomic::Ordering::Relaxed)) } else { 0.0 })
}

/// A number from the environment, within `range`, else `default`.
fn env_f32(name: &str, range: std::ops::RangeInclusive<f32>, default: f32) -> f32 {
    std::env::var(name).ok().and_then(|v| v.trim().trim_end_matches('%').parse::<f32>().ok()).filter(|v| range.contains(v)).unwrap_or(default)
}

/// Largest warp, radians (`JAXE_FRAME_WARP_MAX_DEG`, default 6): a bigger pending turn is a jump not to show.
fn max_turn() -> f32 {
    static V: OnceLock<f32> = OnceLock::new();
    *V.get_or_init(|| env_f32("JAXE_FRAME_WARP_MAX_DEG", 0.5..=20.0, 6.0).to_radians())
}

/// Share of the pending turn shown (`JAXE_FRAME_WARP_STRENGTH`, percent, default 100): lower keeps the edges calmer.
fn strength() -> f32 {
    static V: OnceLock<f32> = OnceLock::new();
    *V.get_or_init(|| env_f32("JAXE_FRAME_WARP_STRENGTH", 10.0..=150.0, 100.0) / 100.0)
}

/// Zoom into the picture by this share (`JAXE_FRAME_WARP_OVERSCAN`, percent, default 0) so a turn's uncovered strip
/// stays off screen.
/// `JAXE_FRAME_WARP_NO_EDGES=0` lets a turn uncover the edge (filled by the edge mode); default: never.
fn no_edges() -> bool {
    static V: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| !std::env::var("JAXE_FRAME_WARP_NO_EDGES").is_ok_and(|v| matches!(v.trim(), "0" | "off")))
}

fn overscan() -> f32 {
    static V: OnceLock<f32> = OnceLock::new();
    *V.get_or_init(|| env_f32("JAXE_FRAME_WARP_OVERSCAN", 0.0..=15.0, 0.0) / 100.0)
}

/// The warped picture's lookup (`JAXE_FRAME_WARP_FILTER`): a 5-tap Catmull-Rom by default (sharp, as AMDNR's
/// frame warp does it), `bilinear` for the single tap of before (softer, a little cheaper).
fn sharp() -> bool {
    static V: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| !std::env::var("JAXE_FRAME_WARP_FILTER").is_ok_and(|v| v.trim().eq_ignore_ascii_case("bilinear")))
}

/// What fills a turn's uncovered strip (`JAXE_FRAME_WARP_EDGE`): 0 stretch the edge (default), 1 mirror, 2 black,
/// 3 fade to black.
fn edge_mode() -> u32 {
    static V: OnceLock<u32> = OnceLock::new();
    *V.get_or_init(|| match std::env::var("JAXE_FRAME_WARP_EDGE").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "1" | "mirror" => 1,
        "2" | "black" => 2,
        "3" | "fade" => 3,
        "4" | "inpaint" => 4,
        _ => 0,
    })
}

/// When the mouse movement the last warp used was read (ns since start; 0: none waiting), and how long from
/// then to the Present call (ms, f32 bits): the F9 panel's turn latency.
static SAMPLED_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TURN_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn now_ns() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
}

/// Called right after the swap chain's Present: the time from the warp's mouse reading to it.
pub(crate) fn presented() {
    let at = SAMPLED_NS.swap(0, std::sync::atomic::Ordering::Relaxed);
    if at != 0 {
        let ms = now_ns().saturating_sub(at) as f32 / 1e6;
        TURN_MS.store(ms.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
}

/// F9 panel: milliseconds from the mouse reading the warp showed to the Present call (the camera turn's own
/// delay before the display; the frame's render time is not in it).
pub(crate) fn turn_ms() -> f32 {
    f32::from_bits(TURN_MS.load(std::sync::atomic::Ordering::Relaxed))
}

/// The picture without the interface for the present being drawn (`crate::hudless`), set by the host around the
/// scene plane's draw: the warp turns it and keeps the interface (where the shown picture differs from it) still.
static HUD_FREE: std::sync::Mutex<Option<windows::Win32::Graphics::Direct3D12::ID3D12Resource>> =
    std::sync::Mutex::new(None);

pub(crate) fn set_hud_free(r: Option<windows::Win32::Graphics::Direct3D12::ID3D12Resource>) {
    *HUD_FREE.lock().unwrap_or_else(|e| e.into_inner()) = r;
}

pub(crate) fn hud_free() -> Option<windows::Win32::Graphics::Direct3D12::ID3D12Resource> {
    HUD_FREE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Gives the warp the title's pending mouse turn.
pub fn set_pending_source(source: fn() -> (f32, f32)) {
    let _ = PENDING.set(source);
}

/// The right stick as the host pad reads it now (x right, y up, -1..1), set by `jaxe-hle`'s pad reader.
static PAD_RIGHT: [std::sync::atomic::AtomicU32; 2] = [const { std::sync::atomic::AtomicU32::new(0) }; 2];
pub fn set_pad_right(x: f32, y: f32) {
    PAD_RIGHT[0].store(x.to_bits(), std::sync::atomic::Ordering::Relaxed);
    PAD_RIGHT[1].store(y.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// Controller turn speed at full stick, degrees per second (`JAXE_FRAME_WARP_PAD_DPS`, default 200; 0: no pad
/// warp). The title turns the camera from the stick once a frame; the warp shows the turn of the time from that
/// read to the present (one frame), so a stick turn reaches the screen a frame sooner, as a mouse turn does.
fn pad_dps() -> f32 {
    static V: OnceLock<f32> = OnceLock::new();
    *V.get_or_init(|| env_f32("JAXE_FRAME_WARP_PAD_DPS", 0.0..=720.0, 200.0))
}

/// Smoothing of the shown turn (`JAXE_FRAME_WARP_SMOOTH`, percent of the last frame's turn kept, default 35): calms
/// the shake from mouse reports arriving unevenly between frames.
fn smooth() -> f32 {
    static V: OnceLock<f32> = OnceLock::new();
    *V.get_or_init(|| env_f32("JAXE_FRAME_WARP_SMOOTH", 0.0..=90.0, 35.0) / 100.0)
}

/// The pad's pending turn: stick past its dead zone, times speed, times the last frame's time.
fn pad_turn() -> (f32, f32) {
    let dps = pad_dps();
    if dps <= 0.0 {
        return (0.0, 0.0);
    }
    let x = f32::from_bits(PAD_RIGHT[0].load(std::sync::atomic::Ordering::Relaxed));
    let y = f32::from_bits(PAD_RIGHT[1].load(std::sync::atomic::Ordering::Relaxed));
    let dz = |v: f32| if !v.is_finite() || v.abs() < 0.24 { 0.0 } else { (v.abs() - 0.24) / 0.76 * v.signum() };
    let (x, y) = (dz(x), dz(y));
    if x == 0.0 && y == 0.0 {
        return (0.0, 0.0);
    }
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = now_ns();
    let prev = LAST.swap(now, std::sync::atomic::Ordering::Relaxed);
    let dt = if prev == 0 { 0.016 } else { ((now - prev) as f32 / 1e9).clamp(0.004, 0.05) };
    let r = dps.to_radians() * dt;
    // Response curve close to the usual squared stick curve.
    (x * x.abs() * r, y * y.abs() * r)
}

/// Frame warp asked for (`JAXE_FRAME_WARP=1`).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_FRAME_WARP").is_ok_and(|v| matches!(v.trim(), "1" | "on"));
        tracing::info!(on, "frame warp: scene plane turned by the mouse movement not yet read (JAXE_FRAME_WARP)");
        on
    })
}

/// Whether this present warps: asked for, and no frame generation in the way (its frames are made
/// from the unwarped picture).
pub(crate) fn wanted() -> bool {
    on() && PENDING.get().is_some() && (!crate::xefg::on() || with_fg())
}

/// FSR frame generation's own copy of the scene is drawn turned (`dlssfg`): asked for with frame generation on.
pub(crate) fn wanted_for_generation() -> bool {
    on() && PENDING.get().is_some() && with_fg()
}

/// `JAXE_FRAME_WARP_WITH_FG=1`: warp with frame generation on too (testing: the generated frames then come from
/// warped pictures, so a turn may show seams between real and generated ones).
pub(crate) fn with_fg() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_FRAME_WARP_WITH_FG").is_ok_and(|v| v.trim() == "1"))
}

fn fov_tan_half() -> f32 {
    static T: OnceLock<f32> = OnceLock::new();
    *T.get_or_init(|| {
        let deg = std::env::var("JAXE_FRAME_WARP_FOV")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|d| (20.0..=120.0).contains(d))
            .unwrap_or(70.0);
        (deg.to_radians() * 0.5).tan()
    })
}

/// The rotation of the camera that sees the screen now, relative to the one the picture was drawn with,
/// as rows (its columns are the new camera's right, up and back in the old camera's space; camera space:
/// +x right, +y up, looking down -z).
fn rotation(yaw_right: f32, pitch_up: f32) -> [[f32; 3]; 3] {
    let (sy, cy) = yaw_right.sin_cos();
    let (sp, cp) = pitch_up.sin_cos();
    // Yaw about up, then pitch about the turned right axis: R = Ry * Rx.
    let ry = [[cy, 0.0, -sy], [0.0, 1.0, 0.0], [sy, 0.0, cy]];
    let rx = [[1.0, 0.0, 0.0], [0.0, cp, -sp], [0.0, sp, cp]];
    let mut r = [[0.0f32; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = (0..3).map(|k| ry[i][k] * rx[k][j]).sum();
        }
    }
    r
}

/// Largest yaw and pitch within `(yaw, pitch)` that keep all four zoomed
/// corners (`overscan`) inside the unwarped picture (no uncovered edge strip).
fn clamp_to_overscan(yaw: f32, pitch: f32, tx: f32, ty: f32, overscan: f32) -> (f32, f32) {
    let z = 1.0 / (1.0 + overscan);
    let cover = |t: f32| (t.atan() - (t * z).atan()).max(0.0);
    let (cx, cy) = (cover(tx), cover(ty));
    let (mut yaw, mut pitch) = (yaw.clamp(-cx, cx), pitch.clamp(-cy, cy));
    if yaw != 0.0 && pitch != 0.0 {
        // Combined yaw+pitch pushes the leading diagonal corner slightly past the
        // single-axis bound; shrink uniformly until all four zoomed corners stay in bounds.
        let fits = |y: f32, p: f32| {
            let r = rotation(y, p);
            for sx in [-1.0f32, 1.0] {
                for sy in [-1.0f32, 1.0] {
                    let d = [sx * z * tx, sy * z * ty, -1.0];
                    let o = [
                        r[0][0] * d[0] + r[0][1] * d[1] + r[0][2] * d[2],
                        r[1][0] * d[0] + r[1][1] * d[1] + r[1][2] * d[2],
                        r[2][0] * d[0] + r[2][1] * d[1] + r[2][2] * d[2],
                    ];
                    let nz = -o[2];
                    if nz <= 1e-3 || (o[0] / nz).abs() > tx || (o[1] / nz).abs() > ty {
                        return false;
                    }
                }
            }
            true
        };
        if !fits(yaw, pitch) {
            let (mut lo, mut hi) = (0.0f32, 1.0f32);
            for _ in 0..10 {
                let mid = 0.5 * (lo + hi);
                if fits(yaw * mid, pitch * mid) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            yaw *= lo;
            pitch *= lo;
        }
    }
    (yaw, pitch)
}

/// The present pass's warp constants for a picture of `size`, as the shader's four float4s: each row of the
/// rotation, then tan(half horizontal FOV), tan(half vertical FOV) and 1.0 (warp on) in their w; then the zoom
/// factor and the edge mode. `None`: frame warp off. With no pending turn the rotation is the identity (the
/// overscan zoom stays, so the picture does not jump in size).
pub(crate) fn constants(size: [u32; 2]) -> Option<[u32; 16]> {
    if !wanted() || size[1] == 0 {
        return None;
    }
    let (my, mp) = PENDING.get().map_or((0.0, 0.0), |f| f());
    let (py, pp) = pad_turn();
    SAMPLED_NS.store(now_ns(), std::sync::atomic::Ordering::Relaxed);
    let (yaw, pitch) = (my + py, mp + pp);
    let (yaw, pitch) = if yaw.is_finite() && pitch.is_finite() { (yaw, pitch) } else { (0.0, 0.0) };
    static SMOOTHED: [std::sync::atomic::AtomicU32; 2] = [const { std::sync::atomic::AtomicU32::new(0) }; 2];
    let k = smooth();
    let prev = |i: usize| f32::from_bits(SMOOTHED[i].load(std::sync::atomic::Ordering::Relaxed));
    // Smoothing only calms a turn that grows; when the pending turn shrinks (the title has applied it to the
    // picture), the warp follows at once, or it would turn the picture again by what is already in it (the
    // picture ran ahead in the turn's direction and swayed back).
    let calm = |p: f32, v: f32| if v.abs() > p.abs() && v.signum() == p.signum() { p * k + v * (1.0 - k) } else { v };
    let (yaw, pitch) = (calm(prev(0), yaw), calm(prev(1), pitch));
    SMOOTHED[0].store(yaw.to_bits(), std::sync::atomic::Ordering::Relaxed);
    SMOOTHED[1].store(pitch.to_bits(), std::sync::atomic::Ordering::Relaxed);
    let (m, k) = (max_turn(), strength());
    let (yaw, pitch) = ((yaw * k).clamp(-m, m), (pitch * k).clamp(-m, m));
    // No uncovered edge (`JAXE_FRAME_WARP_NO_EDGES`, on by default): the turn stays within what the overscan zoom
    // hides. This also keeps the orbit camera's error small (the warp turns about the eye, the title's third-person
    // camera about the player, so a big warp slides the player toward the turn until the next frame).
    let (yaw, pitch) = if no_edges() {
        let ty0 = fov_tan_half();
        let tx0 = ty0 * size[0] as f32 / size[1] as f32;
        clamp_to_overscan(yaw, pitch, tx0, ty0, overscan())
    } else {
        (yaw, pitch)
    };
    LAST_TURN.store(yaw.hypot(pitch).to_degrees().to_bits(), std::sync::atomic::Ordering::Relaxed);
    LAST_AT_MS.store(now_ms(), std::sync::atomic::Ordering::Relaxed);
    let ty = fov_tan_half();
    let tx = ty * size[0] as f32 / size[1] as f32;
    let r = rotation(yaw, pitch);
    let w = [tx, ty, 1.0];
    let mut out = [0u32; 16];
    out[12] = (1.0 / (1.0 + overscan())).to_bits();
    out[13] = (edge_mode() as f32).to_bits();
    out[15] = if sharp() { 1.0f32.to_bits() } else { 0 };
    for (i, row) in r.iter().enumerate() {
        out[i * 4] = row[0].to_bits();
        out[i * 4 + 1] = row[1].to_bits();
        out[i * 4 + 2] = row[2].to_bits();
        out[i * 4 + 3] = w[i].to_bits();
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::rotation;

    /// Where the screen point at `uv` of the turned camera was in the picture (the shader's lookup).
    fn lookup(r: [[f32; 3]; 3], tx: f32, ty: f32, uv: [f32; 2]) -> [f32; 2] {
        let d = [(uv[0] * 2.0 - 1.0) * tx, (1.0 - uv[1] * 2.0) * ty, -1.0];
        let o: Vec<f32> = r.iter().map(|row| row[0] * d[0] + row[1] * d[1] + row[2] * d[2]).collect();
        let (x, y) = (o[0] / -o[2] / tx, o[1] / -o[2] / ty);
        [(x + 1.0) * 0.5, (1.0 - y) * 0.5]
    }

    #[test]
    fn turning_right_shows_what_was_right_of_centre_and_up_what_was_above() {
        let c = lookup(rotation(0.05, 0.0), 1.0, 0.7, [0.5, 0.5]);
        assert!(c[0] > 0.5 && (c[1] - 0.5).abs() < 1e-5, "{c:?}");
        let c = lookup(rotation(0.0, 0.05), 1.0, 0.7, [0.5, 0.5]);
        assert!(c[1] < 0.5 && (c[0] - 0.5).abs() < 1e-5, "{c:?}");
        let c = lookup(rotation(0.0, 0.0), 1.0, 0.7, [0.3, 0.8]);
        assert!((c[0] - 0.3).abs() < 1e-6 && (c[1] - 0.8).abs() < 1e-6);
    }

    #[test]
    fn clamp_to_overscan_keeps_every_corner_inside_including_diagonals() {
        use super::clamp_to_overscan;
        let ty = (70.0f32.to_radians() * 0.5).tan();
        let tx = ty * 16.0 / 9.0;
        let overscan = 0.04;
        let z = 1.0 / (1.0 + overscan);
        for (yaw, pitch) in [(0.2, 0.0), (0.0, -0.2), (0.2, 0.2), (-0.15, 0.15)] {
            let (cy, cp) = clamp_to_overscan(yaw, pitch, tx, ty, overscan);
            let r = rotation(cy, cp);
            for u in [0.0f32, 1.0] {
                for v in [0.0f32, 1.0] {
                    let zuv = [0.5 + (u - 0.5) * z, 0.5 + (v - 0.5) * z];
                    let suv = lookup(r, tx, ty, zuv);
                    assert!(
                        suv[0] >= -1e-4 && suv[0] <= 1.0 + 1e-4 && suv[1] >= -1e-4 && suv[1] <= 1.0 + 1e-4,
                        "corner ({u},{v}) spilled to {suv:?} for ({yaw},{pitch}) -> ({cy},{cp})"
                    );
                }
            }
        }
        assert_eq!(clamp_to_overscan(0.1, 0.1, tx, ty, 0.0), (0.0, 0.0));
    }
}
