//! Opt-in Shift+2 readback of the HDR scene, visible bloom and SDR output.
//! Match by engine frame ID. Missing stages stay missing.
use crate::{
    barriers,
    host::{HostList, host},
    hostmem::Pool,
};
use jaxe_shader::{ResourceType, RootType, UsedResource};
use std::{
    io::Write,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

pub(crate) const VISIBLE_BLOOM: &str = "84cab312955c0693";
const FRAMES: u64 = 64;
const WIDTH: u32 = 1024;
const HEIGHT: u32 = 320;
static ACTIVE: AtomicBool = AtomicBool::new(false);
static WINDOW: Mutex<Option<Window>> = Mutex::new(None);

struct Window {
    dir: Arc<PathBuf>,
    start: u64,
    latest: Option<u64>,
    screen: Option<u64>,
}

impl Window {
    fn expired(&self, frame: u64) -> bool {
        frame.saturating_sub(self.start) >= FRAMES
    }

    fn next(&mut self, frame: u64) -> bool {
        if frame < self.start
            || self.expired(frame)
            || self.latest.is_some_and(|last| frame <= last)
        {
            return false;
        }
        self.latest = Some(frame);
        self.screen = Some(frame);
        true
    }
}

pub(crate) fn request() {
    let Some(dir) = std::env::var_os("JAXE_LAMP_TRACE_DIR") else {
        return;
    };
    let root = PathBuf::from(dir);
    if !root.is_absolute()
        || !matches!(root.components().next(), Some(std::path::Component::Prefix(p))
            if matches!(p.kind(), std::path::Prefix::Disk(_)))
        || !root.is_dir()
    {
        tracing::warn!("lamp trace needs an existing directory on a local drive");
        return;
    }
    let mut slot = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    let start = crate::frame::current();
    if slot.as_ref().is_some_and(|w| !w.expired(start)) {
        return;
    }
    let dir = root.join(format!("lamps-{}-{}", std::process::id(), start));
    if let Err(error) = std::fs::create_dir(&dir) {
        tracing::warn!(%error, "could not create lamp trace");
        return;
    }
    tracing::info!(path=%dir.display(), "lamp trace armed for up to 64 frames");
    *slot = Some(Window {
        dir: Arc::new(dir),
        start,
        latest: None,
        screen: None,
    });
    ACTIVE.store(true, Ordering::Release);
}

pub(crate) struct Frame {
    dir: Arc<PathBuf>,
    id: u64,
}

#[inline]
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

// Expire on presentation too, even when no supported bloom pass ran.
fn sample(screen: bool) -> Option<Frame> {
    if !active() {
        return None;
    }
    let id = crate::frame::current();
    let mut slot = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    let w = slot.as_mut()?;
    if w.expired(id) {
        if w.latest.is_none() {
            tracing::warn!("lamp trace ended without a compatible bloom pass");
        }
        *slot = None;
        ACTIVE.store(false, Ordering::Release);
        return None;
    }
    if screen {
        if w.screen != Some(id) {
            return None;
        }
        w.screen = None;
    } else if !w.next(id) {
        return None;
    }
    Some(Frame {
        dir: w.dir.clone(),
        id,
    })
}

pub(crate) fn screen() -> Option<Frame> {
    sample(true)
}

fn region(width: u64, height: u32, half: bool) -> Option<D3D12_BOX> {
    let scale = if half { 2 } else { 1 };
    let (w, h) = (WIDTH / scale, HEIGHT / scale);
    // Derive both origins from half resolution so they align exactly.
    let ratio = 2 / scale;
    let cols = u32::try_from(width).ok()? / ratio;
    let rows = height / ratio;
    let left = cols.checked_sub(WIDTH / 2)? / 2 * ratio;
    let top = (rows / 2 - rows / 12).checked_sub(HEIGHT / 4)? * ratio;
    Some(D3D12_BOX {
        left,
        top,
        front: 0,
        right: left + w,
        bottom: top + h,
        back: 1,
    })
}

struct Image {
    buffer: ID3D12Resource,
    bytes: usize,
    file: PathBuf,
}

impl Image {
    fn save(self) -> std::io::Result<()> {
        let mut data = std::ptr::null_mut();
        // SAFETY: this worker owns the buffer after GPU completion. The
        // footprint is tightly packed and the allocation covers every row.
        unsafe { self.buffer.Map(0, None, Some(&mut data)) }.map_err(std::io::Error::other)?;
        if data.is_null() {
            return Err(std::io::Error::other("null readback"));
        }
        let pixels = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), self.bytes) };
        let result = std::fs::File::create_new(self.file).and_then(|mut f| f.write_all(pixels));
        unsafe {
            self.buffer
                .Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }))
        };
        result
    }
}

// Lists may be reset without submission. Only arm the copy on submit.
// The present path uses the same lifetime as ordinary screenshots.
pub(crate) struct Readback {
    image: Option<Image>,
    submitted: Arc<AtomicBool>,
}
impl Readback {
    pub(crate) fn arm(&self) {
        self.submitted.store(true, Ordering::Release);
    }
}
impl Drop for Readback {
    fn drop(&mut self) {
        if !self.submitted.load(Ordering::Acquire) {
            return;
        }
        let Some(image) = self.image.take() else {
            return;
        };
        static TX: OnceLock<Option<mpsc::SyncSender<Image>>> = OnceLock::new();
        let tx = TX.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Image>(24);
            std::thread::Builder::new()
                .name("lamp-trace".into())
                .spawn(move || {
                    for image in rx {
                        if let Err(error) = image.save() {
                            tracing::warn!(%error,"lamp trace write failed");
                        }
                    }
                })
                .ok()
                .map(|_| tx)
        });
        if tx.as_ref().is_none_or(|tx| tx.try_send(image).is_err()) {
            tracing::warn!("lamp trace writer unavailable or full, dropped a stage");
        }
    }
}

impl Frame {
    fn copy(
        &self,
        list: &ID3D12GraphicsCommandList,
        texture: &ID3D12Resource,
        stage: &str,
        format: DXGI_FORMAT,
        half: bool,
    ) -> Option<Readback> {
        // SAFETY: the caller holds the live source texture through submission.
        let d = unsafe { texture.GetDesc() };
        let fp16 = stage == "source" && d.Format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
            || (!fp16 && d.Format != format)
            || d.SampleDesc.Count != 1
            || d.DepthOrArraySize != 1
        {
            return None;
        }
        let rect = region(d.Width, d.Height, half)?;
        let pitch = (if fp16 { 8 } else { 4 }) * (rect.right - rect.left);
        let bytes = pitch * (rect.bottom - rect.top);
        let buffer = host()?.read_back_buffer(Pool::ReadBack, bytes.into())?;
        let file = self.dir.join(format!(
            "{:06}-{stage}-{}-{}x{}.bin",
            self.id, d.Format.0, d.Width, d.Height
        ));
        crate::lighting_probe::copy_region(list, texture, &buffer, d.Format, 0, rect, 0, pitch);
        Some(Readback {
            image: Some(Image {
                buffer,
                bytes: bytes as usize,
                file,
            }),
            submitted: Arc::new(AtomicBool::new(false)),
        })
    }

    pub(crate) fn display(
        &self,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
    ) -> Option<Readback> {
        self.copy(list, back, "screen", DXGI_FORMAT_R8G8B8A8_UNORM, false)
    }

    fn stage(&self, list: &HostList, tex: &ID3D12Resource, label: &str) {
        let bloom = label != "source";
        // The non-depth SRV layout includes COPY_SOURCE. Transition
        // only the UAV and restore it before the next dispatch.
        let pair = bloom.then(|| barriers::read_first(tex, 8, false)).flatten();
        if let Some([a, _]) = &pair {
            barriers::record_textures(&list.list, std::slice::from_ref(a));
        }
        let format = if bloom {
            DXGI_FORMAT_R11G11B10_FLOAT
        } else {
            DXGI_FORMAT_R9G9B9E5_SHAREDEXP
        };
        let image = self.copy(
            &list.list,
            tex,
            label,
            format,
            bloom,
        );
        if let Some([_, b]) = &pair {
            barriers::record_textures(&list.list, std::slice::from_ref(b));
        }
        if let Some(image) = image {
            list.keep(tex);
            let submitted = image.submitted.clone();
            list.defer_host(move || submitted.store(true, Ordering::Release));
            list.hold(Box::new(image));
        }
    }
}

fn layout(replaced: bool, used: &[UsedResource]) -> bool {
    let has = |word, kind| {
        used.iter().any(|u| {
            u.root == RootType::Table
                && u.slot == 1
                && u.table_offset_dwords == word
                && u.kind == kind
        })
    };
    !replaced
        && has(0, ResourceType::Srv)
        && has(8, ResourceType::Srv)
        && has(16, ResourceType::Uav)
}

pub(crate) fn capture(
    list: &HostList,
    replaced: bool,
    used: &[UsedResource],
    table: u64,
    groups: [u32; 3],
) -> bool {
    use crate::reflection::table_texture;
    if barriers::legacy::enabled() || !layout(replaced, used) {
        return false;
    }
    let (Some(input), Some(output)) = (
        table_texture(table, 8, false),
        table_texture(table, 16, true),
    ) else {
        return false;
    };
    record(list, &input.texture, &output.texture, groups)
}

fn record(list: &HostList, input: &ID3D12Resource, output: &ID3D12Resource, groups: [u32; 3]) -> bool {
    // SAFETY: the live mip-zero views belong to the dispatch just recorded.
    let [src, dst] = unsafe { [input.GetDesc(), output.GetDesc()] };
    if !eligible(src, dst, groups) {
        return false;
    }
    let trace = sample(false);
    if let Some(frame) = &trace {
        frame.stage(list, input, "source");
        if crate::headlights::enabled() {
            frame.stage(list, output, "before");
        }
    }
    let changed = crate::headlights::enabled() && crate::headlights::after(list, input, output, dst);
    if let Some(frame) = trace {
        frame.stage(list, output, "bloom");
    }
    changed
}

fn eligible(src: D3D12_RESOURCE_DESC, dst: D3D12_RESOURCE_DESC, groups: [u32; 3]) -> bool {
    [src,dst].iter().all(|v| v.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && v.DepthOrArraySize == 1 && v.SampleDesc.Count == 1)
        && matches!(src.Format, DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R9G9B9E5_SHAREDEXP)
        && dst.Format == DXGI_FORMAT_R11G11B10_FLOAT
        && !src.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
        && dst.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
        && dst.Width == src.Width / 2 && dst.Height == src.Height / 2
        && region(src.Width,src.Height,false).is_some()
        // The 16x16 group has a one-texel apron on each side.
        && groups == [(dst.Width as u32).div_ceil(14), dst.Height.div_ceil(14), 1]
}

#[cfg(test)]
mod gpu_test;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trace_crops_align_with_bloom_and_reject_small_frames() {
        for (x, y) in [(2560, 1440), (1920, 1080), (3840, 2160), (1366, 768)] {
            let a = region(x, y, false).unwrap();
            let b = region(x / 2, y / 2, true).unwrap();
            assert_eq!(
                (a.left, a.top, a.right, a.bottom),
                (2 * b.left, 2 * b.top, 2 * b.right, 2 * b.bottom)
            );
            assert!(a.right as u64 <= x && a.bottom <= y);
        }
        assert!(region(800, 600, false).is_none());
        assert!(region(1280, 260, false).is_none());
    }
    #[test]
    fn skips_duplicates_and_bounds_capture_even_with_gaps() {
        let mut w = Window {
            dir: Arc::default(),
            start: 105,
            latest: None,
            screen: None,
        };
        assert!(w.next(105));
        assert!(!w.next(105));
        assert!(!w.next(104));
        assert!(w.next(168));
        assert!(!w.next(169));
    }
    #[test]
    fn only_the_native_visible_bloom_layout_matches() {
        use ResourceType::{Srv, Uav};
        let views = [(0, Srv), (8, Srv), (16, Uav)].map(|(word, kind)| UsedResource {
            kind,
            root: RootType::Table,
            table_offset_dwords: word,
            lower_bound: 0,
            stride: 8,
            dwords: 8,
            user_data: 0,
            slot: 1,
        });
        assert!(layout(false, &views));
        assert!(!layout(true, &views));
        assert!(!layout(false, &views[1..]));
        let mut dst = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1280,
            Height: 720,
            DepthOrArraySize: 1,
            Format: DXGI_FORMAT_R11G11B10_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let src = D3D12_RESOURCE_DESC {
            Width: 2560,
            Format: DXGI_FORMAT_R9G9B9E5_SHAREDEXP,
            Height: 1440,
            ..dst
        };
        assert!(super::eligible(src, dst, [92, 52, 1]));
        assert!(super::eligible(
            D3D12_RESOURCE_DESC {
                Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                ..src
            },
            dst,
            [92, 52, 1]
        ));
        assert!(!super::eligible(
            D3D12_RESOURCE_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ..src
            },
            dst,
            [92, 52, 1]
        ));
        assert!(!super::eligible(src, dst, [80, 45, 1]));
        assert!(!super::eligible(src, dst, [92, 52, 2]));
        assert!(!super::eligible(dst, dst, [92, 52, 1]));
        let private = D3D12_RESOURCE_DESC {
            Flags: D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE,
            ..src
        };
        assert!(!super::eligible(private, dst, [92, 52, 1]));
        dst.Format = DXGI_FORMAT_R32_UINT;
        assert!(!super::eligible(src, dst, [92, 52, 1]));
    }
}
