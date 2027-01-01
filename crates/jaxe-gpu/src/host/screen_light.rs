//! Opt-in SDR screen-space approximation. Direct owns both textures.
//! Only private, decaying buffers cross queues. Reuse follows completion
//! of the matching presentation slot, including its final copy.
use super::{Host, fail};
use crate::{hostmem::Pool, rt};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicU64, Ordering},
};
use windows::{
    Win32::Graphics::{Direct3D12::*, Dxgi::Common::*},
    core::Interface,
};

pub(crate) mod replay;

const SOURCE: &str = include_str!("screen_light.hlsl");

// Capture the depth subresource while the upscaler owns it. A submitted
// copy is consumed at most once. Never borrow the frame generator's queue.
const HEADER: u64 = 512;
struct Plane {
    data: ID3D12Resource,
    bytes: u64,
    render: [u32; 2],
}
static POOL: std::sync::Mutex<Vec<Arc<Plane>>> = std::sync::Mutex::new(Vec::new());
struct Pending<T> {
    recorded: Vec<(usize, T)>,
    ready: Option<T>,
}
impl<T> Pending<T> {
    fn new() -> Self {
        Self { recorded: Vec::new(), ready: None }
    }

    fn discard(&mut self, key: usize) {
        self.recorded.retain(|(k, _)| *k != key);
    }

    fn submit(&mut self, key: usize) {
        if let Some(i) = self.recorded.iter().position(|(k, _)| *k == key) {
            self.ready = Some(self.recorded.remove(i).1);
        }
    }
}

type Captures = Pending<Arc<Plane>>;
static STATE: OnceLock<std::sync::Mutex<Captures>> = OnceLock::new();
fn pending() -> std::sync::MutexGuard<'static, Captures> {
    STATE.get_or_init(|| std::sync::Mutex::new(Captures::new()))
        .lock().unwrap_or_else(|e| e.into_inner())
}

// A list address can be used again without another upscaler dispatch.
// Only unpublished captures belong to the recording being discarded.
pub(crate) fn discard(key: usize) {
    if let Some(state) = STATE.get() {
        state.lock().unwrap_or_else(|e| e.into_inner()).discard(key);
    }
}

#[test]
fn reset_drops_an_unsubmitted_capture_but_keeps_submitted_depth() {
    let mut p = Pending::new();
    p.recorded.extend([(10, 1), (20, 2)]);
    p.discard(10);
    p.submit(10);
    assert_eq!(p.ready, None);
    p.submit(20);
    p.discard(20);
    assert_eq!(p.ready.take(), Some(2));
    p.submit(20);
    assert_eq!(p.ready.take(), None);
    p.recorded.push((10, 3));
    p.submit(10);
    assert_eq!(p.ready, Some(3));
}

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        (crate::frame_work::screen_tier().is_some()
            || std::env::var("JAXE_SCREEN_LIGHT").as_deref() == Ok("1"))
            && crate::frame_work::ray_setting().is_some_and(|s| s.eq_ignore_ascii_case("off"))
            && !crate::queues::one()
            && crate::queues::hw_compute()
    })
}

pub(crate) fn depth_requested() -> bool {
    enabled() || super::character::active()
}

fn parameters(render: [u32; 2], planes: [f32; 2], fov: f32, inverse: bool) -> Option<[u32; 8]> {
    let [w, h] = render;
    let near = planes[0].min(planes[1]);
    let far = planes[0].max(planes[1]);
    if !(1..=4096).contains(&w)
        || !(1..=2160).contains(&h)
        || !(0.01..3.1).contains(&fov)
        || near <= 0.0
        || far <= near
        || !far.is_finite()
        || !near.is_finite()
    {
        return None;
    }
    Some([
        w,
        h,
        (w * 4).next_multiple_of(256),
        u32::from(inverse),
        near.to_bits(),
        far.to_bits(),
        (0.5 * fov).tan().to_bits(),
        0,
    ])
}

fn acquire(h: &Host, render: [u32; 2], size: u64) -> Option<Arc<Plane>> {
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    pool.retain(|p| p.render == render || Arc::strong_count(p) != 1);
    if let Some(p) = pool
        .iter()
        .find(|p| p.render == render && Arc::strong_count(p) == 1)
    {
        return Some(p.clone());
    }
    // A character pass also holds the plane on the presenting list.
    // Allow two further in-flight captures only while it is registered.
    let limit = if super::character::active() { 6 } else { 4 };
    if pool.len() >= limit {
        return None;
    }
    let p = Arc::new(Plane {
        data: h.uav_buffer(Pool::Copies, size)?,
        bytes: size,
        render,
    });
    pool.push(p.clone());
    Some(p)
}

// Depth/stencil textures expose separate copy planes. Query subresource 0
// only. The shader consumes one 32-bit depth per pixel, never stencil.
fn depth_footprint(
    device: &ID3D12Device,
    desc: &D3D12_RESOURCE_DESC,
    params: [u32; 8],
) -> Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT> {
    let [w, height, pitch, ..] = params;
    if desc.Width != u64::from(w)
        || desc.Height != height
        || desc.SampleDesc.Count != 1
        || desc.DepthOrArraySize != 1
        || desc.MipLevels != 1
        || desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || !matches!(
            desc.Format,
            DXGI_FORMAT_R32_FLOAT
                | DXGI_FORMAT_R32_TYPELESS
                | DXGI_FORMAT_D32_FLOAT
                | DXGI_FORMAT_R32G8X24_TYPELESS
                | DXGI_FORMAT_D32_FLOAT_S8X24_UINT
        )
    {
        return None;
    }
    let mut placed = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let (mut rows, mut row_bytes) = (0, 0);
    // SAFETY: a single output for plane zero of this live texture.
    unsafe {
        device.GetCopyableFootprints(
            desc,
            0,
            1,
            HEADER,
            Some(&mut placed),
            Some(&mut rows),
            Some(&mut row_bytes),
            None,
        );
    }
    let fp = placed.Footprint;
    (placed.Offset == HEADER
        && fp.Width == w
        && fp.Height == height
        && fp.Depth == 1
        && fp.RowPitch == pitch
        && rows == height
        && row_bytes == u64::from(w) * 4
        && matches!(
            fp.Format,
            DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_D32_FLOAT
        ))
    .then_some(placed)
}

pub(crate) fn record(
    list: &super::HostList,
    key: usize,
    d: &crate::dlssfg::Dispatched,
) -> Option<()> {
    // Drop a recording that was reset and never submitted.
    discard(key);
    let source = crate::resource::host_resource(d.depth)?;
    // SAFETY: the title owns the depth named by this dispatch.
    let desc = unsafe { source.GetDesc() };
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| {
        tracing::info!(
            width=desc.Width, height=desc.Height, format=desc.Format.0,
            render=?d.render, planes=?d.planes, fov=d.fov, inverse=d.depth_inverted,
            "screen lighting depth input"
        )
    });
    let params = parameters(d.render, d.planes, d.fov, d.depth_inverted)?;
    let h = super::host()?;
    let footprint = depth_footprint(&h.device, &desc, params)?;
    let pitch = params[2];
    let size = HEADER + u64::from(pitch) * u64::from(params[1]);
    let plane = acquire(h, d.render, size)?;
    let (meta, ptr) = h.upload_buffer(Pool::Upload, 32)?;
    crate::list::uses(list, d.depth, 0x800);
    list.note_gpu_work();
    // SAFETY: metadata and full depth occupy disjoint, aligned ranges.
    // The title grants copy-source access here, just as for frame generation.
    unsafe {
        std::ptr::copy_nonoverlapping(params.as_ptr().cast::<u8>(), ptr, 32);
        meta.Unmap(0, None);
        list.list.CopyBufferRegion(&plane.data, 0, &meta, 0, 32);
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&plane.data),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        };
        list.list
            .CopyTextureRegion(&to, 0, 0, 0, &Work::texture(source), None);
    }
    list.keep(&meta);
    list.hold(Box::new(plane.clone()));
    let mut state = pending();
    // Reserve room for a new frame if lists are discarded.
    if state.recorded.len() >= 3 {
        state.recorded.remove(0);
    }
    state.recorded.push((key, plane));
    Some(())
}

pub(crate) fn submitted(lists: &[crate::object::This]) {
    if !depth_requested() && STATE.get().is_none() {
        return;
    }
    let mut state = pending();
    for &list in lists {
        state.submit(list as usize);
    }
}

#[derive(Clone)]
pub(super) struct Depth(Arc<Plane>);
impl Depth {
    pub(super) fn buffer(&self) -> &ID3D12Resource {
        &self.0.data
    }
}
pub(super) fn take() -> Option<Depth> {
    if STATE.get().is_none() {
        return None;
    }
    pending().ready.take().map(Depth)
}

struct Device {
    pass: rt::Pass,
    queue: ID3D12CommandQueue,
}
impl Device {
    fn new(h: &Host) -> Option<Self> {
        let pass = rt::pass(&h.device, "screen lighting", SOURCE, &rt::DECODE_ROOT)?;
        // SAFETY: dedicated native compute queue on the present device.
        let queue = unsafe {
            h.device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
                    ..Default::default()
                })
                .ok()?
        };
        Some(Self { pass, queue })
    }
}
// The consumer owns the wait. Other graphics submissions are free to run
// until the list that actually copies the shaded buffer is ready to submit.
#[must_use]
pub(super) struct Completion(ID3D12Fence, u64);
impl Completion {
    pub(super) fn wait(self, h: &Host) {
        let gfx = &h.queues[crate::queues::GRAPHICS];
        // SAFETY: send queued the compute signal before handing out this token.
        unsafe {
            gfx.Wait(&self.0, self.1)
                .unwrap_or_else(|e| fail(format_args!("lighting output fence {e}")));
        }
    }
}

pub(super) struct Work {
    device: Arc<Device>,
    shape: [u32; 4],
    format: DXGI_FORMAT,
    _alloc: ID3D12CommandAllocator,
    list: ID3D12CommandList,
    fence: ID3D12Fence,
    tick: AtomicU64,
    src: ID3D12Resource,
    dst: ID3D12Resource,
}
impl Work {
    fn new(h: &Host, device: Arc<Device>, format: DXGI_FORMAT, shape: [u32; 4]) -> Option<Self> {
        let [w, height, pitch, _] = shape;
        let size = pitch as u64 * height as u64;
        let src = h.uav_buffer(Pool::Copies, size * 2 + HEADER)?;
        let dst = h.uav_buffer(Pool::Copies, size)?;
        let kind = D3D12_COMMAND_LIST_TYPE_COMPUTE;
        // SAFETY: immutable list, both buffers retained through the final direct fence.
        unsafe {
            let alloc = h.device.CreateCommandAllocator(kind).ok()?;
            let cmd: ID3D12GraphicsCommandList = h
                .device
                .CreateCommandList(0, kind, &alloc, &device.pass.pso)
                .ok()?;
            cmd.SetComputeRootSignature(&device.pass.root);
            cmd.SetComputeRoot32BitConstants(0, 4, shape.as_ptr().cast(), 0);
            cmd.SetComputeRootShaderResourceView(1, src.GetGPUVirtualAddress());
            cmd.SetComputeRootUnorderedAccessView(2, dst.GetGPUVirtualAddress());
            cmd.Dispatch(w.div_ceil(8), height.div_ceil(8), 1);
            cmd.Close().ok()?;
            Some(Self {
                device,
                shape,
                format,
                _alloc: alloc,
                list: cmd.cast().ok()?,
                fence: h.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?,
                tick: AtomicU64::new(0),
                src,
                dst,
            })
        }
    }
    fn texture(texture: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
        D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: borrowed reference for one CopyTextureRegion call.
            pResource: unsafe { std::mem::transmute_copy(texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        }
    }
    fn buffer(&self, buffer: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
        let [w, h, pitch, _] = self.shape;
        D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: borrowed reference retained by the slot.
            pResource: unsafe { std::mem::transmute_copy(buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: self.format,
                        Width: w,
                        Height: h,
                        Depth: 1,
                        RowPitch: pitch,
                    },
                },
            },
        }
    }
    pub(super) fn input(&self, owner: &super::HostList, texture: &ID3D12Resource, depth: Depth) {
        let list = &owner.list;
        let offset = u64::from(self.shape[1]) * u64::from(self.shape[2]);
        // SAFETY: depth dimensions were checked against this slot by prepare.
        unsafe {
            list.CopyBufferRegion(&self.src, offset, &depth.0.data, 0, depth.0.bytes);
        }
        owner.hold(Box::new(depth.0));
        // SAFETY: same size and format family as the ordinary whole copy, source bracket active.
        unsafe {
            list.CopyTextureRegion(
                &self.buffer(&self.src),
                0,
                0,
                0,
                &Self::texture(texture),
                None,
            )
        }
    }
    pub(super) fn output(&self, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource) {
        // SAFETY: graphics waits for compute, back buffer is in COPY_DEST.
        unsafe {
            list.CopyTextureRegion(&Self::texture(back), 0, 0, 0, &self.buffer(&self.dst), None)
        }
    }
    pub(super) fn send(&self, h: &Host) -> Completion {
        static SENT: AtomicU64 = AtomicU64::new(0);
        let gfx = &h.queues[crate::queues::GRAPHICS];
        let q = &self.device.queue;
        let next = self.tick.fetch_add(2, Ordering::Relaxed) + 1;
        // SAFETY: signal before each wait. No CPU wait and no title resources on compute.
        unsafe {
            gfx.Signal(&self.fence, next)
                .and_then(|_| q.Wait(&self.fence, next))
                .unwrap_or_else(|e| fail(format_args!("lighting input fence {e}")));
            crate::paging::execute(q, &[Some(self.list.clone())]);
            q.Signal(&self.fence, next + 1)
                .unwrap_or_else(|e| fail(format_args!("lighting output signal {e}")));
        }
        let count = SENT.fetch_add(1, Ordering::Relaxed) + 1;
        if count.is_power_of_two() {
            tracing::info!(count, tier = self.shape[3], "screen lighting submissions");
        }
        Completion(self.fence.clone(), next + 1)
    }
}
fn shape(format: DXGI_FORMAT, w: u32, h: u32, quality: &str) -> Option<[u32; 4]> {
    if !matches!(
        format,
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM
    ) || w == 0
        || h == 0
        || w > 4096
        || h > 2160
    {
        return None;
    }
    let tier = match quality {
        "low" => 1,
        "medium" => 2,
        "high" => 3,
        _ => return None,
    };
    Some([w, h, (w * 4).next_multiple_of(256), tier])
}
// Render grids can be padded to the next dispatch tile. Account for
// alignment on either axis without admitting a different display aspect.
fn fits([dw, dh]: [u32; 2], [w, h]: [u32; 2]) -> bool {
    dw > 0 && dh > 0 && dw <= w && dh <= h && (dw * h).abs_diff(dh * w) <= w.max(h) * 15
}

pub(super) fn prepare(
    h: &Host,
    slot: &mut Option<Arc<Work>>,
    format: DXGI_FORMAT,
    w: u32,
    height: u32,
    depth: Option<&Depth>,
) -> Option<Arc<Work>> {
    if !enabled() {
        return None;
    }
    let dims = shape(format, w, height, crate::shader_replace::contact_quality()?)?;
    if !fits(depth?.0.render, [w, height]) {
        return None;
    }
    static DEVICE: OnceLock<Option<Arc<Device>>> = OnceLock::new();
    let device = DEVICE
        .get_or_init(|| Device::new(h).map(Arc::new))
        .as_ref()?;
    if let Some(work) = slot.as_ref() {
        if work.format == format && work.shape == dims {
            return Some(work.clone());
        }
    }
    let work = Arc::new(Work::new(h, device.clone(), format, dims)?);
    *slot = Some(work.clone());
    tracing::info!(
        width = w,
        height,
        tier = dims[3],
        "screen lighting compute slot"
    );
    Some(work)
}
#[test]
fn restrict_to_supported_sdr_and_align_odd_rows() {
    assert!(fits([1920, 1088], [2560, 1440]));
    assert!(!fits([1920, 1200], [2560, 1440]));
    assert!(!fits([2560, 1441], [2560, 1440]));
    assert!(parameters([0, 5], [0.2, 100.], 1.2, false).is_none());
    assert!(parameters([8, 5], [0.2, 100.], f32::NAN, false).is_none());
    assert!(parameters([8, 5], [0.2, 0.2], 1.2, false).is_none());
    let inverse = parameters([8, 5], [100., 0.2], 1.2, true).unwrap();
    assert_eq!(inverse[3], 1);
    assert_eq!(f32::from_bits(inverse[4]), 0.2);
    assert_eq!(
        shape(DXGI_FORMAT_R8G8B8A8_UNORM, 65, 91, "high"),
        Some([65, 91, 512, 3])
    );
    assert!(shape(DXGI_FORMAT_R10G10B10A2_UNORM, 65, 91, "high").is_none());
    assert!(shape(DXGI_FORMAT_B8G8R8A8_UNORM, 4097, 91, "high").is_none());
}

#[test]
#[ignore = "uses an isolated D3D12 adapter"]
fn compute_between_two_direct_submissions_preserves_alpha_and_black() {
    let h = super::host().unwrap();
    let device = Arc::new(Device::new(h).unwrap());
    let params = parameters([1920, 1088], [10000., 0.15], 0.55858, true).unwrap();
    let mut desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 1920,
        Height: 1088,
        MipLevels: 1,
        DepthOrArraySize: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
        ..Default::default()
    };
    for fmt in [
        DXGI_FORMAT_R32G8X24_TYPELESS,
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
        DXGI_FORMAT_D32_FLOAT,
    ] {
        desc.Format = fmt;
        let plane = depth_footprint(&h.device, &desc, params).unwrap();
        assert_eq!(plane.Offset, HEADER);
        assert_eq!(plane.Footprint.RowPitch, 7680);
    }
    desc.Format = DXGI_FORMAT_R24G8_TYPELESS;
    assert!(depth_footprint(&h.device, &desc, params).is_none());
    for quality in ["low", "medium", "high"] {
        let fmt = DXGI_FORMAT_R8G8B8A8_UNORM;
        let dims = shape(fmt, 9, 7, quality).unwrap();
        let size = (dims[2] * dims[1]) as u64;
        let work = Work::new(h, device.clone(), fmt, dims).unwrap();
        let (upload, ptr) = h.upload_buffer(Pool::Upload, 2 * size + HEADER).unwrap();
        let result = h.read_back_buffer(Pool::ReadBack, size).unwrap();
        for (input, depth, inverse, sky, neighbor) in [
            (0x81000000u32, 0.25, true, false, None),
            (0x81808080, 0.25, true, false, None),
            (0x81808080, 0.75, false, false, None),
            (0x81808080, 0.0, true, true, None),
            (0x81808080, 1.0, false, true, None),
            (0x81000000, 0.25, true, false, Some(0.25f32)),
            (0x81000000, 0.25, true, false, Some(0.01f32)),
        ] {
            // SAFETY: mapped upload spans all padded rows. Both lists
            // complete before the next write or CPU read.
            unsafe {
                std::slice::from_raw_parts_mut(ptr.cast::<u32>(), size as usize / 4).fill(input);
                let params = parameters([9, 7], [0.1, 1000.0], 1.2, inverse).unwrap();
                std::ptr::copy_nonoverlapping(
                    params.as_ptr().cast::<u8>(),
                    ptr.add(size as usize),
                    32,
                );
                std::slice::from_raw_parts_mut(
                    ptr.add((size + HEADER) as usize).cast::<f32>(),
                    size as usize / 4,
                )
                .fill(depth);
                if let Some(other) = neighbor {
                    // Pixel (8,6) starts the last partial tile. The bright
                    // probe at (6,6) is in the preceding group.
                    ptr.cast::<u32>().add(6 * 64 + 6).write(0x81ffffff);
                    ptr.add((size + HEADER) as usize).cast::<f32>()
                        .add(6 * 64 + 6).write(other);
                }
                let before = h.new_list().unwrap();
                before
                    .list
                    .CopyBufferRegion(&work.src, 0, &upload, 0, 2 * size + HEADER);
                before.close();
                h.execute(&[&before]);
                let lighting = work.send(h);
                let after = h.new_list().unwrap();
                let snapshot = replay::snapshot(h, &work, &after.list).unwrap();
                after.list.CopyBufferRegion(&result, 0, &work.dst, 0, size);
                after.close();
                lighting.wait(h);
                h.execute(&[&after]);
                replay::check_capture(work.shape, snapshot);
                let mut mapped = std::ptr::null_mut();
                result.Map(0, None, Some(&mut mapped)).unwrap();
                let pixel = mapped.cast::<u32>().add(6 * 64 + 8).read();
                result.Unmap(0, Some(&D3D12_RANGE::default()));
                assert_eq!(pixel >> 24, 0x81);
                if neighbor == Some(depth) {
                    assert!(pixel & 255 > 0, "missing cross-tile light at {quality}");
                } else if input == 0x81000000 || sky {
                    assert_eq!(pixel, input)
                } else {
                    assert!(pixel & 255 > 128);
                }
            }
        }
        // SAFETY: upload map belongs to this test.
        unsafe { upload.Unmap(0, None) };
    }
}

#[test]
#[ignore = "uses an isolated D3D12 adapter"]
fn reflection_and_scattering_reach_only_the_requested_tiers() {
    let h = super::host().unwrap();
    let device = Arc::new(Device::new(h).unwrap());
    let fmt = DXGI_FORMAT_R8G8B8A8_UNORM;
    // The center looks at a tilted surface. The reflected ray reaches a
    // red pixel to its right. Only the scattering path sees green above it.
    let params = parameters([65, 65], [0.1, 1000.0], 1.2, true).unwrap();
    let stride = params[2] as usize / 4;
    let size = params[2] as u64 * 65;
    let center = 32 * stride + 32;
    // A black surface below a blue strip of sky and a distant object.
    // Neither source is part of the receiver's local scattering field.
    let sky = center + 16;
    let far = center - 16;
    let (upload, ptr) = h.upload_buffer(Pool::Upload, 2 * size + HEADER).unwrap();
    let result = h.read_back_buffer(Pool::ReadBack, size).unwrap();
    // SAFETY: one mapped allocation holds both full planes plus the header.
    unsafe {
        let rgb = std::slice::from_raw_parts_mut(ptr.cast::<u32>(), 65 * stride);
        rgb.fill(0x81000000);
        rgb[center + 2] = 0x810000ff;
        for offset in 1..=8 {
            rgb[center - offset * stride] = 0x8100ff00;
            rgb[sky - offset * stride] = 0x81ff0000;
            rgb[far - offset * stride] = 0x81ff0000;
        }
        std::ptr::copy_nonoverlapping(params.as_ptr().cast::<u8>(), ptr.add(size as usize), 32);
        let depth = std::slice::from_raw_parts_mut(
            ptr.add((size + HEADER) as usize).cast::<f32>(), 65 * stride,
        );
        depth.fill(0.01);
        depth[center + 1] = 0.00975;
        depth[center - 1] = 0.0105;
        for offset in 1..=8 {
            depth[sky - offset * stride] = 0.0;
            depth[far - offset * stride] = 0.002;
        }
        upload.Unmap(0, None);
    }
    for quality in ["low", "medium", "high"] {
        let dims = shape(fmt, 65, 65, quality).unwrap();
        let work = Work::new(h, device.clone(), fmt, dims).unwrap();
        let before = h.new_list().unwrap();
        let after = h.new_list().unwrap();
        // SAFETY: copy the complete immutable input and wait on the graphics
        // queue before reading the matching compute result back to the CPU.
        let [pixel, below_sky, below_far] = unsafe {
            before.list.CopyBufferRegion(&work.src, 0, &upload, 0, 2 * size + HEADER);
            before.close();
            h.execute(&[&before]);
            let lighting = work.send(h);
            after.list.CopyBufferRegion(&result, 0, &work.dst, 0, size);
            after.close();
            lighting.wait(h);
            h.execute(&[&after]);
            let mut mapped = std::ptr::null_mut();
            result.Map(0, None, Some(&mut mapped)).unwrap();
            let pixel = [center, sky, far].map(|i| mapped.cast::<u32>().add(i).read());
            result.Unmap(0, Some(&D3D12_RANGE::default()));
            pixel
        };
        println!("{quality} center {pixel:08x} sky {below_sky:08x} far {below_far:08x}");
        assert_eq!(below_sky, 0x81000000, "{quality} sky leaked onto foreground");
        assert_eq!(below_far, 0x81000000, "{quality} distant light leaked onto foreground");
        assert_eq!(pixel >> 24, 0x81);
        assert_eq!(pixel & 255 != 0, quality != "low", "{quality} reflection");
        assert_eq!(pixel & 0xff00 != 0, quality == "high", "{quality} scattering");
    }
}

#[test]
#[ignore = "uses an isolated D3D12 adapter"]
fn bright_line_does_not_repeat_down_a_dark_surface() {
    let h = super::host().unwrap();
    let device = Arc::new(Device::new(h).unwrap());
    let fmt = DXGI_FORMAT_R8G8B8A8_UNORM;
    // At 1440p the old High gather copied a thin lamp 10, 32, ... 162 rows
    // down a flat surface. Use a narrow strip at the same vertical resolution.
    let params = parameters([64, 1440], [10000.0, 0.15], 0.55858, true).unwrap();
    let stride = params[2] as usize / 4;
    let size = params[2] as u64 * 1440;
    let lamp = 720 * stride + 32;
    let (upload, ptr) = h.upload_buffer(Pool::Upload, 2 * size + HEADER).unwrap();
    let result = h.read_back_buffer(Pool::ReadBack, size).unwrap();
    // SAFETY: the upload contains color and depth planes separated by the header.
    unsafe {
        let rgb = std::slice::from_raw_parts_mut(ptr.cast::<u32>(), 1440 * stride);
        rgb.fill(0x81000000);
        rgb[lamp - 8..=lamp + 8].fill(0x810000ff);
        std::ptr::copy_nonoverlapping(params.as_ptr().cast::<u8>(), ptr.add(size as usize), 32);
        std::slice::from_raw_parts_mut(
            ptr.add((size + HEADER) as usize).cast::<f32>(),
            1440 * stride,
        )
        .fill(0.01);
        upload.Unmap(0, None);
    }
    for quality in ["medium", "high"] {
        let dims = shape(fmt, 64, 1440, quality).unwrap();
        let work = Work::new(h, device.clone(), fmt, dims).unwrap();
        let before = h.new_list().unwrap();
        let after = h.new_list().unwrap();
        // SAFETY: submit the complete input, wait for compute on the direct
        // queue, then read the finished output before reusing the buffer.
        let column: Vec<u32> = unsafe {
            before
                .list
                .CopyBufferRegion(&work.src, 0, &upload, 0, 2 * size + HEADER);
            before.close();
            h.execute(&[&before]);
            let lighting = work.send(h);
            after.list.CopyBufferRegion(&result, 0, &work.dst, 0, size);
            after.close();
            lighting.wait(h);
            h.execute(&[&after]);
            let mut mapped = std::ptr::null_mut();
            result.Map(0, None, Some(&mut mapped)).unwrap();
            let pixels = (0..=180)
                .map(|dy| mapped.cast::<u32>().add(lamp + dy * stride).read())
                .collect();
            result.Unmap(0, Some(&D3D12_RANGE::default()));
            pixels
        };
        let copies: Vec<_> = column
            .iter()
            .enumerate()
            .skip(5)
            .filter(|&(_, v)| *v != 0x81000000)
            .map(|(dy, v)| (dy, v & 255))
            .collect();
        assert!(column[0] & 255 >= 245, "{quality} lamp dimmed");
        assert!(
            copies.is_empty(),
            "{quality} repeated lamp (row offset, red): {copies:?}"
        );
    }
}

#[test]
#[ignore = "isolated D3D12 device"]
fn world_probe_limits_scattering_and_rejects_bad_normals() {
    // Execute the same HLSL helpers used by both gather variants. Load a
    // real buffer so the compiler cannot fold the whole test to constants.
    let shader = concat!(
        include_str!("../../../../shaders/replace/rt_off_world.hlsli"),
        r#"
        ByteAddressBuffer src : register(t0);
        RWByteAddressBuffer dst : register(u0);
        [numthreads(1,1,1)]
        void main() {
            WorldSky field = (WorldSky)0;
            float3 probe = asfloat(src.Load3(0));
            float bad = asfloat(src.Load(12));
            field.localLight = local_probe(probe);
            field.tint = 1.0f;
            float3 ray;
            float3 n = float3(0,0,1);
            field.enclosure = enclosure_mask(1,1);
            dst.Store2(0, asuint(reflection_weights(field, -n, n, 1, ray)));
            dst.Store(8, asuint(local_volume(field, 12).x));
            field.enclosure = enclosure_mask(0,0);
            dst.Store2(12, asuint(reflection_weights(field, -n, n, 0.5f, ray)));
            dst.Store(20, asuint(local_volume(field, 12).x));
            dst.Store(24, asuint(local_volume(field, 200).x));
            dst.Store(28, asuint(local_volume(field, 0).x));
            dst.Store2(32, asuint(reflection_weights(field, -n, float3(bad,0,1), 1, ray)));
            dst.Store2(40, asuint(reflection_weights(field, -n, -n, 1, ray)));
            dst.Store(48, asuint(local_probe(float3(bad,1,1)).y));
            dst.Store(52, asuint(local_probe(probe).x));
        }
        "#
    );
    let h = super::host().unwrap();
    let mut device = Device::new(h).unwrap();
    device.pass = rt::pass(&h.device, "world lighting test", shader, &rt::DECODE_ROOT).unwrap();
    let fmt = DXGI_FORMAT_R8G8B8A8_UNORM;
    let dims = shape(fmt, 1, 1, "high").unwrap();
    let work = Work::new(h, Arc::new(device), fmt, dims).unwrap();
    let (upload, ptr) = h.upload_buffer(Pool::Upload, 16).unwrap();
    let result = h.read_back_buffer(Pool::ReadBack, 56).unwrap();
    let before = h.new_list().unwrap();
    let after = h.new_list().unwrap();
    // SAFETY: one compute group writes 14 words, within one padded row.
    // Wait for the upload, dispatch and readback in that order.
    let values = unsafe {
        ptr.cast::<[f32; 4]>().write([1000.0, 0.1, 0.5, f32::NAN]);
        upload.Unmap(0, None);
        before.list.CopyBufferRegion(&work.src, 0, &upload, 0, 16);
        before.close();
        after.list.CopyBufferRegion(&result, 0, &work.dst, 0, 56);
        after.close();
        h.execute(&[&before]);
        work.send(h).wait(h);
        h.execute(&[&after]);
        let mut mapped = std::ptr::null_mut();
        result.Map(0, None, Some(&mut mapped)).unwrap();
        let data = mapped.cast::<[f32; 14]>().read();
        result.Unmap(0, Some(&D3D12_RANGE::default()));
        data
    };
    assert_eq!(&values[..5], &[1.0, 0.0, 0.0, 0.0, 0.5]);
    assert!(values[5] > 0.0 && values[5] < 0.004);
    assert_eq!(values[5], values[6]);
    assert_eq!(&values[7..13], &[0.0; 6]);
    assert!((0.049..=0.05).contains(&values[13]));
}
