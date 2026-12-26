//! Clipboard screenshot capture (Shift+2): copies the swap chain back buffer
//! after overlay panels are drawn into it so the F3 performance overlay is
//! included, converts the pixels to 8-bit bottom-up BGRA on a background
//! thread, places them on the Windows clipboard as `CF_DIB`, and shows a brief
//! on-screen confirmation in the overlay's top slot.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, GlobalFree, HANDLE, HGLOBAL, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE, ID3D12Device, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_R10G10B10A2_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT,
};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::overlay::Texel;

/// Pending screenshot request set by input polling and consumed by the next
/// present that records onto the swap chain back buffer.
static REQUESTED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Serializes Win32 clipboard writes if two screenshots finish concurrently.
static CLIPBOARD: Mutex<()> = Mutex::new(());

/// `CF_DIB` clipboard format (a `BITMAPINFOHEADER` followed by bottom-up pixel bytes).
const CF_DIB: u32 = 8;

/// How long the on-screen confirmation note stays visible.
const NOTE_DURATION: Duration = Duration::from_secs(2);

/// Maximum wait for a frame-generation fence before giving up on a screenshot.
const FENCE_TIMEOUT_MS: u32 = 2000;

/// Quantization steps for the linear-to-sRGB lookup table (max error < 0.5 LSB).
const SRGB_STEPS: usize = 4096;

/// Requests a clipboard screenshot of the next presented frame.
pub fn request() {
    tracing::info!("screenshot: asked (Shift+2)");
    REQUESTED.store(1, Ordering::Release);
}

pub fn request_file() {
    REQUESTED.store(2, Ordering::Release);
}

/// Consumes a pending screenshot request, if any.
pub(crate) fn take() -> Option<bool> {
    if REQUESTED.load(Ordering::Acquire) == 0 {
        return None;
    }
    match REQUESTED.swap(0, Ordering::AcqRel) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// A back buffer readback recorded on a command list, waiting for the GPU to
/// finish before conversion and clipboard copy. Dropping without arming or
/// finishing discards the readback without touching the clipboard.
pub(crate) struct Screenshot {
    rolling: Option<u64>,
    file: bool,
    buffer: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    hdr_active: bool,
}

/// A submitted [`Screenshot`] whose drop hands it off to a background worker
/// once `crate::host::retire` releases it after GPU completion.
pub(crate) struct Armed(Option<Screenshot>);

impl Drop for Armed {
    fn drop(&mut self) {
        if let Some(shot) = self.0.take() {
            shot.finish();
        }
    }
}

static TRIGGER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn rolling_dir() -> Option<&'static std::path::PathBuf> {
    static PATH: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        std::env::var_os("JAXE_FLICKER_DIR")
            .filter(|p| !p.is_empty())
            .map(Into::into)
    })
    .as_ref()
}
pub(crate) fn rolling_enabled() -> bool {
    rolling_dir().is_some()
}
pub(crate) fn flash_at(frame: u64) {
    if rolling_enabled() {
        let _ = TRIGGER.compare_exchange(0, frame, Ordering::Relaxed, Ordering::Relaxed);
    }
}
fn save_recent(frame: u64, w: usize, h: usize, pixels: Vec<u8>) {
    use std::collections::VecDeque;
    type Picture = (u64, usize, usize, Vec<u8>);
    static RECENT: Mutex<VecDeque<Picture>> = Mutex::new(VecDeque::new());
    let Some(root) = rolling_dir() else { return };
    let mut q = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    q.push_back((frame, w, h, pixels));
    while q.len() > 12 || q.iter().map(|p| p.3.len()).sum::<usize>() > 192 << 20 {
        q.pop_front();
    }
    let trigger = TRIGGER.load(Ordering::Relaxed);
    if trigger == 0 || frame < trigger + 2 {
        return;
    }
    let dir = root.join(format!("event-{}-{trigger}", std::process::id()));
    if std::fs::create_dir_all(&dir).is_ok() {
        for (id, w, h, pixels) in q.drain(..) {
            if let Ok(p) = save_png(&dir, w, h, &pixels) {
                let _ = std::fs::rename(p, dir.join(format!("frame-{id:09}.png")));
            }
        }
        tracing::info!(trigger, "saved rolling flicker recording");
    }
    TRIGGER.store(0, Ordering::Relaxed);
}

impl Screenshot {
    pub(crate) fn rolling(mut self, frame: u64) -> Self {
        self.rolling = Some(frame);
        self
    }
    /// Arms this screenshot for `crate::host::retire`: when the submission
    /// finishes and the host drops the guard, a background thread reads back
    /// the pixels and places the image on the clipboard.
    pub(crate) fn arm(self) -> Armed {
        Armed(Some(self))
    }

    /// Spawns a background thread to convert and copy a screenshot whose GPU
    /// copy has already completed.
    pub(crate) fn finish(self) {
        spawn_worker(self, None);
    }

    /// Spawns a background thread that waits for `fence` to reach `value` and
    /// then converts and copies the screenshot to the clipboard.
    pub(crate) fn finish_after_fence(self, fence: ID3D12Fence, value: u64) {
        spawn_worker(self, Some((fence, value)));
    }
}

/// Records a copy of `back` (which must be in `D3D12_RESOURCE_STATE_COPY_SOURCE`)
/// into a readback buffer using `crate::capture::read_back`.
pub(crate) fn record(
    file: bool,
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
) -> Option<Screenshot> {
    // SAFETY: `back` is a live swap chain back buffer.
    let desc = unsafe { back.GetDesc() };
    let hdr_active = crate::hdr::hdr_active();
    if texel_for(desc.Format, hdr_active).is_none() {
        tracing::warn!(
            format = desc.Format.0,
            "screenshot: unsupported back buffer format"
        );
        return None;
    }
    let Some((buffer, footprint)) = crate::capture::read_back(device, list, back) else {
        tracing::warn!("screenshot: readback buffer allocation failed");
        return None;
    };
    Some(Screenshot {
        rolling: None,
        file,
        buffer,
        footprint,
        hdr_active,
    })
}

fn texel_for(format: DXGI_FORMAT, hdr_active: bool) -> Option<Texel> {
    Some(match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => Texel::Rgba8,
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => Texel::Bgra8,
        DXGI_FORMAT_R10G10B10A2_UNORM => {
            if hdr_active {
                Texel::Rgb10a2Pq
            } else {
                Texel::Rgb10a2
            }
        }
        DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
        _ => return None,
    })
}

fn spawn_worker(shot: Screenshot, wait: Option<(ID3D12Fence, u64)>) {
    if shot.rolling.is_some() {
        static TX: OnceLock<Option<std::sync::mpsc::SyncSender<Screenshot>>> = OnceLock::new();
        if let Some(tx) = TX.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::sync_channel(3);
            std::thread::Builder::new()
                .name("jaxe-filmstrip".into())
                .spawn(move || {
                    for shot in rx {
                        run_worker(shot, None);
                    }
                })
                .ok()
                .map(|_| tx)
        }) {
            let _ = tx.try_send(shot);
        }
        return;
    }
    if let Err(e) = std::thread::Builder::new()
        .name("jaxe-screenshot".into())
        .spawn(move || run_worker(shot, wait))
    {
        tracing::warn!(error = %e, "screenshot: could not spawn worker thread");
    }
}

fn wait_for_fence(fence: &ID3D12Fence, value: u64) -> bool {
    // SAFETY: a live D3D12 fence.
    let done = unsafe { fence.GetCompletedValue() };
    if done == u64::MAX {
        return false;
    }
    if done >= value {
        return true;
    }
    // SAFETY: creates an unnamed auto-reset event for D3D12 fence completion.
    unsafe {
        if let Ok(event) = CreateEventW(None, false, false, None) {
            let signaled = fence.SetEventOnCompletion(value, event).is_ok()
                && WaitForSingleObject(event, FENCE_TIMEOUT_MS) == WAIT_OBJECT_0;
            let _ = CloseHandle(event);
            let now = fence.GetCompletedValue();
            return signaled && now != u64::MAX && now >= value;
        }
    }
    // Fallback if Win32 event creation failed.
    let until = Instant::now() + Duration::from_millis(u64::from(FENCE_TIMEOUT_MS));
    while Instant::now() < until {
        // SAFETY: a live D3D12 fence.
        let done = unsafe { fence.GetCompletedValue() };
        if done == u64::MAX {
            return false;
        }
        if done >= value {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    false
}

fn run_worker(shot: Screenshot, wait: Option<(ID3D12Fence, u64)>) {
    if let Some((fence, value)) = wait
        && !wait_for_fence(&fence, value)
    {
        tracing::warn!("screenshot: GPU readback did not complete in time");
        return;
    }
    let f = shot.footprint.Footprint;
    let Some(texel) = texel_for(f.Format, shot.hdr_active) else {
        tracing::warn!(
            format = f.Format.0,
            "screenshot: unsupported back buffer format"
        );
        return;
    };
    let width = f.Width as usize;
    let height = f.Height as usize;
    let pitch = f.RowPitch as usize;
    let offset = shot.footprint.Offset as usize;
    let Some(row_bytes) = width.checked_mul(texel.bytes()) else {
        return;
    };
    if width == 0
        || height == 0
        || pitch < row_bytes
        || f.Width > i32::MAX as u32
        || f.Height > i32::MAX as u32
    {
        return;
    }
    // D3D12's `GetCopyableFootprints` sizes the buffer for `(height - 1) * RowPitch + row_bytes`,
    // which is smaller than `height * RowPitch` when row width is not 256-byte aligned (e.g. 3440x1440).
    let Some(span) = height
        .checked_sub(1)
        .and_then(|rows| rows.checked_mul(pitch))
        .and_then(|body| body.checked_add(row_bytes))
    else {
        return;
    };
    let Some(needed) = offset.checked_add(span) else {
        return;
    };
    // SAFETY: `shot.buffer` is a live readback buffer.
    let buf_width = unsafe { shot.buffer.GetDesc().Width };
    if buf_width < needed as u64 {
        tracing::warn!(
            buf_width,
            needed,
            "screenshot: readback buffer smaller than footprint"
        );
        return;
    }
    let hmem = {
        let mut data = std::ptr::null_mut();
        let read_range = D3D12_RANGE {
            Begin: offset,
            End: needed,
        };
        // SAFETY: the GPU copy into `shot.buffer` has finished, and `read_range`
        // lies within the buffer's allocation.
        if let Err(e) = unsafe { shot.buffer.Map(0, Some(&read_range), Some(&mut data)) } {
            tracing::warn!(error = %e, "screenshot: could not map readback buffer");
            return;
        }
        // SAFETY: mapped for at least `needed` bytes starting at `data`.
        let src = unsafe { std::slice::from_raw_parts(data.cast::<u8>().add(offset), span) };
        if shot.file {
            let mut pixels = vec![0; width * height * 4];
            convert_to_bgra_bottom_up(
                src,
                [width, height, pitch],
                texel,
                crate::hdr::paper_white(),
                &mut pixels,
            );
            let written = D3D12_RANGE { Begin: 0, End: 0 };
            // SAFETY: this branch owns the mapping and returns immediately.
            unsafe { shot.buffer.Unmap(0, Some(&written)) };
            if let Some(frame) = shot.rolling {
                drop(shot);
                save_recent(frame, width, height, pixels);
                return;
            }
            drop(shot);
            let dir = std::env::var_os("JAXE_SCREENSHOTS")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::path::PathBuf::from(
                        std::env::var_os("JAXE_LAUNCHER_DIR").unwrap_or_default(),
                    )
                    .join("screenshots")
                });
            match save_png(&dir, width, height, &pixels) {
                Ok(path) => {
                    tracing::info!(path=%path.display(),"screenshot saved");
                    show_note("Screenshot saved");
                }
                Err(e) => {
                    tracing::warn!(%e,"saving screenshot");
                    show_note("Screenshot failed");
                }
            }
            return;
        }
        let hmem = build_dib_hglobal(
            src,
            [width, height, pitch],
            texel,
            crate::hdr::paper_white(),
        );
        let written = D3D12_RANGE { Begin: 0, End: 0 };
        // SAFETY: matches `Map` above; the CPU wrote nothing to the readback buffer.
        unsafe { shot.buffer.Unmap(0, Some(&written)) };
        hmem
    };
    // Release the D3D12 readback buffer before touching the clipboard or sleeping
    // for the confirmation toast.
    drop(shot);
    let Some(hmem) = hmem else {
        return;
    };
    if !set_clipboard_dib(hmem) {
        return;
    }
    tracing::info!(
        width = f.Width,
        height = f.Height,
        "screenshot: copied frame to clipboard"
    );
    show_note("Screenshot copied");
}

fn build_dib_hglobal(
    src: &[u8],
    [width, height, pitch]: [usize; 3],
    texel: Texel,
    paper_white: f32,
) -> Option<HGLOBAL> {
    let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let pixel_bytes = width.checked_mul(height)?.checked_mul(4)?;
    let image_size = u32::try_from(pixel_bytes).ok()?;
    let total_size = header_size.checked_add(pixel_bytes)?;
    let header = BITMAPINFOHEADER {
        biSize: header_size as u32,
        biWidth: width as i32,
        // Positive height marks a bottom-up DIB, accepted by every Windows paste target.
        biHeight: height as i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: image_size,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    // SAFETY: plain movable global allocation for Win32 clipboard ownership transfer.
    let hmem = match unsafe { GlobalAlloc(GMEM_MOVEABLE, total_size) } {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!(error = %e, total_size, "screenshot: GlobalAlloc failed");
            return None;
        }
    };
    // SAFETY: `hmem` is a valid global handle just allocated above.
    let ptr = unsafe { GlobalLock(hmem) };
    if ptr.is_null() {
        tracing::warn!("screenshot: GlobalLock failed");
        // SAFETY: `hmem` was never transferred to the clipboard.
        let _ = unsafe { GlobalFree(Some(hmem)) };
        return None;
    }
    // SAFETY: `ptr` is writable for `total_size = header_size + pixel_bytes` bytes.
    unsafe {
        ptr.cast::<BITMAPINFOHEADER>().write_unaligned(header);
        let dst = std::slice::from_raw_parts_mut(ptr.cast::<u8>().add(header_size), pixel_bytes);
        convert_to_bgra_bottom_up(src, [width, height, pitch], texel, paper_white, dst);
        // `GlobalUnlock` returns FALSE (0) with `NO_ERROR` when the lock count
        // reaches zero, so ignore the `Result` wrapper.
        let _ = GlobalUnlock(hmem);
    }
    Some(hmem)
}

fn set_clipboard_dib(hmem: HGLOBAL) -> bool {
    let _guard = CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner());
    let mut opened = false;
    for attempt in 0..10 {
        // SAFETY: passing `None` associates the clipboard with the current task;
        // static `HGLOBAL` data stays valid after the clipboard is closed.
        if unsafe { OpenClipboard(None) }.is_ok() {
            opened = true;
            break;
        }
        if attempt + 1 < 10 {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    if !opened {
        tracing::warn!("screenshot: OpenClipboard failed after retries");
        // SAFETY: `hmem` was not transferred to the clipboard.
        let _ = unsafe { GlobalFree(Some(hmem)) };
        return false;
    }
    // SAFETY: the clipboard is open on this thread.
    let ok = unsafe {
        if let Err(e) = EmptyClipboard() {
            tracing::warn!(error = %e, "screenshot: EmptyClipboard failed");
            false
        } else if let Err(e) = SetClipboardData(CF_DIB, Some(HANDLE(hmem.0))) {
            tracing::warn!(error = %e, "screenshot: SetClipboardData failed");
            false
        } else {
            true
        }
    };
    // SAFETY: matches the `OpenClipboard` above.
    let _ = unsafe { CloseClipboard() };
    if !ok {
        // SAFETY: `SetClipboardData` did not take ownership of `hmem`.
        let _ = unsafe { GlobalFree(Some(hmem)) };
    }
    ok
}

fn save_png(
    dir: &std::path::Path,
    width: usize,
    height: usize,
    bgra: &[u8],
) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    let mut raw = Vec::with_capacity((width * 3 + 1) * height);
    for row in bgra.chunks_exact(width * 4).rev() {
        raw.push(0);
        for p in row.chunks_exact(4) {
            raw.extend([p[2], p[1], p[0]]);
        }
    }
    let bytes = crate::capture::encode_rgb(width as u32, height as u32, &raw)?;
    std::fs::create_dir_all(dir)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let path = dir.join(format!(
        "Jaxe-{}-{}.png",
        now.as_nanos(),
        crate::frame::current()
    ));
    std::fs::File::create_new(&path)?.write_all(&bytes)?;
    Ok(path)
}

#[test]
fn disk_shot_preserves_odd_full_resolution_and_uses_a_new_name() {
    let dir = std::env::temp_dir().join(format!("jaxe-shot-{}", std::process::id()));
    let file = save_png(&dir, 13, 7, &[127; 13 * 7 * 4]).unwrap();
    let png = std::fs::read(&file).unwrap();
    assert_eq!(&png[16..24], &[0, 0, 0, 13, 0, 0, 0, 7]);
    std::fs::remove_file(file).unwrap();
    let _ = std::fs::remove_dir(dir);
}

fn show_note(text: &str) {
    let id = crate::overlay::notice(text);
    std::thread::sleep(NOTE_DURATION);
    crate::overlay::hide_top_if(id);
}

/// Converts top-down `src` rows (laid out as `texel` with `pitch` bytes per
/// row) into bottom-up opaque 8-bit BGRA rows in `dst`.
fn convert_to_bgra_bottom_up(
    src: &[u8],
    [width, height, pitch]: [usize; 3],
    texel: Texel,
    paper_white: f32,
    dst: &mut [u8],
) {
    let dst_pitch = width * 4;
    match texel {
        Texel::Bgra8 => {
            for y in 0..height {
                let src_row = &src[y * pitch..y * pitch + dst_pitch];
                let dst_y = height - 1 - y;
                let dst_row = &mut dst[dst_y * dst_pitch..(dst_y + 1) * dst_pitch];
                for (s, d) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                    d[0] = s[0];
                    d[1] = s[1];
                    d[2] = s[2];
                    d[3] = 255;
                }
            }
        }
        Texel::Rgba8 => {
            for y in 0..height {
                let src_row = &src[y * pitch..y * pitch + dst_pitch];
                let dst_y = height - 1 - y;
                let dst_row = &mut dst[dst_y * dst_pitch..(dst_y + 1) * dst_pitch];
                for (s, d) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            }
        }
        Texel::Rgb10a2 => {
            let ten_to_eight = |v: u32| ((v * 255 + 511) / 1023) as u8;
            for y in 0..height {
                let src_row = &src[y * pitch..y * pitch + dst_pitch];
                let dst_y = height - 1 - y;
                let dst_row = &mut dst[dst_y * dst_pitch..(dst_y + 1) * dst_pitch];
                for (s, d) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                    let w = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                    d[0] = ten_to_eight((w >> 20) & 0x3FF);
                    d[1] = ten_to_eight((w >> 10) & 0x3FF);
                    d[2] = ten_to_eight(w & 0x3FF);
                    d[3] = 255;
                }
            }
        }
        Texel::Rgb10a2Pq => {
            let pq_nits = pq_decode_lut();
            let srgb = srgb_lut();
            let inv_white = 1.0 / paper_white.max(1.0);
            for y in 0..height {
                let src_row = &src[y * pitch..y * pitch + dst_pitch];
                let dst_y = height - 1 - y;
                let dst_row = &mut dst[dst_y * dst_pitch..(dst_y + 1) * dst_pitch];
                for (s, d) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                    let w = u32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                    let nr = pq_nits[(w & 0x3FF) as usize];
                    let ng = pq_nits[((w >> 10) & 0x3FF) as usize];
                    let nb = pq_nits[((w >> 20) & 0x3FF) as usize];
                    // Rec.2020 linear nits -> Rec.709 linear scaled to paper white,
                    // matching `crate::planes`'s SDR fallback.
                    let lr =
                        (1.6604910 * nr - 0.5876411 * ng - 0.0728499 * nb).max(0.0) * inv_white;
                    let lg =
                        (-0.1245505 * nr + 1.1328999 * ng - 0.0083494 * nb).max(0.0) * inv_white;
                    let lb =
                        (-0.0181508 * nr - 0.1005789 * ng + 1.1187297 * nb).max(0.0) * inv_white;
                    d[0] = srgb_from_lut(srgb, tone_map_sdr(lb));
                    d[1] = srgb_from_lut(srgb, tone_map_sdr(lg));
                    d[2] = srgb_from_lut(srgb, tone_map_sdr(lr));
                    d[3] = 255;
                }
            }
        }
        Texel::Rgba16f => {
            let src_row_bytes = width * 8;
            let srgb = srgb_lut();
            for y in 0..height {
                let src_row = &src[y * pitch..y * pitch + src_row_bytes];
                let dst_y = height - 1 - y;
                let dst_row = &mut dst[dst_y * dst_pitch..(dst_y + 1) * dst_pitch];
                for (s, d) in src_row.chunks_exact(8).zip(dst_row.chunks_exact_mut(4)) {
                    let r = half_to_f32(u16::from_le_bytes([s[0], s[1]]));
                    let g = half_to_f32(u16::from_le_bytes([s[2], s[3]]));
                    let b = half_to_f32(u16::from_le_bytes([s[4], s[5]]));
                    d[0] = srgb_from_lut(srgb, b);
                    d[1] = srgb_from_lut(srgb, g);
                    d[2] = srgb_from_lut(srgb, r);
                    d[3] = 255;
                }
            }
        }
    }
}

/// Decodes an IEEE 754 binary16 half-precision float into an `f32`.
fn half_to_f32(h: u16) -> f32 {
    let sign = u32::from(h & 0x8000) << 16;
    let exp = u32::from((h >> 10) & 0x1F);
    let mant = u32::from(h & 0x03FF);
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut e = 127 - 14;
            let mut m = mant;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | (0xFF << 23) | (mant << 13)
    } else {
        sign | ((exp + (127 - 15)) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

/// ST 2084 (PQ) inverse EOTF: signal in `0..=1` to linear luminance in nits.
fn pq_decode_nits(pq: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 4096.0 * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 4096.0 * 32.0;
    const C3: f32 = 2392.0 / 4096.0 * 32.0;
    let p = pq.max(0.0).powf(1.0 / M2);
    let num = (p - C1).max(0.0);
    let den = (C2 - C3 * p).max(1e-6);
    (num / den).powf(1.0 / M1) * 10_000.0
}

/// Cached ST 2084 decode table for all 1024 10-bit PQ codes.
fn pq_decode_lut() -> &'static [f32; 1024] {
    static LUT: OnceLock<Box<[f32; 1024]>> = OnceLock::new();
    LUT.get_or_init(|| {
        let vals: Vec<f32> = (0..1024)
            .map(|i| pq_decode_nits(i as f32 / 1023.0))
            .collect();
        vals.into_boxed_slice().try_into().expect("1024 entries")
    })
}

/// Soft highlight shoulder matching `crate::planes`: leaves values up to
/// `SDR_KNEE` linear and smoothly compresses HDR highlights toward 1.0.
fn tone_map_sdr(x: f32) -> f32 {
    const SDR_KNEE: f32 = 0.75;
    if !x.is_finite() || x <= 0.0 {
        0.0
    } else if x <= SDR_KNEE {
        x
    } else {
        SDR_KNEE + (1.0 - SDR_KNEE) * (1.0 - (-((x - SDR_KNEE) / (1.0 - SDR_KNEE))).exp())
    }
}

/// Cached linear `[0, 1]` to 8-bit sRGB lookup table.
fn srgb_lut() -> &'static [u8; SRGB_STEPS + 1] {
    static LUT: OnceLock<Box<[u8; SRGB_STEPS + 1]>> = OnceLock::new();
    LUT.get_or_init(|| {
        let vals: Vec<u8> = (0..=SRGB_STEPS)
            .map(|i| {
                let v = i as f32 / SRGB_STEPS as f32;
                let c = if v <= 0.003_130_8 {
                    12.92 * v
                } else {
                    1.055 * v.powf(1.0 / 2.4) - 0.055
                };
                (c * 255.0).round().clamp(0.0, 255.0) as u8
            })
            .collect();
        vals.into_boxed_slice()
            .try_into()
            .expect("SRGB_STEPS + 1 entries")
    })
}

#[inline]
fn srgb_from_lut(lut: &[u8; SRGB_STEPS + 1], v: f32) -> u8 {
    // NaN and below zero black; one and above (infinity too) white.
    if v.is_nan() || v <= 0.0 {
        0
    } else if v >= 1.0 {
        255
    } else {
        lut[(v * SRGB_STEPS as f32).round() as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba8_and_bgra8_flip_bottom_up_with_padded_pitch() {
        // 2x2 image with pitch 256; total buffer length is `1 * 256 + 8` (smaller than `2 * 256`).
        let mut src = vec![0u8; 256 + 8];
        // Top row: red (alpha 0), green (alpha 42).
        src[0..4].copy_from_slice(&[255, 0, 0, 0]);
        src[4..8].copy_from_slice(&[0, 255, 0, 42]);
        // Bottom row: blue (alpha 10), white (alpha 200).
        src[256..260].copy_from_slice(&[0, 0, 255, 10]);
        src[260..264].copy_from_slice(&[255, 255, 255, 200]);

        let mut dst = vec![0u8; 2 * 2 * 4];
        convert_to_bgra_bottom_up(&src, [2, 2, 256], Texel::Rgba8, 150.0, &mut dst);
        // DIB row 0 is source bottom row (BGRA, opaque alpha).
        assert_eq!(&dst[0..8], &[255, 0, 0, 255, 255, 255, 255, 255]);
        // DIB row 1 is source top row (BGRA, opaque alpha).
        assert_eq!(&dst[8..16], &[0, 0, 255, 255, 0, 255, 0, 255]);

        let mut dst_bgra = vec![0u8; 2 * 2 * 4];
        convert_to_bgra_bottom_up(&src, [2, 2, 256], Texel::Bgra8, 150.0, &mut dst_bgra);
        assert_eq!(&dst_bgra[0..8], &[0, 0, 255, 255, 255, 255, 255, 255]);
        assert_eq!(&dst_bgra[8..16], &[255, 0, 0, 255, 0, 255, 0, 255]);
    }

    #[test]
    fn rgb10a2_converts_channels_to_8bit_bgra() {
        let pack = |r: u32, g: u32, b: u32| (r | (g << 10) | (b << 20) | (3 << 30)).to_le_bytes();
        let mut src = Vec::new();
        src.extend_from_slice(&pack(1023, 513, 0));
        let mut dst = [0u8; 4];
        convert_to_bgra_bottom_up(&src, [1, 1, 4], Texel::Rgb10a2, 150.0, &mut dst);
        assert_eq!(dst, [0, 128, 255, 255]);
    }

    #[test]
    fn rgb10a2_pq_inverts_pq_and_tone_maps_highlights() {
        let mid_nits = 75.0; // Half of 150-nit paper white -> 0.5 linear (below SDR knee).
        let mid_code = (crate::hdr::pq_encode_nits(mid_nits) * 1023.0).round() as u32;
        let peak_code = (crate::hdr::pq_encode_nits(2000.0) * 1023.0).round() as u32;
        let pack = |c: u32| (c | (c << 10) | (c << 20) | (3 << 30)).to_le_bytes();
        let mut src = Vec::new();
        src.extend_from_slice(&pack(mid_code));
        src.extend_from_slice(&pack(peak_code));
        let mut dst = [0u8; 8];
        convert_to_bgra_bottom_up(&src, [2, 1, 8], Texel::Rgb10a2Pq, 150.0, &mut dst);
        // 0.5 linear in sRGB is ~188.
        assert!((185..=191).contains(&dst[0]), "mid grey got {}", dst[0]);
        assert_eq!(dst[0], dst[1]);
        assert_eq!(dst[1], dst[2]);
        assert_eq!(dst[3], 255);
        // 2000 nits compresses cleanly near 255 without wrapping or NaN.
        assert!(
            dst[4] >= 250 && dst[7] == 255,
            "highlight got {:?}",
            &dst[4..8]
        );
    }

    #[test]
    fn rgba16f_decodes_half_and_encodes_srgb() {
        // 0.5 half = 0x3800, 1.0 half = 0x3C00, -1.0 half = 0xBC00, NaN = 0x7E00.
        let mut src = Vec::new();
        for h in [
            0x3C00u16, 0x3800, 0x0000, 0x3C00, 0xBC00, 0x7E00, 0x7C00, 0x0000,
        ] {
            src.extend_from_slice(&h.to_le_bytes());
        }
        let mut dst = [0u8; 8];
        convert_to_bgra_bottom_up(&src, [2, 1, 16], Texel::Rgba16f, 150.0, &mut dst);
        assert_eq!(dst[0..4], [0, 188, 255, 255]);
        assert_eq!(dst[4..8], [255, 0, 0, 255]);
        assert!((half_to_f32(0x0001) - 2.0f32.powi(-24)).abs() < 1e-12);
    }

    #[test]
    fn texel_for_maps_swap_chain_formats() {
        assert_eq!(
            texel_for(DXGI_FORMAT_R8G8B8A8_UNORM, false),
            Some(Texel::Rgba8)
        );
        assert_eq!(
            texel_for(DXGI_FORMAT_B8G8R8A8_UNORM, false),
            Some(Texel::Bgra8)
        );
        assert_eq!(
            texel_for(DXGI_FORMAT_R10G10B10A2_UNORM, false),
            Some(Texel::Rgb10a2)
        );
        assert_eq!(
            texel_for(DXGI_FORMAT_R10G10B10A2_UNORM, true),
            Some(Texel::Rgb10a2Pq)
        );
        assert_eq!(
            texel_for(DXGI_FORMAT_R16G16B16A16_FLOAT, false),
            Some(Texel::Rgba16f)
        );
    }
}
