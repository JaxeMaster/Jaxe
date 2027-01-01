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
//! right, pitch up). The right stick provides a separate estimate even without the mouse hook.
//!
//! The field of view is the one the title gave its upscaler with the latest frame ([`set_fov`]). Until it has
//! given a usable one, `JAXE_FRAME_WARP_FOV` stands in (vertical degrees, 70 by default).

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

/// Mouse movement not yet read by the title: (yaw right, pitch up), radians.
static PENDING: OnceLock<fn() -> (f32, f32)> = OnceLock::new();

/// One input read per real frame, shared by the displayed scene and generation's UI-free scene.
pub(crate) struct Sample {
    constants: [u32; 16],
    pub(crate) turn: Turn,
}

#[derive(Clone, Copy)]
pub(crate) struct Turn {
    sampled: Instant,
    degrees: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct Draw<'a> {
    pub(crate) constants: &'a [u32; 16],
    pub(crate) hud_free: Option<&'a ID3D12Resource>,
}

impl Sample {
    pub(crate) fn draw<'a>(&'a self, hud_free: Option<&'a ID3D12Resource>) -> Draw<'a> {
        Draw {
            constants: &self.constants,
            hud_free,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Status {
    Paused,
    NoInput,
    Idle,
    Turn { degrees: f32, ms: f32 },
}

static LAST: Mutex<Option<(Turn, Instant)>> = Mutex::new(None);

/// Only a successfully presented real frame can supply a turn and its matching latency.
pub(crate) fn presented(turn: Option<Turn>, at: Instant) {
    if on() {
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = turn.map(|t| (t, at));
    }
}

fn last_turn(last: Option<(Turn, Instant)>, now: Instant) -> Status {
    if let Some((turn, at)) = last
        && turn.degrees > 0.0
        && now.saturating_duration_since(at) < Duration::from_millis(500)
    {
        let ms = at.saturating_duration_since(turn.sampled).as_secs_f32() * 1000.0;
        return Status::Turn {
            degrees: turn.degrees,
            ms,
        };
    }
    Status::Idle
}

pub(crate) fn status() -> Option<Status> {
    if !on() {
        return None;
    }
    if paused() {
        return Some(Status::Paused);
    }
    if !has_input() {
        return Some(Status::NoInput);
    }
    let last = *LAST.lock().unwrap_or_else(|e| e.into_inner());
    Some(last_turn(last, Instant::now()))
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

/// With no zoom there is no margin to clamp to. Use the selected edge fill in that case,
/// unless the user explicitly requires no exposed edges.
fn no_edges() -> bool {
    static V: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| {
        let setting = std::env::var("JAXE_FRAME_WARP_NO_EDGES").ok();
        clamp_edges(setting.as_deref(), overscan())
    })
}

fn clamp_edges(setting: Option<&str>, zoom: f32) -> bool {
    setting.map_or(zoom > 0.0, |v| !matches!(v.trim(), "0" | "off"))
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
/// 3 fade to black, 4 inpaint.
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

fn now_ns() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
}

/// Gives the warp the title's pending mouse turn.
pub fn set_pending_source(source: fn() -> (f32, f32)) {
    let _ = PENDING.set(source);
}

/// Read both axes from one poll. A pair of NaNs (all bits set) means no controller.
static PAD_RIGHT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

pub fn set_pad_right(stick: Option<(f32, f32)>) {
    let both = stick.map_or(u64::MAX, |(x, y)| {
        u64::from(x.to_bits()) | (u64::from(y.to_bits()) << 32)
    });
    PAD_RIGHT.store(both, std::sync::atomic::Ordering::Relaxed);
}

fn pad_right() -> Option<(f32, f32)> {
    let both = PAD_RIGHT.load(std::sync::atomic::Ordering::Relaxed);
    (both != u64::MAX).then(|| {
        (
            f32::from_bits(both as u32),
            f32::from_bits((both >> 32) as u32),
        )
    })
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
    let (x, y) = pad_right().unwrap_or_default();
    let dz = |v: f32| if !v.is_finite() || v.abs() < 0.24 { 0.0 } else { (v.abs() - 0.24) / 0.76 * v.signum() };
    let (x, y) = (dz(x), dz(y));
    // Include neutral frames so the first turn after a pause uses one frame's time.
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = now_ns();
    let prev = LAST.swap(now, std::sync::atomic::Ordering::Relaxed);
    let dt = if prev == 0 {
        0.016
    } else {
        (now.saturating_sub(prev) as f32 / 1e9).clamp(0.004, 0.05)
    };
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

fn has_input() -> bool {
    PENDING.get().is_some() || (pad_dps() > 0.0 && pad_right().is_some())
}

fn paused() -> bool {
    paused_for_generation(
        with_fg(),
        crate::xefg::active(),
        crate::dlssfg::generated_each(),
    )
}

fn paused_for_generation(with_fg: bool, xess_active: bool, generated_each: u32) -> bool {
    !with_fg && (xess_active || generated_each != 0)
}

/// Check after the generation switch so F10 changes take effect on this frame.
pub(crate) fn wanted() -> bool {
    on() && !paused() && has_input()
}

/// `JAXE_FRAME_WARP_WITH_FG=1`: warp with frame generation on too (testing: the generated frames then come from
/// warped pictures, so a turn may show seams between real and generated ones).
pub(crate) fn with_fg() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_FRAME_WARP_WITH_FG").is_ok_and(|v| v.trim() == "1"))
}

/// The title's vertical field of view, radians, f32 bits; 0 until its upscaler has been given one.
static FOV: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub(crate) fn set_fov(vertical: f32) {
    FOV.store(vertical.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// Half-height tangent of the view and the largest turn in it, from the title's field of view (radians), the
/// assumed half-height tangent and the largest turn at that one. A narrow view (aiming) moves further on screen
/// for the same turn, so its limit shrinks with it: the strip a turn uncovers never gets wider than it was.
/// Using the title's projection and limiting by movement on screen are PengVIn's ideas (`warp/camera.rs`,
/// ca1766ea, GPL-3.0-or-later).
fn view(title: f32, assumed: f32, max: f32) -> (f32, f32) {
    if !(5.0..=120.0).contains(&title.to_degrees()) {
        return (assumed, max);
    }
    let ty = (title * 0.5).tan();
    (ty, max * (ty / assumed).min(1.0))
}

/// The assumed field of view's half-height tangent, for when the title has given none.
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

/// Sample once per real frame. Keep the overscan zoom at rest to avoid a change
/// in picture size when input stops.
pub(crate) fn sample(enabled: bool, size: [u32; 2]) -> Option<Sample> {
    if !enabled || size.contains(&0) {
        return None;
    }
    let sampled = Instant::now();
    let (my, mp) = PENDING.get().map_or((0.0, 0.0), |f| f());
    let (py, pp) = pad_turn();
    let title = f32::from_bits(FOV.load(std::sync::atomic::Ordering::Relaxed));
    let (ty, m) = view(title, fov_tan_half(), max_turn());
    // The pad's speed is an estimate for the assumed view. A narrower one shrinks it like the limit, so the
    // picture moves no further for the same stick; the mouse part has the title's zoom in it already.
    let narrow = m / max_turn();
    let (yaw, pitch) = (my + py * narrow, mp + pp * narrow);
    let (yaw, pitch) = if yaw.is_finite() && pitch.is_finite() { (yaw, pitch) } else { (0.0, 0.0) };
    static SMOOTHED: [std::sync::atomic::AtomicU32; 2] = [const { std::sync::atomic::AtomicU32::new(0) }; 2];
    let k = smooth();
    let prev = |i: usize| f32::from_bits(SMOOTHED[i].load(std::sync::atomic::Ordering::Relaxed));
    // Smoothing only calms a turn that grows; when the pending turn shrinks (the title has applied it to the
    // picture), the warp follows at once, or it would turn the picture again by what is already in it (the
    // picture ran ahead in the turn's direction and swayed back).
    let (yaw, pitch) = (smooth_turn(prev(0), yaw, k), smooth_turn(prev(1), pitch, k));
    SMOOTHED[0].store(yaw.to_bits(), std::sync::atomic::Ordering::Relaxed);
    SMOOTHED[1].store(pitch.to_bits(), std::sync::atomic::Ordering::Relaxed);
    let k = strength();
    let (yaw, pitch) = ((yaw * k).clamp(-m, m), (pitch * k).clamp(-m, m));
    let tx = ty * size[0] as f32 / size[1] as f32;
    // Keep the turn within the margin provided by the zoom when edge fill is disabled.
    let (yaw, pitch) = if no_edges() {
        clamp_to_overscan(yaw, pitch, tx, ty, overscan())
    } else {
        (yaw, pitch)
    };
    Some(Sample {
        constants: shader_constants(yaw, pitch, tx, ty, overscan()),
        turn: Turn {
            sampled,
            degrees: yaw.hypot(pitch).to_degrees(),
        },
    })
}

/// Three rows of the rotation with half-FOV tangents and an enable bit in w,
/// followed by the zoom, edge mode, HUD flag (set per draw) and filter.
pub(crate) fn shader_constants(yaw: f32, pitch: f32, tx: f32, ty: f32, zoom: f32) -> [u32; 16] {
    let r = rotation(yaw, pitch);
    let w = [tx, ty, 1.0];
    let mut out = [0u32; 16];
    out[12] = (1.0 / (1.0 + zoom)).to_bits();
    out[13] = (edge_mode() as f32).to_bits();
    out[15] = if sharp() { 1.0f32.to_bits() } else { 0 };
    for (i, row) in r.iter().enumerate() {
        out[i * 4] = row[0].to_bits();
        out[i * 4 + 1] = row[1].to_bits();
        out[i * 4 + 2] = row[2].to_bits();
        out[i * 4 + 3] = w[i].to_bits();
    }
    out
}

fn smooth_turn(previous: f32, next: f32, k: f32) -> f32 {
    if next.abs() > previous.abs() && (previous == 0.0 || next.signum() == previous.signum()) {
        previous * k + next * (1.0 - k)
    } else {
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_stick_and_disconnected_controller_are_distinct() {
        set_pad_right(Some((0.25, -0.5)));
        assert_eq!(pad_right(), Some((0.25, -0.5)));
        set_pad_right(Some((0.0, 0.0)));
        assert_eq!(pad_right(), Some((0.0, 0.0)));
        set_pad_right(None);
        assert_eq!(pad_right(), None);
    }

    #[test]
    fn generation_pause_tracks_the_live_mode() {
        assert!(!paused_for_generation(false, false, 0));
        assert!(paused_for_generation(false, true, 0));
        assert!(paused_for_generation(false, false, 1));
        assert!(!paused_for_generation(true, true, 0));
        assert!(!paused_for_generation(true, false, 1));
    }

    #[test]
    fn panel_only_times_a_recent_nonzero_turn() {
        let sampled = Instant::now();
        let at = sampled + Duration::from_millis(8);
        let turn = Turn {
            sampled,
            degrees: 1.25,
        };
        let last = Some((turn, at));
        assert_eq!(last_turn(None, at), Status::Idle);
        assert_eq!(
            last_turn(
                Some((
                    Turn {
                        sampled,
                        degrees: 0.0
                    },
                    at
                )),
                at
            ),
            Status::Idle
        );
        assert_eq!(
            last_turn(last, at),
            Status::Turn {
                degrees: 1.25,
                ms: 8.0
            }
        );
        assert_eq!(
            last_turn(last, at + Duration::from_millis(500)),
            Status::Idle
        );
    }

    #[test]
    fn zero_overscan_uses_edge_fill_unless_explicitly_disabled() {
        assert!(!clamp_edges(None, 0.0));
        assert!(clamp_edges(None, 0.04));
        assert!(clamp_edges(Some("1"), 0.0));
        assert!(!clamp_edges(Some("off"), 0.04));
    }

    #[test]
    fn smoothing_is_symmetric_from_rest_and_releases_immediately() {
        for sign in [-1.0f32, 1.0] {
            assert_eq!(smooth_turn(0.0, sign, 0.25), 0.75 * sign);
            assert_eq!(smooth_turn(sign, 0.0, 0.25), 0.0);
            assert_eq!(smooth_turn(sign, -2.0 * sign, 0.25), -2.0 * sign);
        }
    }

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
    fn a_turn_moves_the_picture_by_the_titles_own_field_of_view() {
        let (assumed, max) = (35.0f32.to_radians().tan(), 6.0f32.to_radians());
        // None given yet, or no usable one: the assumed view.
        for title in [0.0, f32::NAN, f32::INFINITY, -1.0, 3.1] {
            assert_eq!(view(title, assumed, max), (assumed, max));
        }
        // Aiming at 20 degrees: a point 1 degree right of the centre is where that view shows it.
        let (ty, limit) = view(20.0f32.to_radians(), assumed, max);
        let turn = 1.0f32.to_radians();
        let c = lookup(rotation(turn, 0.0), ty, ty, [0.5, 0.5]);
        let shown = 0.5 + 0.5 * turn.tan() / 10.0f32.to_radians().tan();
        assert!((c[0] - shown).abs() < 1e-5, "{c:?} {shown}");
        // The largest turn uncovers no wider a strip than in the assumed view, and a wide view keeps its limit.
        assert!(limit.tan() / ty <= max.tan() / assumed + 1e-6);
        assert_eq!(view(90.0f32.to_radians(), assumed, max).1, max);
        // A pad turn shrunk like the limit moves the picture as in the assumed view.
        let pad = lookup(rotation(turn * limit / max, 0.0), ty, ty, [0.5, 0.5]);
        let before = lookup(rotation(turn, 0.0), assumed, assumed, [0.5, 0.5]);
        assert!((pad[0] - before[0]).abs() < 1e-4, "{pad:?} {before:?}");
    }

    #[test]
    fn clamp_to_overscan_keeps_every_corner_inside_including_diagonals() {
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
