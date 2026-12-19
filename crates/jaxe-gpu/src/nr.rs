//! Optional D3D12 Mochi pass. ABI declarations, entry points and motion-vector
//! conversion adapted from VGLALALA/vodka-rdna v1.4.2 (GPL-3.0), native/nr
//! and crates/larp-gpu/src/nr.rs. That wrapper runs mochizuki0323's DLSSNR-AMD.
//! The wrapper always works in place. Before FSR/XeSS we give it a private
//! render-sized image, never the game's colour input. After FSR/XeSS we can
//! use the actual output. The original upscaler still runs on every frame.

use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use crate::host::{HostList, transition};
use crate::object::This;

/// The library's file name.
const LIBRARY: &str = "vodka_nr.dll";
/// `VNR_ABI` (`native/nr/vodka_nr.h`).
const ABI: u32 = 2;

/// `VnrFrame`.
#[repr(C)]
struct Frame {
    size: u32,
    flags: u32,
    list: *mut c_void,
    output: *mut c_void,
    depth: *mut c_void,
    motion: *mut c_void,
    exposure: *mut c_void,
    width: u32,
    height: u32,
    motion_w: u32,
    motion_h: u32,
    depth_w: u32,
    depth_h: u32,
    motion_scale_x: f32,
    motion_scale_y: f32,
    pre_exposure: f32,
    reuse_frames: u32,
    scale: f32,
    reserved: u32,
}

/// `VnrStatus`.
#[repr(C)]
struct Status {
    size: u32,
    building: u32,
    gpu_ms: f32,
    reserved: u32,
    vram_bytes: u64,
    network: [u8; 64],
    why: [u8; 256],
}

impl Status {
    fn empty() -> Status {
        Status {
            size: size_of::<Status>() as u32,
            building: 0,
            gpu_ms: 0.0,
            reserved: 0,
            vram_bytes: 0,
            network: [0; 64],
            why: [0; 256],
        }
    }
}

type Create = unsafe extern "C" fn(*mut c_void) -> u32;
type Record = unsafe extern "C" fn(*const Frame, *mut u64) -> u32;
type FrameDone = unsafe extern "C" fn(u64);
type GetStatus = unsafe extern "C" fn(*mut Status);
type Release = unsafe extern "C" fn() -> u32;

/// The library's calls; it locks for itself.
struct Api {
    record: Record,
    frame_done: FrameDone,
    status: GetStatus,
    release: Release,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Mode {
    pub before: bool,
    scale: u32,
    reuse: u32,
}

fn parse(value: &str) -> Option<Mode> {
    let mut parts = value.split(',');
    let before = match parts.next()? {
        "pre" => true,
        "post" => false,
        _ => return None,
    };
    let scale = parts.next()?.parse().ok()?;
    let reuse = parts.next()?.parse().ok()?;
    (parts.next().is_none() && (50..=100).contains(&scale) && reuse <= 3).then_some(Mode {
        before,
        scale,
        reuse,
    })
}

pub(crate) fn mode() -> Option<Mode> {
    static MODE: OnceLock<Option<Mode>> = OnceLock::new();
    *MODE.get_or_init(|| parse(&std::env::var("JAXE_NATIVE_NR").ok()?))
}

fn supported(vendor: u32, device: u32) -> bool {
    vendor == 0x1002 && matches!(device, 0x7440..=0x74ff | 0x7550..=0x755f | 0x7590..=0x759f)
}

fn check_folder(folder: &Path) -> Result<(), String> {
    if !folder.join(LIBRARY).is_file() {
        return Err(format!("missing {LIBRARY}"));
    }
    let data = folder.join("dlssnr-amd");
    if ["CC_SMALL_FP8.bin", "CC_SILVER_AARDWOLD.bin"]
        .iter()
        .any(|model| {
            data.join(model)
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() > 0)
        })
    {
        return Ok(());
    }
    Err("missing native Mochi model".into())
}

static LOADED: OnceLock<Result<Api, String>> = OnceLock::new();

fn prepare() -> Result<Api, String> {
    let host = crate::host::host().ok_or("no D3D12 device")?;
    let (vendor, device) = host.adapter_ids().ok_or("unknown adapter")?;
    if !supported(vendor, device) {
        return Err("native Mochi requires RX 7000 or RX 9000".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("no program directory")?.join("nr");
    check_folder(&dir)?;
    load(&host.device, &dir)
}

// Loading and the adapter check must not block the render thread.
fn start() {
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        let task = || {
            let result = prepare();
            if let Err(why) = &result {
                tracing::warn!(why, "native Mochi unavailable, keeping ordinary upscaling");
            }
            let _ = LOADED.set(result);
        };
        if let Err(err) = std::thread::Builder::new()
            .name("jaxe Mochi".into())
            .spawn(task)
        {
            tracing::warn!(%err, "could not start native Mochi");
            let _ = LOADED.set(Err(err.to_string()));
        }
    });
}

fn export(module: usize, name: &std::ffi::CStr) -> Result<usize, String> {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    // SAFETY: a loaded module and a terminated name.
    match unsafe { GetProcAddress(module as _, name.as_ptr().cast()) } {
        Some(f) => Ok(f as usize),
        None => Err(format!("{LIBRARY} has no {}", name.to_string_lossy())),
    }
}

fn load(device: &ID3D12Device, folder: &Path) -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
    };
    let path = folder.join(LIBRARY);
    let wide: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str())
        .chain(Some(0))
        .collect();
    // SAFETY: a terminated path.
    let module = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            LOAD_WITH_ALTERED_SEARCH_PATH,
        )
    };
    if module.is_null() {
        return Err(format!(
            "{} did not load: {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    let module = module as usize;
    // SAFETY: the library's exports, of these signatures (`vodka_nr.h`).
    let (abi, create, api) = unsafe {
        (
            std::mem::transmute::<usize, unsafe extern "C" fn() -> u32>(export(
                module, c"vnr_abi",
            )?),
            std::mem::transmute::<usize, Create>(export(module, c"vnr_create")?),
            Api {
                record: std::mem::transmute::<usize, Record>(export(module, c"vnr_record")?),
                frame_done: std::mem::transmute::<usize, FrameDone>(export(
                    module,
                    c"vnr_frame_done",
                )?),
                status: std::mem::transmute::<usize, GetStatus>(export(module, c"vnr_status")?),
                release: std::mem::transmute::<usize, Release>(export(module, c"vnr_release")?),
            },
        )
    };
    // SAFETY: takes nothing.
    let made_for = unsafe { abi() };
    if made_for != ABI {
        return Err(format!(
            "{} is of another version ({made_for}, not {ABI})",
            path.display()
        ));
    }
    // SAFETY: the live host device, which the library keeps a reference to.
    let code = unsafe { create(device.as_raw()) };
    if code != 0 {
        return Err(format!(
            "{LIBRARY} refused the device ({code}): {}",
            text(&read_status(&api).why)
        ));
    }
    Ok(api)
}

fn read_status(api: &Api) -> Status {
    let mut status = Status::empty();
    // SAFETY: a status of the size it says.
    unsafe { (api.status)(&mut status) };
    status
}

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// `vnr_record`'s results: it ran; it is not ready yet; it cannot run. The
/// last two leave the picture as it was.
const RAN: u32 = 0;
#[cfg(test)]
const WAITING: u32 = 1;
const FAILED: u32 = 2;

/// `VnrFrame::flags`.
const HDR: u32 = 1;
const DEPTH_INVERTED: u32 = 2;
const RESET: u32 = 4;
const AUTO_EXPOSURE: u32 = 8;

/// Stop on persistent failures, but allow asynchronous model preparation.
const GIVE_UP_AFTER: u32 = 30;

/// One upscaler dispatch's host resources, all on its list already: the
/// output and the exposure in the common state, the one both the title's
/// enhanced barriers and the library's legacy ones may name; the rest
/// readable by compute.
struct Inputs {
    pub output: *mut c_void,
    pub depth: *mut c_void,
    pub vectors: *mut c_void,
    /// Null where the title gives none.
    pub exposure: *mut c_void,
    pub render: [u32; 2],
    pub upscale: [u32; 2],
    /// What brings a vector to pixels of its own extent.
    pub vectors_scale: [f32; 2],
    pub pre_exposure: f32,
    pub reset: bool,
    pub hdr: bool,
    pub auto_exposure: bool,
    pub depth_inverted: bool,
    pub vectors_at_output: bool,
}

/// `stale`: the network did not run on the frame before, so what it kept of
/// the past is not this frame's.
fn frame_of(list: *mut c_void, i: &Inputs, stale: bool, mode: Mode) -> Frame {
    let vectors = if i.vectors_at_output {
        i.upscale
    } else {
        i.render
    };
    let part = |axis: usize| {
        let scale = if i.vectors_scale[axis] == 0.0 {
            1.0
        } else {
            i.vectors_scale[axis]
        };
        scale / vectors[axis].max(1) as f32
    };
    let flag = |on: bool, bit: u32| if on { bit } else { 0 };
    let [width, height] = if mode.before { i.render } else { i.upscale };
    Frame {
        size: size_of::<Frame>() as u32,
        flags: flag(i.hdr, HDR)
            | flag(i.depth_inverted, DEPTH_INVERTED)
            | flag(i.reset || stale, RESET)
            | flag(i.auto_exposure || i.exposure.is_null(), AUTO_EXPOSURE),
        list,
        output: i.output,
        depth: i.depth,
        motion: i.vectors,
        exposure: i.exposure,
        width,
        height,
        motion_w: vectors[0],
        motion_h: vectors[1],
        depth_w: i.render[0],
        depth_h: i.render[1],
        motion_scale_x: part(0),
        motion_scale_y: part(1),
        pre_exposure: if i.pre_exposure.is_finite() && i.pre_exposure > 0.0 {
            i.pre_exposure
        } else {
            1.0
        },
        reuse_frames: mode.reuse,
        scale: mode.scale as f32 / 100.0,
        reserved: 0,
    }
}

/// How the frames before went.
#[derive(Default)]
struct Run {
    ran_last: bool,
    refused: u32,
}

impl Run {
    fn stale(&self) -> bool {
        !self.ran_last
    }

    /// A frame ended with `result`; true when it is time to give up.
    fn ended(&mut self, result: u32) -> bool {
        self.ran_last = result == RAN;
        self.refused = if result == FAILED {
            self.refused + 1
        } else {
            0
        };
        self.refused >= GIVE_UP_AFTER
    }
}

// The ticket belongs to the command list even when the network is warming
// up or refused a frame. HostList drops it after the fence or on discard.
struct Done {
    token: u64,
    api: &'static Api,
}

impl Drop for Done {
    fn drop(&mut self) {
        // SAFETY: this token came from this module and is returned exactly once.
        unsafe { (self.api.frame_done)(self.token) };
        // List retirement may already hold a list lock. Never take the recording
        // mutex here, as the recording thread takes the same locks in reverse.
        release_pending(self.api, false);
    }
}

// Serialize the last ticket's release with resets and new recordings. A
// completed release must never tear down a newly started network.
fn release_pending(api: &Api, request: bool) -> bool {
    static PENDING: Mutex<bool> = Mutex::new(false);
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if request || *pending {
        // SAFETY: the library retires in-flight allocations on frame_done.
        *pending = unsafe { (api.release)() } != 0;
    }
    *pending
}

static SCRATCH_BYTES: AtomicU64 = AtomicU64::new(0);

struct Scratch {
    texture: ID3D12Resource,
    desc: D3D12_RESOURCE_DESC,
    bytes: u64,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        SCRATCH_BYTES.fetch_sub(self.bytes, Relaxed);
    }
}

impl Scratch {
    fn make(desc: D3D12_RESOURCE_DESC) -> Option<Arc<Self>> {
        let device = &crate::host::host()?.device;
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: same colour format as the input, with a private default heap.
        let bytes = unsafe {
            device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut texture,
                )
                .ok()?;
            device.GetResourceAllocationInfo(0, &[desc]).SizeInBytes
        };
        let texture = texture?;
        crate::hostmem::committed(crate::hostmem::Pool::Textures, &heap, &texture);
        SCRATCH_BYTES.fetch_add(bytes, Relaxed);
        Some(Arc::new(Self {
            texture,
            desc,
            bytes,
        }))
    }

    fn change(&self, list: &HostList, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) {
        // SAFETY: the list holds this scratch image until completion.
        unsafe {
            list.list
                .ResourceBarrier(&[transition(&self.texture, before, after)])
        };
    }

    fn copy(&self, list: &HostList, from: &ID3D12Resource) {
        let at = |resource: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: borrowed for the synchronous recording call.
            pResource: unsafe { std::mem::transmute_copy(resource) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let region = D3D12_BOX {
            right: self.desc.Width as u32,
            bottom: self.desc.Height,
            back: 1,
            ..Default::default()
        };
        self.change(
            list,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        // SAFETY: matching 2D textures. Only the valid render rectangle is copied.
        unsafe {
            list.list
                .CopyTextureRegion(&at(&self.texture), 0, 0, 0, &at(from), Some(&region))
        };
        self.change(
            list,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_COMMON,
        );
    }
}

#[derive(Default)]
struct State {
    run: Run,
    pool: Vec<Arc<Scratch>>,
    stopped: bool,
    size: Option<([u32; 2], [u32; 2])>,
}

static STATE: Mutex<State> = Mutex::new(State {
    run: Run {
        ran_last: false,
        refused: 0,
    },
    pool: Vec::new(),
    stopped: false,
    size: None,
});

impl State {
    fn release(&mut self, api: &Api) {
        self.run.ran_last = false;
        self.size = None;
        self.pool.clear();
        release_pending(api, true);
    }

    fn scratch(&mut self, color: &ID3D12Resource, [w, h]: [u32; 2]) -> Option<Arc<Scratch>> {
        // SAFETY: a live input texture held by the upscaler's command list.
        let mut desc = unsafe { color.GetDesc() };
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
            || desc.SampleDesc.Count != 1
            || desc.Width < u64::from(w)
            || desc.Height < h
            || w == 0
            || h == 0
        {
            return None;
        }
        desc.Width = w.into();
        desc.Height = h;
        desc.DepthOrArraySize = 1;
        desc.MipLevels = 1;
        desc.Alignment = 0;
        desc.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;
        desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        self.pool.retain(|s| s.desc == desc);
        if let Some(s) = self.pool.iter().find(|s| Arc::strong_count(s) == 1) {
            return Some(s.clone());
        }
        // Never stall the queue or overwrite a frame still in use.
        if self.pool.len() >= 4 {
            return None;
        }
        let s = Scratch::make(desc)?;
        self.pool.push(s.clone());
        Some(s)
    }
}

/// A change of upscaler or scale in F10 invalidates the temporal history.
/// The last outstanding ticket will finish the release if necessary.
pub(crate) fn reset() {
    if let Some(Ok(api)) = LOADED.get() {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        state.release(api);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Named {
    pub resource: This,
    pub state: u32,
}

impl Named {
    fn driven(self) -> bool {
        !self.resource.is_null() && crate::resource::host_side(self.resource).is_some()
    }

    fn change(self, list: &HostList, other: u32, restore: bool) {
        let (from, to) = if restore {
            (other, self.state)
        } else {
            (self.state, other)
        };
        if from != to {
            crate::barriers::title_transition(list, self.resource as usize, u32::MAX, from, to);
        }
    }
}

/// All resources are fetched while the upscaler's normal input barriers are active.
pub(crate) struct Pass<'a> {
    pub color: &'a ID3D12Resource,
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    pub exposure: Option<(&'a ID3D12Resource, Named)>,
    pub picture: Named,
    pub render: [u32; 2],
    pub upscale: [u32; 2],
    pub vectors_scale: [f32; 2],
    pub pre_exposure: f32,
    pub reset: bool,
    pub flags: u32,
}

pub(crate) struct Prepared(Arc<Scratch>);

impl Prepared {
    pub fn texture(&self) -> &ID3D12Resource {
        &self.0.texture
    }

    pub fn finish(self, list: &HostList) {
        self.0.change(
            list,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            D3D12_RESOURCE_STATE_COMMON,
        );
    }
}

impl Pass<'_> {
    // Returns a substitute colour input only when the pre-upscale evaluation succeeded.
    pub fn record(self, list: &HostList, mode: Mode) -> Option<Prepared> {
        if LOADED.get().is_none() {
            start();
        }
        let Ok(api) = LOADED.get()? else { return None };
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopped {
            return None;
        }
        if release_pending(api, false) {
            return None;
        }
        let size = (self.render, self.upscale);
        if !self.picture.driven() || self.render.contains(&0) || self.upscale.contains(&0) {
            state.run.ran_last = false;
            return None;
        }
        let scratch = if mode.before {
            let Some(copy) = state.scratch(self.color, self.render) else {
                if state.run.ended(FAILED) {
                    tracing::warn!("native Mochi disabled, no render texture available");
                    state.stopped = true;
                    state.release(api);
                }
                return None;
            };
            list.hold(Box::new(copy.clone()));
            self.picture.change(list, 0x800, false);
            copy.copy(list, self.color);
            self.picture.change(list, 0x800, true);
            Some(copy)
        } else {
            self.picture.change(list, 0, false);
            None
        };
        let exposure = self.exposure.filter(|(_, named)| named.driven());
        if let Some((_, named)) = exposure {
            named.change(list, 0, false);
        }
        let inputs = Inputs {
            output: scratch.as_ref().map_or(self.color, |s| &s.texture).as_raw(),
            depth: self.depth.as_raw(),
            vectors: self.vectors.as_raw(),
            exposure: exposure.map_or(std::ptr::null_mut(), |(texture, _)| texture.as_raw()),
            render: self.render,
            upscale: self.upscale,
            vectors_scale: self.vectors_scale,
            pre_exposure: self.pre_exposure,
            reset: self.reset || state.size != Some(size),
            hdr: self.flags & 1 != 0,
            depth_inverted: self.flags & 8 != 0,
            vectors_at_output: self.flags & 2 != 0,
            auto_exposure: self.flags & crate::ffx::AUTO_EXPOSURE != 0,
        };
        let frame = frame_of(list.list.as_raw(), &inputs, state.run.stale(), mode);
        crate::cardzones::own(list, "native Mochi");
        list.note_gpu_work();
        let mut token = 0;
        // SAFETY: the live device, list, images and their states match vodka_nr.h.
        let result = unsafe { (api.record)(&frame, &mut token) };
        if token != 0 {
            list.hold(Box::new(Done { token, api }));
        }
        if let Some((_, named)) = exposure {
            named.change(list, 0, true);
        }
        if !mode.before {
            self.picture.change(list, 0, true);
        }
        let was_running = state.run.ran_last;
        state.size = Some(size);
        if state.run.ended(result) {
            tracing::warn!(
                why = text(&read_status(api).why),
                "native Mochi stopped after repeated failures"
            );
            state.stopped = true;
            state.release(api);
        } else if result == FAILED && state.run.refused == 1 {
            tracing::warn!(
                why = text(&read_status(api).why),
                "native Mochi skipped this frame"
            );
        }
        if result != RAN {
            return None;
        }
        if !was_running {
            tracing::info!(
                ?mode,
                width = frame.width,
                height = frame.height,
                "native Mochi recorded"
            );
        }
        let scratch = scratch?;
        scratch.change(
            list,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        );
        Some(Prepared(scratch))
    }
}

/// Queried only for the detailed F9 panel. A loaded DLL alone isn't proof of a recorded pass.
pub(crate) fn status() -> Option<(String, bool)> {
    mode()?;
    let inactive = |s: &str| Some((s.to_owned(), false));
    if !matches!(
        crate::dlss::upscaler(),
        crate::dlss::FSR | crate::dlss::XESS
    ) {
        return inactive("NEEDS FSR / XESS");
    }
    let Some(result) = LOADED.get() else {
        return inactive("MOCHI WAITING");
    };
    let Ok(api) = result else {
        return inactive("MOCHI UNAVAILABLE");
    };
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.stopped {
        return inactive("MOCHI FAILED");
    }
    let info = read_status(api);
    if info.building != 0 {
        return inactive("MOCHI BUILDING");
    }
    if !state.run.ran_last {
        return inactive("MOCHI BYPASS");
    }
    let memory = info.vram_bytes.saturating_add(SCRATCH_BYTES.load(Relaxed)) >> 20;
    Some((format!("MOCHI {:.1}ms {memory}MiB", info.gpu_ms), true))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "isolated D3D12 host, run with --ignored --exact"]
    fn native_scratch_is_fenced_and_reusable() {
        use windows::Win32::Graphics::Dxgi::Common::*;
        let h = crate::host::host().expect("D3D12");
        eprintln!("Native Mochi D3D12 test on {}", h.adapter_name());
        let list = h.new_list().unwrap();
        let mut state = State::default();
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 256,
            Height: 128,
            MipLevels: 1,
            DepthOrArraySize: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let src = Scratch::make(desc).unwrap();
        assert!(state.scratch(&src.texture, [512, 128]).is_none());
        let mut addresses = Vec::new();
        for _ in 0..4 {
            let scratch = state.scratch(&src.texture, [128, 64]).unwrap();
            assert!(!addresses.contains(&scratch.texture.as_raw()));
            addresses.push(scratch.texture.as_raw());
            list.note_gpu_work();
            src.change(
                &list,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            );
            scratch.copy(&list, &src.texture);
            src.change(
                &list,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_COMMON,
            );
            scratch.change(
                &list,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            );
            list.hold(Box::new(scratch.clone()));
            Prepared(scratch).finish(&list);
        }
        assert!(state.scratch(&src.texture, [128, 64]).is_none());
        list.close();
        h.execute(&[&list]);
        list.reset();
        let recycled = state.scratch(&src.texture, [128, 64]).unwrap();
        assert!(addresses.contains(&recycled.texture.as_raw()));
        list.close();
        drop((src, state, recycled));
        assert_eq!(SCRATCH_BYTES.load(Relaxed), 0);
        // SAFETY: plain status query after completion.
        unsafe { h.device.GetDeviceRemovedReason().unwrap() };
    }

    #[test]
    #[ignore = "isolated AMD D3D12 host and unpacked ABI 2 package in JAXE_TEST_NR_DIR"]
    fn native_package_loads_and_releases_without_weights() {
        let path = std::path::PathBuf::from(std::env::var_os("JAXE_TEST_NR_DIR").unwrap());
        assert!(check_folder(&path).unwrap_err().contains("model"));
        let h = crate::host::host().expect("D3D12");
        let (vendor, device) = h.adapter_ids().unwrap();
        assert!(supported(vendor, device));
        use windows::Win32::Graphics::Dxgi::Common::*;
        let api = LOADED
            .get_or_init(|| load(&h.device, &path))
            .as_ref()
            .expect("native ABI 2");
        // Verify the wrapper refuses an incomplete frame without issuing a ticket.
        let mut token = 99;
        // SAFETY: the ABI checks a null frame before trying to record.
        assert_eq!(
            unsafe { (api.record)(std::ptr::null(), &mut token) },
            FAILED
        );
        assert_eq!(token, 0);
        let status = read_status(api);
        eprintln!(
            "{} refused incomplete frame: {}",
            h.adapter_name(),
            text(&status.why)
        );
        assert!(!text(&status.why).is_empty());
        // A complete frame without weights should still book a ticket. Submit
        // it, retire the ticket through the real HostList and release the runtime.
        let make = |format| {
            Scratch::make(D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 1280,
                Height: 720,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            })
            .unwrap()
        };
        let color = make(DXGI_FORMAT_R16G16B16A16_FLOAT);
        let depth = make(DXGI_FORMAT_R32_FLOAT);
        let motion = make(DXGI_FORMAT_R16G16_FLOAT);
        let list = h.new_list().unwrap();
        list.note_gpu_work();
        for input in [&depth, &motion] {
            input.change(
                &list,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            );
        }
        let pass = Inputs {
            output: color.texture.as_raw(),
            depth: depth.texture.as_raw(),
            vectors: motion.texture.as_raw(),
            exposure: std::ptr::null_mut(),
            ..inputs()
        };
        let frame = frame_of(list.list.as_raw(), &pass, true, parse("pre,75,1").unwrap());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let previous = token;
            list.note_gpu_work();
            // SAFETY: the live textures and command list meet the ABI's state requirements.
            let result = unsafe { (api.record)(&frame, &mut token) };
            assert!(token > previous);
            list.hold(Box::new(Done { token, api }));
            list.close();
            h.execute(&[&list]);
            list.reset();
            assert!(matches!(result, WAITING | FAILED));
            if result == FAILED || std::time::Instant::now() >= until {
                eprintln!("No model, ticket {token}: {}", text(&read_status(api).why));
                assert_eq!(result, FAILED, "runtime still warming up");
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        list.close();
        assert!(!release_pending(api, true));
        assert_eq!(read_status(api).vram_bytes, 0);
        // SAFETY: plain status query.
        unsafe { h.device.GetDeviceRemovedReason().unwrap() };
    }

    #[test]
    fn the_frame_matches_the_c_layout() {
        assert_eq!(size_of::<Frame>(), 96);
        assert_eq!(std::mem::offset_of!(Frame, list), 8);
        assert_eq!(std::mem::offset_of!(Frame, width), 48);
        assert_eq!(std::mem::offset_of!(Frame, reuse_frames), 84);
        assert_eq!(std::mem::offset_of!(Frame, scale), 88);
        assert_eq!(size_of::<Status>(), 344);
        assert_eq!(std::mem::offset_of!(Status, vram_bytes), 16);
        assert_eq!(std::mem::offset_of!(Status, why), 88);
    }

    #[test]
    fn native_only_accepts_supported_modes_and_adapters() {
        for bad in ["", "on", "pre,0,1", "post,100,4", "pre,75,1,1", "pre,NaN,1"] {
            assert_eq!(parse(bad), None);
        }
        assert!(supported(0x1002, 0x744c) && supported(0x1002, 0x7550));
        assert!(!supported(0x1002, 0x73bf) && !supported(0x1002, 0x743f));
        assert!(!supported(0x10de, 0x2684));
    }

    #[test]
    fn pre_pass_changes_picture_extent_only_and_keeps_high_res_vectors() {
        let i = Inputs {
            vectors_at_output: true,
            ..inputs()
        };
        let f = frame_of(std::ptr::null_mut(), &i, true, parse("pre,75,1").unwrap());
        assert_eq!(
            (f.width, f.height, f.motion_w, f.motion_h),
            (1280, 720, 1920, 1080)
        );
        assert_eq!((f.scale, f.reuse_frames), (0.75, 1));
        assert_eq!((frame(&i).width, frame(&i).height), (1920, 1080));
    }
    fn inputs() -> Inputs {
        let at = |n: usize| n as *mut c_void;
        Inputs {
            output: at(16),
            depth: at(32),
            vectors: at(48),
            exposure: at(64),
            render: [1280, 720],
            upscale: [1920, 1080],
            vectors_scale: [1280.0, 720.0],
            pre_exposure: 1.0,
            reset: false,
            hdr: false,
            auto_exposure: false,
            depth_inverted: false,
            vectors_at_output: false,
        }
    }

    fn frame(i: &Inputs) -> Frame {
        frame_of(std::ptr::null_mut(), i, false, parse("post,100,0").unwrap())
    }

    #[test]
    fn vectors_are_a_part_of_the_screen_over_their_own_extent() {
        let mut i = inputs();
        let f = frame(&i);
        assert_eq!(
            (f.motion_w, f.motion_h, f.depth_w, f.depth_h),
            (1280, 720, 1280, 720)
        );
        assert_eq!((f.motion_scale_x, f.motion_scale_y), (1.0, 1.0));
        i.vectors_at_output = true;
        i.vectors_scale = [1920.0, -1080.0];
        let f = frame(&i);
        assert_eq!(
            (f.motion_w, f.motion_h, f.depth_w, f.depth_h),
            (1920, 1080, 1280, 720)
        );
        assert_eq!((f.motion_scale_x, f.motion_scale_y), (1.0, -1.0));
        // a scale the title leaves out is one (as `crate::dlss` takes it)
        i.vectors_scale = [0.0, 0.0];
        assert_eq!(frame(&i).motion_scale_x, 1.0 / 1920.0);
    }

    #[test]
    fn history_restarts_on_a_reset_and_after_a_gap() {
        let mut i = inputs();
        assert_eq!(frame(&i).flags & RESET, 0);
        assert_eq!(
            frame_of(std::ptr::null_mut(), &i, true, parse("post,100,0").unwrap()).flags & RESET,
            RESET
        );
        i.reset = true;
        assert_eq!(frame(&i).flags & RESET, RESET);
    }

    #[test]
    fn the_flags_are_the_librarys() {
        let mut i = inputs();
        assert_eq!(frame(&i).flags, 0);
        (i.hdr, i.depth_inverted, i.reset, i.auto_exposure) = (true, true, true, true);
        assert_eq!(frame(&i).flags, 1 | 2 | 4 | 8);
        // no exposure texture: the network's own measure
        (i.hdr, i.depth_inverted, i.reset, i.auto_exposure) = (false, false, false, false);
        i.exposure = std::ptr::null_mut();
        assert_eq!(frame(&i).flags, 8);
    }

    #[test]
    fn a_bad_pre_exposure_becomes_one() {
        let mut i = inputs();
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            i.pre_exposure = bad;
            assert_eq!(frame(&i).pre_exposure, 1.0);
        }
    }

    #[test]
    fn it_stops_after_many_failures_in_a_row_only() {
        let mut run = Run::default();
        assert!(run.stale(), "nothing has run yet");
        run.ended(RAN);
        assert!(!run.stale());
        run.ended(WAITING);
        assert!(run.stale(), "a frame without it leaves the history behind");
        for _ in 0..GIVE_UP_AFTER - 1 {
            assert!(!run.ended(FAILED));
        }
        assert!(!run.ended(RAN) && !run.stale());
        for _ in 0..GIVE_UP_AFTER - 1 {
            assert!(!run.ended(FAILED));
        }
        assert!(run.ended(FAILED));
    }
}
