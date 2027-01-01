//! Share the pass recorder's nonblocking row sampler with regular builds.
use std::collections::VecDeque;
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::DXGI_SAMPLE_DESC};

pub(crate) mod color;

const ALIGN: u64 = 512;
pub(crate) static BEST: AtomicU32 = AtomicU32::new(0);
static SAMPLES: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicU64 = AtomicU64::new(0);
static EVENTS: AtomicU64 = AtomicU64::new(0);
static SEVERE: AtomicU64 = AtomicU64::new(0);
static WORST_DARK: AtomicU32 = AtomicU32::new(0);
static RECENT_DIPS: Mutex<VecDeque<u64>> = Mutex::new(VecDeque::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn monitor() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    jaxe_shader::emit::host_is_amd_vendor()
        && *ON.get_or_init(|| std::env::var("JAXE_LIGHTING_MONITOR").as_deref() != Ok("0"))
}

fn recorder() -> bool {
    #[cfg(feature = "diagnostics")]
    return crate::passrec::recording_flash();
    #[cfg(not(feature = "diagnostics"))]
    false
}

pub(crate) fn enabled() -> bool {
    monitor() || recorder() || crate::screenshot::rolling_enabled()
}

pub(crate) fn poll() {
    crate::lighting_probe::poll();
    if (monitor() || crate::screenshot::rolling_enabled()) && !recorder() {
        let _ = flash_poll();
    }
}

pub(crate) fn report() {
    if monitor() {
        crate::lighting_probe::borg::report();
        let samples = SAMPLES.swap(0, Relaxed);
        let busy = BUSY.swap(0, Relaxed);
        let candidates = EVENTS.swap(0, Relaxed);
        if samples + busy > 0 {
            let severe = SEVERE.swap(0, Relaxed);
            let worst_dark = f32::from_bits(WORST_DARK.swap(0, Relaxed));
            tracing::info!(
                samples,
                busy,
                candidates,
                severe,
                worst_dark,
                "AMD lighting: sampled frames"
            );
        }
    }
}

/// The flash detector: rows and columns of blocks sampled in the presented
/// picture (rows a multiple of 4), the jump from both neighbours that is a
/// flash where the neighbours agree within `AGREE`, and the blocks that must
/// show it.
pub(crate) const FLASH_ROWS: u32 = 36;
pub(crate) const FLASH_COLUMNS: u32 = 32;
pub(crate) const JUMP: f32 = 0.06;
pub(crate) const AGREE: f32 = 0.02;
pub(crate) const FLASH_BLOCKS: u32 = 1;
pub(crate) fn buffer(
    kind: D3D12_HEAP_TYPE,
    size: u64,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let host = crate::host::host()?;
    let heap = D3D12_HEAP_PROPERTIES {
        Type: kind,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe {
        host.device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            state,
            None,
            &mut made,
        )
    }
    .ok()?;
    made.inspect(|b| crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &heap, b))
}

struct Slot {
    buffer: ID3D12Resource,
    bytes: u64,
    frame: u64,
    /// The submission that copies the rows (0: not sent yet).
    ordinal: u64,
    pending: bool,
    height: u32,
    width: u32,
    format: u32,
    stride: u64,
}

#[derive(Default)]
struct Rows {
    slots: Vec<Slot>,
    /// The slot the present in hand recorded into.
    last: Option<usize>,
    /// Block means of the latest frames read, in frame order.
    history: VecDeque<(u64, Vec<f32>)>,
    color: color::Detector,
    shape: (u32, u32, u32),
    said: bool,
}

static ROWS: Mutex<Option<Rows>> = Mutex::new(None);
/// Read-back slots for the presented rows: a present's rows are read when
/// its copy has run, up to this many presents later.
const SLOTS: usize = 4;

fn bytes_per_texel(format: u32) -> Option<u64> {
    match format {
        24 | 28 | 29 | 87 | 91 => Some(4),
        10 => Some(8),
        _ => None,
    }
}

/// In the host's present list, with `texture` (the presented picture)
/// where a copy reads it: every Nth row copied into a read-back slot.
/// Whether it was.
pub(crate) fn rows(list: &ID3D12GraphicsCommandList, texture: &ID3D12Resource, frame: u64) -> bool {
    // SAFETY: a live texture.
    let d = unsafe { texture.GetDesc() };
    if d.SampleDesc.Count != 1 || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D {
        return false;
    }
    let format = d.Format.0 as u32;
    let mut guard = lock(&ROWS);
    let r = guard.get_or_insert_with(Rows::default);
    r.last = None;
    let Some(bpp) = bytes_per_texel(format) else {
        if !r.said {
            r.said = true;
            tracing::warn!(
                format,
                "lighting: the flash detector does not read this presented format; it is off"
            );
        }
        return false;
    };
    let (width, height) = (d.Width as u32, d.Height);
    if height < FLASH_ROWS {
        return false;
    }
    if r.shape != (width, height, format) {
        r.shape = (width, height, format);
        r.color = color::Detector::default();
        r.history.clear();
    }
    let stride = (u64::from(width) * bpp).next_multiple_of(ALIGN);
    let bytes = stride * u64::from(FLASH_ROWS);
    let fitting = r.slots.iter().position(|s| !s.pending && s.bytes >= bytes);
    let at = match fitting {
        Some(at) => at,
        None => {
            // A new slot, or one too small made again.
            let room = if r.slots.len() < SLOTS {
                Some(r.slots.len())
            } else {
                r.slots.iter().position(|s| !s.pending)
            };
            let Some(room) = room else {
                BUSY.fetch_add(1, Relaxed);
                #[cfg(feature = "diagnostics")]
                crate::passrec::sampled(true);
                return false;
            };
            let Some(buffer) = buffer(
                D3D12_HEAP_TYPE_READBACK,
                bytes,
                D3D12_RESOURCE_STATE_COPY_DEST,
            ) else {
                return false;
            };
            let slot = Slot {
                buffer,
                bytes,
                frame,
                ordinal: 0,
                pending: false,
                height,
                width,
                format,
                stride,
            };
            if room == r.slots.len() {
                r.slots.push(slot);
            } else {
                r.slots[room] = slot;
            }
            room
        }
    };
    let s = &mut r.slots[at];
    s.height = height;
    (s.frame, s.ordinal, s.pending, s.width, s.format, s.stride) =
        (frame, 0, true, width, format, stride);
    for i in 0..FLASH_ROWS {
        let y = (2 * i + 1) * height / (2 * FLASH_ROWS);
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location does not release.
            pResource: unsafe { std::mem::transmute_copy(&s.buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: stride * u64::from(i),
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: d.Format,
                        Width: width,
                        Height: 1,
                        Depth: 1,
                        RowPitch: stride as u32,
                    },
                },
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let row = D3D12_BOX {
            left: 0,
            top: y,
            front: 0,
            right: width,
            bottom: y + 1,
            back: 1,
        };
        // SAFETY: an open list; the texture in the copy source state; the
        // row inside it and the slot's range.
        unsafe { list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&row)) };
    }
    r.last = Some(at);
    #[cfg(feature = "diagnostics")]
    crate::passrec::sampled(false);
    true
}

/// The present list [`rows`] recorded into was sent: `flown`, the
/// submission it flies as, or 0 if it was run and waited for.
pub(crate) fn rows_sent(recorded: bool, flown: u64) {
    if !recorded {
        return;
    }
    let mut guard = lock(&ROWS);
    if let Some(r) = guard.as_mut()
        && let Some(at) = r.last.take()
    {
        r.slots[at].ordinal = if flown != 0 {
            flown
        } else {
            crate::host::started().max(1)
        };
    }
}

/// A 16-bit float.
pub(crate) fn half(h: u16) -> f32 {
    let (sign, exp, man) = (
        u32::from(h >> 15),
        u32::from((h >> 10) & 0x1f),
        u32::from(h & 0x3ff),
    );
    let magnitude = match exp {
        0 => man as f32 / 1024.0 / 16384.0,
        31 => f32::INFINITY,
        _ => f32::from_bits(((exp + 112) << 23) | (man << 13)),
    };
    if sign == 1 { -magnitude } else { magnitude }
}

pub(crate) fn luma(format: u32, p: &[u8]) -> f32 {
    match format {
        28 | 29 => {
            (0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])) / 255.0
        }
        87 | 91 => {
            (0.2126 * f32::from(p[2]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[0])) / 255.0
        }
        24 => {
            let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
            let ch = |s: u32| ((v >> s) & 0x3ff) as f32 / 1023.0;
            0.2126 * ch(0) + 0.7152 * ch(10) + 0.0722 * ch(20)
        }
        10 => {
            let h = |i: usize| half(u16::from_le_bytes([p[2 * i], p[2 * i + 1]]));
            0.2126 * h(0) + 0.7152 * h(1) + 0.0722 * h(2)
        }
        _ => 0.0,
    }
}

/// The rows read back so far reduced to block means, and the newest three
/// frames compared: a flash's frame, its blocks and its score.
pub(crate) fn flash_poll() -> Option<(u64, u32, f32)> {
    let finished = crate::host::finished();
    let mut guard = lock(&ROWS);
    let r = guard.as_mut()?;
    let mut read = Vec::new();
    let colors = monitor() && color::enabled();
    let step = if recorder() || crate::screenshot::rolling_enabled() {
        1
    } else {
        8
    };
    for s in r
        .slots
        .iter_mut()
        .filter(|s| s.pending && s.ordinal != 0 && s.ordinal <= finished)
    {
        s.pending = false;
        let Some(bpp) = bytes_per_texel(s.format) else {
            continue;
        };
        let mut data = std::ptr::null_mut();
        let len = s.stride * u64::from(FLASH_ROWS);
        let range = D3D12_RANGE {
            Begin: 0,
            End: len as usize,
        };
        // SAFETY: the copy has run; the mapping spans the rows.
        if unsafe { s.buffer.Map(0, Some(&range), Some(&mut data)) }.is_err() || data.is_null() {
            continue;
        }
        // SAFETY: mapped above.
        let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len as usize) };
        let columns = FLASH_COLUMNS as usize;
        let bands = (FLASH_ROWS / 4) as usize;
        let mut sums = vec![0f32; bands * columns];
        let mut counts = vec![0u32; bands * columns];
        for row in 0..FLASH_ROWS as usize {
            let line = &bytes[row * s.stride as usize..];
            for x in (0..s.width as usize).step_by(step) {
                let b = (row / 4) * columns + x * columns / s.width as usize;
                sums[b] += luma(s.format, &line[x * bpp as usize..][..bpp as usize]);
                counts[b] += 1;
            }
        }
        let borg = if monitor() && crate::lighting_probe::borg::requested() {
            crate::lighting_probe::borg::screen(bytes, s.format, [s.width, s.height], s.stride)
        } else {
            None
        };
        let color = if colors {
            color::sample(bytes, s.format, s.width, s.stride)
        } else {
            None
        };
        // SAFETY: mapped above; nothing written.
        unsafe { s.buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 })) };
        read.push((
            s.frame,
            sums.iter()
                .zip(&counts)
                .map(|(s, &n)| s / n.max(1) as f32)
                .collect::<Vec<_>>(),
            color,
            borg,
        ));
    }
    read.sort_by_key(|r| r.0);
    let mut found = None;
    for (frame, means, color, borg) in read {
        if r.history
            .back()
            .is_some_and(|h| h.0 + 1 != frame || h.1.len() != means.len())
        {
            r.history.clear();
        }
        if monitor() {
            crate::lighting_probe::picture(frame, &means);
            if let Some(strip) = borg {
                crate::lighting_probe::borg::present(frame, strip);
            }
            if let Some(c) = color
                && r.color.rise(frame, c)
            {
                crate::lighting_probe::color_candidate(frame, c);
                crate::screenshot::flash_at(frame);
            }
        }
        r.history.push_back((frame, means));
        while r.history.len() > 61 {
            r.history.pop_front();
        }
        if monitor() || crate::screenshot::rolling_enabled() {
            SAMPLES.fetch_add(1, Relaxed);
            for lag in [1, 4, 12, 30] {
                let n = r.history.len();
                if n <= lag * 2 {
                    continue;
                }
                let (frame, middle) = &r.history[n - 1 - lag];
                if let Some((dark, bright, peak)) =
                    swing(&r.history[n - 1 - lag * 2].1, middle, &r.history[n - 1].1).or_else(
                        || {
                            if !crate::lighting_probe::enabled() {
                                return None;
                            }
                            shaded_swing(&r.history[n - 1 - lag * 2].1, middle, &r.history[n - 1].1)
                        },
                    )
                {
                    if !crate::lighting_probe::candidate(
                        *frame,
                        lag,
                        dark,
                        bright,
                        peak,
                        edge_motion(&r.history[n - 1 - lag * 2].1, middle, &r.history[n - 1].1),
                    ) {
                        continue;
                    }
                    if dark >= 20 && dark > bright && peak >= 0.12 {
                        // Different lags can report a single dip out of order.
                        WORST_DARK.fetch_max(peak.to_bits(), Relaxed);
                        let mut recent = lock(&RECENT_DIPS);
                        if !recent.iter().any(|id| id.abs_diff(*frame) <= 3) {
                            if recent.len() >= 32 {
                                recent.pop_front();
                            }
                            recent.push_back(*frame);
                            SEVERE.fetch_add(1, Relaxed);
                        }
                    }
                    crate::screenshot::flash_at(*frame as u64);
                    if EVENTS.fetch_add(1, Relaxed) == 0 {
                        tracing::info!(
                            frame = *frame,
                            lag,
                            dark,
                            bright,
                            peak,
                            "AMD lighting: possible flicker in rendered frame"
                        );
                    }
                    break;
                }
            }
        }
        if !recorder() || r.history.len() < 3 {
            continue;
        }
        let k = r.history.len() - 3;
        let (a, b, cc) = (&r.history[k].1, &r.history[k + 1].1, &r.history[k + 2].1);
        let mut blocks = 0;
        let mut best = 0f32;
        for i in 0..b.len() {
            let (d1, d2, d3) = (
                (b[i] - a[i]).abs(),
                (b[i] - cc[i]).abs(),
                (a[i] - cc[i]).abs(),
            );
            if d3 < AGREE {
                let score = d1.min(d2);
                best = best.max(score);
                if d1 > JUMP && d2 > JUMP {
                    blocks += 1;
                }
            }
        }
        if best > f32::from_bits(BEST.load(Relaxed)) {
            BEST.store(best.to_bits(), Relaxed);
        }
        if blocks >= FLASH_BLOCKS && found.is_none() {
            found = Some((r.history[k + 1].0, blocks, best));
        }
    }
    found
}

// Offset-independent image motion estimate. A brightness step across
// the whole view leaves the spatial gradients unchanged.
fn edge_motion(a: &[f32], b: &[f32], c: &[f32]) -> f32 {
    let edge = |v: &[f32], i: usize| v[i] - v[i - 1];
    let mut changed = 0;
    for i in 1..b.len() {
        if i % FLASH_COLUMNS as usize != 0
            && (edge(a, i) - edge(b, i))
                .abs()
                .min((edge(c, i) - edge(b, i)).abs())
                > 0.075
        {
            changed += 1;
        }
    }
    changed as f32 / b.len().max(1) as f32
}

// Require a mostly stable surround to reject camera motion. A genuine
// moving light or cut can still match, so report candidates only.
fn swing(a: &[f32], b: &[f32], c: &[f32]) -> Option<(usize, usize, f32)> {
    let (mut dark, mut bright, mut stable, mut peak) = (0, 0, 0, 0f32);
    for ((&x, &y), &z) in a.iter().zip(b).zip(c) {
        if !(x.is_finite() && y.is_finite() && z.is_finite()) || (x - z).abs() >= AGREE {
            continue;
        }
        stable += 1;
        let delta = (y - x).abs().min((y - z).abs());
        if delta > JUMP {
            if y < x {
                dark += 1;
            } else {
                bright += 1;
            }
            peak = peak.max(delta);
        }
    }
    (stable * 4 >= b.len() * 3 && dark.max(bright) >= 3).then_some((dark, bright, peak))
}

// Look for a common shift in shaded blocks while bright reference blocks
// stay steady. Lag 1 includes alternating frames. Keep the existing motion
// and UI filters and never feed these small shifts to the frame recorder.
fn shaded_swing(a: &[f32], b: &[f32], c: &[f32]) -> Option<(usize, usize, f32)> {
    let (mut dark, mut bright, mut lit, mut steady, mut peak) = (0, 0, 0, 0, 0f32);
    for ((&x, &y), &z) in a.iter().zip(b).zip(c) {
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            continue;
        }
        if x >= 0.45 {
            lit += 1;
            if (x - y).abs().max((x - z).abs()) <= 0.006 {
                steady += 1;
            }
            continue;
        }
        if !(0.04..=0.36).contains(&x) || (x - z).abs() > 0.003 || (x - y).abs() > JUMP {
            continue;
        }
        let threshold = (x * 0.025).max(0.0035);
        let shift = (x - y).abs().min((z - y).abs());
        if shift >= threshold && (x - y) * (z - y) > 0. {
            if y < x {
                dark += 1;
            } else {
                bright += 1;
            }
            peak = peak.max(shift);
        }
    }
    (steady >= 3
        && steady * 4 >= lit * 3
        && dark.max(bright) >= 6
        && dark.max(bright) >= 3 * dark.min(bright))
    .then_some((dark, bright, peak))
}
#[cfg(test)]
mod tests {
    #[test]
    fn small_shadow_swings_require_stable_lights_and_recovery() {
        let mut a = [0.16; 16];
        a[12..].fill(0.65);
        for y in [0.154, 0.166] {
            let mut b = a;
            b[..8].fill(y);
            assert!(super::shaded_swing(&a, &b, &a).is_some());
            assert!(super::shaded_swing(&a, &b, &b).is_none());
            b[12..].fill(0.6);
            assert!(super::shaded_swing(&a, &b, &a).is_none());
        }
        assert!(super::shaded_swing(&a, &a, &a).is_none());
    }
    use super::*;
    #[test]
    fn uniform_changes_preserve_edges() {
        let a = [0.1; 32];
        assert_eq!(edge_motion(&a, &[0.6; 32], &a), 0.);
        let b = std::array::from_fn::<_, 32, _>(|i| (i % 2) as f32);
        assert!(edge_motion(&a, &b, &a) > 0.9);
    }
    #[test]
    fn both_directions_and_motion() {
        let base = [0.4; 32];
        for level in [0.2, 0.6] {
            let mut flash = base;
            flash[..3].fill(level);
            let (dark, bright, _) = swing(&base, &flash, &base).unwrap();
            assert_eq!((dark, bright), if level < 0.4 { (3, 0) } else { (0, 3) });
            assert_eq!(swing(&base, &flash, &flash), None);
            assert_eq!(swing(&base, &flash, &[0.1; 32]), None);
        }
        assert_eq!(swing(&base, &base, &base), None);
        assert_eq!(swing(&base, &[f32::NAN; 32], &base), None);
    }
}
