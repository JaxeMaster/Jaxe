//! AMD FSR frame generation: the second of [`crate::dlssfg`]'s two
//! generators, through AMD's runtime ([`crate::ffx`]), which runs the newest
//! version the card has (FSR 4's frame generation on the cards that have
//! it, else FSR 3.1's frame interpolation). It generates one frame to each
//! of the title's.
//!
//! It is driven by hand (`frame-interpolation-api.md`, "Dispatch frame
//! generation"): AMD's replacement swap chain is not made, since
//! [`crate::dlssfg`] shows and paces the pictures itself. The configuration
//! and the preparation name `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`
//! (the generation has no flags), which keeps the
//! context off the swap chain, as AMD's sample does where it has no
//! replacement swap chain (`fsrapirendermodule.cpp`).
//!
//! A frame of the title's is given to it by three calls, in the order FSR 4
//! requires (`frame-interpolation-ml.md`, "Call order"), all recorded at the
//! title's present on [`crate::dlssfg`]'s list, on the graphics queue
//! (no asynchronous work): the configuration; the preparation, with the
//! frame's depth, motion vectors, jitter and camera, as the title gives
//! them to its own FidelityFX upscaler; and the generation, with the
//! title's picture in and the frame before it out. The three name one
//! frame number, one more than the last frame's: any other step, or a
//! reset, starts the generation anew.
//!
//! The context is not thread-safe (`frame-interpolation-api.md`, "Thread
//! safety"): it is made, used and destroyed under [`crate::dlssfg`]'s lock
//! of its presenting side.

mod hudless;

pub(crate) use hudless::requested as proxy_hudless_requested;

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT};
use windows::core::Interface;

use crate::ffx::{self, Header, OK, Resource};

/// `FfxApiCreateContextFramegenerationFlags`.
const MOTION_VECTORS_AT_OUTPUT: u32 = 1 << 1;
const MOTION_VECTORS_JITTERED: u32 = 1 << 2;
const DEPTH_INVERTED: u32 = 1 << 3;
const HIGH_DYNAMIC_RANGE: u32 = 1 << 5;

/// `FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY`.
const NO_SWAP_CHAIN: u32 = 1 << 3;

/// `FFX_FRAMEGENERATION_VERSION`: the headers these descriptions are from
/// (4.0.2).
const HEADERS_VERSION: u32 = (4 << 22) | 2;

/// `FfxApiBackbufferTransferFunction`.
const TRANSFER_SRGB: u32 = 0;
const TRANSFER_PQ: u32 = 1;
const TRANSFER_SCRGB: u32 = 2;

/// `ffxCreateContextDescFrameGeneration`.
#[repr(C)]
struct CreateDesc {
    header: Header,
    flags: u32,
    display: [u32; 2],
    max_render: [u32; 2],
    format: u32,
}

/// `ffxCreateContextDescFrameGenerationVersion`.
#[repr(C)]
struct CreateVersion {
    header: Header,
    version: u32,
}

/// `ffxOverrideVersion`.
#[repr(C)]
struct OverrideVersion {
    header: Header,
    id: u64,
}

/// The version the settings' frame generation line pins ("3.1"), over `JAXE_FSR_FG_VERSION`'s; `None`: that one's.
static LIVE_PIN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Pins FSR frame generation's version for the contexts made from now ("3.1"; `None`: as `JAXE_FSR_FG_VERSION` says).
pub fn pin_version(version: Option<&str>) {
    *LIVE_PIN.lock().unwrap_or_else(|e| e.into_inner()) = version.map(str::to_owned);
}

/// The version id `JAXE_FSR_FG_VERSION` asks for (`3.1`, `4.0`, `3.1.6`: the first version
/// the runtime offers whose name holds it), if it names one the card has. `None`: the
/// runtime picks the newest, as without the switch.
fn pinned_version() -> Option<(u64, String)> {
    static PINNED: std::sync::OnceLock<Option<(u64, String)>> = std::sync::OnceLock::new();
    // The F10 menu's frame generation line (FSR 3.1 2x) pins its version for the contexts made after it.
    if let Some(asked) = LIVE_PIN.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        let found = ffx::versions(ffx::CREATE_FRAMEGENERATION)
            .into_iter()
            .find(|(_, name)| name.contains(asked.as_str()));
        if found.is_some() {
            return found;
        }
    }
    PINNED
        .get_or_init(|| {
            let asked = std::env::var("JAXE_FSR_FG_VERSION").ok()?.trim().to_owned();
            if asked.is_empty() || asked.eq_ignore_ascii_case("default") {
                return None;
            }
            let offered = ffx::versions(ffx::CREATE_FRAMEGENERATION);
            let found = offered.iter().find(|(_, name)| name.contains(asked.as_str())).cloned();
            match &found {
                Some((_, name)) => tracing::info!(asked, version = %name, "FSR frame generation: version pinned by JAXE_FSR_FG_VERSION"),
                None => tracing::warn!(
                    asked,
                    offered = ?offered.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(),
                    "FSR frame generation: JAXE_FSR_FG_VERSION names no version the card offers; the newest is taken"
                ),
            }
            found
        })
        .clone()
}

/// `ffxConfigureDescFrameGeneration`.
#[repr(C)]
struct Configure {
    header: Header,
    swap_chain: *mut c_void,
    present_callback: *const c_void,
    present_callback_context: *mut c_void,
    generation_callback: *const c_void,
    generation_callback_context: *mut c_void,
    enabled: bool,
    allow_async: bool,
    hudless: Resource,
    flags: u32,
    only_generated: bool,
    rect: [i32; 4],
    frame: u64,
}

/// `ffxDispatchDescFrameGenerationPrepareV2`.
#[repr(C)]
struct Prepare {
    header: Header,
    frame: u64,
    flags: u32,
    list: *mut c_void,
    render: [u32; 2],
    jitter: [f32; 2],
    vectors_scale: [f32; 2],
    frame_ms: f32,
    reset: bool,
    near: f32,
    far: f32,
    fov: f32,
    meters: f32,
    depth: Resource,
    vectors: Resource,
    position: [f32; 3],
    up: [f32; 3],
    right: [f32; 3],
    forward: [f32; 3],
}

/// `ffxDispatchDescFrameGeneration`.
#[repr(C)]
struct Generate {
    header: Header,
    list: *mut c_void,
    picture: Resource,
    outputs: [Resource; 4],
    count: u32,
    reset: bool,
    transfer: u32,
    luminance: [f32; 2],
    rect: [i32; 4],
    frame: u64,
}

/// `FfxApiEffectMemoryUsage` and `ffxQueryDescFrameGenerationGetGPUMemoryUsage`.
#[repr(C)]
#[derive(Default)]
struct MemoryUsage {
    total: u64,
    aliasable: u64,
}

#[repr(C)]
struct MemoryQuery {
    header: Header,
    usage: *mut MemoryUsage,
}

// The headers' layouts on x64.
const _: () = {
    assert!(std::mem::size_of::<Resource>() == 48);
    assert!(std::mem::size_of::<CreateDesc>() == 40);
    assert!(std::mem::size_of::<Configure>() == 144);
    assert!(std::mem::size_of::<Prepare>() == 232);
    assert!(std::mem::size_of::<Generate>() == 312);
};

/// The context's creation flags for these inputs and pictures; a context
/// is made again when they change.
pub(crate) fn flags(
    depth_inverted: bool,
    vectors_jittered: bool,
    vectors_at_output: bool,
    picture: DXGI_FORMAT,
    hdr10: bool,
) -> u32 {
    let mut flags = 0;
    for (on, flag) in [
        (depth_inverted, DEPTH_INVERTED),
        (vectors_jittered, MOTION_VECTORS_JITTERED),
        (vectors_at_output, MOTION_VECTORS_AT_OUTPUT),
        (hdr(picture) || hdr10, HIGH_DYNAMIC_RANGE),
    ] {
        if on {
            flags |= flag;
        }
    }
    flags
}

/// A half-float picture is linear scRGB. An R10 HDR10 picture is PQ, which
/// the caller says with `hdr10` (`crate::hdr::Out::Pq`).
fn hdr(picture: DXGI_FORMAT) -> bool {
    picture == DXGI_FORMAT_R16G16B16A16_FLOAT
}

/// A frame generation context of the runtime's.
pub(crate) struct Context {
    handle: ffx::Context,
    /// The number of the next frame given to it.
    next: AtomicU64,
    /// The version the runtime runs for it, as it names it.
    pub(crate) provider: String,
    /// The card memory it took, in bytes (0: not said).
    pub(crate) memory: u64,
    /// The size it generates at (AMD's swap chain: its buffers', not the title's picture's).
    display: [u32; 2],
    proxy_scenes: hudless::Scenes,
}

// SAFETY: the runtime's handle, used under [`crate::dlssfg`]'s lock.
unsafe impl Send for Context {}
// SAFETY: as above.
unsafe impl Sync for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        if let Some(p) = PROXY.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
            && p.configured.is_some_and(|(h, _)| h == self.handle)
            && !off(p)
        {
            // The presenter can still call the effect or read its textures.
            // Only one effect can be attached. Retry on the next detach.
            p.retired = Some(std::mem::take(&mut self.proxy_scenes));
            return;
        }
        destroy_effect(self.handle);
    }
}

fn destroy_effect(mut handle: ffx::Context) {
    let Some(api) = ffx::api() else { return };
    // SAFETY: our lists have finished and the effect is no longer attached.
    let result = unsafe { api.call(|exports| (exports.destroy)(&mut handle, std::ptr::null())) };
    if result != OK {
        tracing::warn!(result, "FSR frame generation: the context could not be destroyed");
    }
}

/// What one generation is given.
pub(crate) struct Frame<'a> {
    /// The swap chain the pictures are shown on.
    pub swap_chain: *mut c_void,
    /// Our copies of the frame's depth and motion vectors, in the state of
    /// a shader's read outside the pixel stage.
    pub depth: &'a ID3D12Resource,
    pub vectors: &'a ID3D12Resource,
    /// The title's picture, in the same state; and the generated one's
    /// texture, in the state of unordered access. Each is left as it was.
    pub picture: &'a ID3D12Resource,
    pub output: &'a ID3D12Resource,
    pub size: [u32; 2],
    pub format: DXGI_FORMAT,
    pub render: [u32; 2],
    /// As the title gives them to its upscaler: jitter in render pixels,
    /// the motion vectors' scale to pixels, the two plane distances in its
    /// order and the vertical field of view in radians.
    pub jitter: [f32; 2],
    pub vectors_scale: [f32; 2],
    pub planes: [f32; 2],
    pub fov: f32,
    pub frame_ms: f32,
    pub reset: bool,
    /// The camera in the world: its position and its unit axes.
    pub position: [f32; 3],
    pub up: [f32; 3],
    pub right: [f32; 3],
    pub forward: [f32; 3],
    /// The colour without the interface (`crate::hudless`), read by the
    /// configuration; none: the input stays empty.
    pub hudless: Option<&'a ID3D12Resource>,
    /// The pictures are PQ on Rec.2020 (an HDR10 back buffer).
    pub hdr10: bool,
}

// Adapted from sakavc's Jaxe #21. Check each attempt, including the
// unpinned retry. Own any successful context before the second check
// so device loss drops it before provider queries or frame preparation.
fn create_on_live_device<T>(
    mut check: impl FnMut() -> windows::core::Result<()>,
    create: impl FnOnce() -> T,
) -> Result<T, String> {
    check().map_err(|e| format!("device removed before context creation ({e})"))?;
    let context = create();
    check().map_err(|e| format!("device removed during context creation ({e})"))?;
    Ok(context)
}

#[test]
fn removed_device_blocks_creation_or_drops_the_new_context() {
    use std::rc::Rc;
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED;
    let owner = Rc::new(());
    for lost_at in [0, 1, 2] {
        let mut checks = 0;
        let mut created = false;
        let result = create_on_live_device(
            || {
                let lost = checks == lost_at;
                checks += 1;
                if lost {
                    DXGI_ERROR_DEVICE_REMOVED.ok()
                } else {
                    Ok(())
                }
            },
            || {
                created = true;
                owner.clone()
            },
        );
        assert_eq!(created, lost_at != 0);
        assert_eq!(result.is_ok(), lost_at == 2);
        assert_eq!(Rc::strong_count(&owner), if lost_at == 2 { 2 } else { 1 });
    }
}

impl Context {
    /// A context for pictures of `size` and `format`, from inputs of
    /// `render` at most, with creation `flags` ([`flags`]).
    pub(crate) fn make(
        size: [u32; 2],
        format: DXGI_FORMAT,
        render: [u32; 2],
        flags: u32,
    ) -> Result<Context, String> {
        let api = ffx::api().ok_or("no FidelityFX runtime")?;
        // On AMD's swap chain the generation runs on its back buffer: the context must be made for that size (made
        // for the title's 1920x1080 under a 2560x1440 chain, the device was removed at the first generated frame).
        let size = proxy_size().unwrap_or(size);
        // One creation, with the chain made anew for it: the version of the headers, the
        // pinned version if any (`JAXE_FSR_FG_VERSION`), the backend.
        let device = &crate::host::host().ok_or("no host device")?.device;
        let create = |pin: Option<u64>| -> Result<(u32, Option<Context>), String> {
            let mut backend = ffx::backend().ok_or("no host device")?;
            let mut over = OverrideVersion {
                header: Header {
                    kind: ffx::OVERRIDE_VERSION,
                    next: &mut backend.header,
                },
                id: pin.unwrap_or(0),
            };
            let after: *mut Header = if pin.is_some() {
                &mut over.header
            } else {
                &mut backend.header
            };
            let mut version = CreateVersion {
                header: Header {
                    kind: ffx::CREATE_FRAMEGENERATION_VERSION,
                    next: after,
                },
                version: HEADERS_VERSION,
            };
            let mut desc = CreateDesc {
                header: Header {
                    kind: ffx::CREATE_FRAMEGENERATION,
                    next: &mut version.header,
                },
                flags,
                display: size,
                max_render: render,
                format: ffx::surface_format(format),
            };
            create_on_live_device(
                // SAFETY: the same live D3D12 device used by the backend.
                || unsafe { device.GetDeviceRemovedReason() },
                || {
                    let mut handle = std::ptr::null_mut();
                    // SAFETY: the descriptions live until the call returns.
                    let result = unsafe {
                        api.call(|exports| {
                            (exports.create)(&mut handle, &mut desc.header, std::ptr::null())
                        })
                    };
                    let context = (result == OK && !handle.is_null()).then(|| Context {
                        handle,
                        next: AtomicU64::new(0),
                        provider: String::new(),
                        memory: 0,
                        display: size,
                        proxy_scenes: hudless::Scenes::default(),
                    });
                    (result, context)
                },
            )
        };
        let pinned = pinned_version();
        let (mut result, mut context) = create(pinned.as_ref().map(|(id, _)| *id))?;
        if pinned.is_some() && context.is_none() {
            // The pin refused: the runtime's own pick, as without the switch.
            tracing::warn!(
                result,
                "FSR frame generation: the pinned version was refused; made with the newest instead"
            );
            (result, context) = create(None)?;
        }
        let mut context = context
            .ok_or_else(|| format!("the context could not be made (FidelityFX {result})"))?;
        context.provider = ffx::provider(&mut context.handle).unwrap_or_else(|| "?".to_owned());
        let mut usage = MemoryUsage::default();
        let mut query = MemoryQuery {
            header: Header::new(ffx::QUERY_FRAMEGENERATION_GPU_MEMORY_USAGE),
            usage: &mut usage,
        };
        // SAFETY: a context the runtime made; it writes the usage.
        if unsafe { api.call(|exports| (exports.query)(&mut context.handle, &mut query.header)) }
            == OK
        {
            context.memory = usage.total;
        }
        Ok(context)
    }

    /// Records the generation of the frame before `f`'s picture on `list`;
    /// Err: the call that failed and its code.
    pub(crate) fn generate(
        &self,
        list: &ID3D12GraphicsCommandList,
        f: &Frame,
    ) -> Result<(), String> {
        let api = ffx::api().ok_or("no FidelityFX runtime")?;
        let frame = self.next.fetch_add(1, Relaxed);
        let rect = [0, 0, f.size[0] as i32, f.size[1] as i32];
        let mut handle = self.handle;
        // On AMD's frame generation swap chain (`JAXE_FSR_FG_SWAPCHAIN=1`): its Present generates and paces the
        // frame (driver-assisted pacing on cards that have it); ours only configures and prepares.
        let mut proxy = PROXY.lock().unwrap_or_else(|e| e.into_inner());
        let on_proxy = proxy.as_ref().is_some_and(|p| p.chain.as_raw() == f.swap_chain);
        if let Some(p) = proxy.as_mut().filter(|_| on_proxy)
            && p.configured.is_some_and(|(h, _)| h != self.handle)
            && !off(p)
        {
            return Err("AMD's swap chain still has the previous effect attached".to_owned());
        }
        let sc_flags = if on_proxy { 0 } else { NO_SWAP_CHAIN };
        // A context made for another size than the chain's buffers (a resize since): not generated on it.
        let scene = if let Some(p) = proxy.as_mut().filter(|_| on_proxy) {
            // SAFETY: the proxy lock keeps the swap chain live during this query.
            let chain = unsafe { p.chain.GetDesc1() }
                .map_err(|_| "could not query AMD's swap chain".to_owned())?;
            if [chain.Width, chain.Height] != self.display {
                return Err("AMD's swap chain changed size since the context was made".to_owned());
            }
            f.hudless
                .filter(|_| f.size == self.display && f.format == chain.Format)
                .and_then(|source| {
                    self.proxy_scenes.prepare(list, source, &chain, || wait_for_presents(p))
                })
        } else {
            f.hudless
        };
        let rect = if on_proxy { [0, 0, self.display[0] as i32, self.display[1] as i32] } else { rect };
        let configure = Configure {
            header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
            swap_chain: f.swap_chain,
            present_callback: std::ptr::null(),
            present_callback_context: std::ptr::null_mut(),
            generation_callback: if on_proxy { generation_callback as *const c_void } else { std::ptr::null() },
            generation_callback_context: if on_proxy { handle } else { std::ptr::null_mut() },
            enabled: true,
            allow_async: false,
            hudless: scene.map_or(Resource::NONE, |t| ffx::resource(t, ffx::STATE_COMPUTE_READ)),
            flags: sc_flags,
            only_generated: false,
            rect,
            frame,
        };
        // SAFETY: a context the runtime made and a description that lives
        // until the call returns.
        let result =
            unsafe { api.call(|exports| (exports.configure)(&mut handle, &configure.header)) };
        if result != OK {
            return Err(format!("configuring returned FidelityFX {result}"));
        }
        if let Some(p) = proxy.as_mut().filter(|_| on_proxy) {
            p.configured = Some((self.handle, frame));
        }
        drop(proxy);
        let prepare = Prepare {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION_PREPARE_V2),
            frame,
            flags: sc_flags,
            list: list.as_raw(),
            render: f.render,
            jitter: f.jitter,
            vectors_scale: f.vectors_scale.map(|v| if v == 0.0 { 1.0 } else { v }),
            frame_ms: f.frame_ms,
            reset: f.reset,
            near: f.planes[0],
            far: f.planes[1],
            fov: f.fov,
            // As AMD's sample: the runtime's own unit.
            meters: 0.0,
            depth: ffx::resource(f.depth, ffx::STATE_COMPUTE_READ),
            vectors: ffx::resource(f.vectors, ffx::STATE_COMPUTE_READ),
            position: f.position,
            up: f.up,
            right: f.right,
            forward: f.forward,
        };
        if frame == 0 {
            tracing::info!(
                version = %self.provider,
                render = ?f.render,
                on_proxy,
                "FSR frame generation: preparing frame 0"
            );
        }
        // SAFETY: as above; an open list of ours and live textures.
        let result =
            unsafe { api.call(|exports| (exports.dispatch)(&mut handle, &prepare.header)) };
        if result != OK {
            return Err(format!("the preparation returned FidelityFX {result}"));
        }
        if on_proxy {
            return Ok(());
        }
        let mut outputs = [Resource::NONE; 4];
        outputs[0] = ffx::resource(f.output, ffx::STATE_UNORDERED_ACCESS);
        // scRGB's 1.0 is 80 nits; PQ is encoded against the display's peak.
        let (transfer, luminance) = if f.hdr10 {
            // PQ's encoding spans 0 to 10,000 nits; the display's own peak is
            // handled by the panel, not by this transfer range.
            (TRANSFER_PQ, [0.0, 10_000.0])
        } else if hdr(f.format) {
            (TRANSFER_SCRGB, [0.0, 80.0])
        } else {
            (TRANSFER_SRGB, [0.0, 0.0])
        };
        let generate = Generate {
            header: Header::new(ffx::DISPATCH_FRAMEGENERATION),
            list: list.as_raw(),
            picture: ffx::resource(f.picture, ffx::STATE_COMPUTE_READ),
            outputs,
            count: 1,
            reset: f.reset,
            transfer,
            luminance,
            rect,
            frame,
        };
        // SAFETY: as above.
        let result =
            unsafe { api.call(|exports| (exports.dispatch)(&mut handle, &generate.header)) };
        if result != OK {
            return Err(format!("the generation returned FidelityFX {result}"));
        }
        Ok(())
    }
}

// ---- AMD's frame generation swap chain (`JAXE_FSR_FG_SWAPCHAIN=1`), from larp 1.3.2's `LARP_FSR_FG_PROXY` ----
// The pictures go through AMD's replacement swap chain (FSR SDK 2.4: Frame Generation (Swapchain) 4.0), which makes
// the generated frame at Present and paces real and generated frames itself; on RDNA 4 with a recent driver that is
// driver-assisted frame pacing (hardware flip metering). Off: our own presenting paces them, as before.

const CREATE_SWAP_CHAIN: u64 = 0x0003_0006;
const WAIT_FOR_PRESENTS: u64 = 0x0003_0007;
const SWAP_CHAIN_VERSION: u64 = 0x0003_000B;

/// `ffxCreateContextDescFrameGenerationSwapChainForHwndDX12`.
#[repr(C)]
struct CreateSwapChain {
    header: Header,
    swap_chain: *mut *mut c_void,
    hwnd: windows::Win32::Foundation::HWND,
    desc: *const windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_DESC1,
    fullscreen: *const windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_FULLSCREEN_DESC,
    factory: *mut c_void,
    queue: *mut c_void,
}
const _: () = assert!(std::mem::size_of::<CreateSwapChain>() == 64);

/// AMD's swap chain context, and the frame generation context configured on it with its last frame.
struct Proxy {
    handle: ffx::Context,
    chain: windows::Win32::Graphics::Dxgi::IDXGISwapChain3,
    configured: Option<(ffx::Context, u64)>,
    // When the owning Context drops before detach succeeds, keep both
    // configured (the live effect handle) and its scene textures here.
    retired: Option<hudless::Scenes>,
}
// SAFETY: used under `PROXY`; AMD synchronises its own presenting threads.
unsafe impl Send for Proxy {}

static PROXY: std::sync::Mutex<Option<Proxy>> = std::sync::Mutex::new(None);

impl Drop for Proxy {
    fn drop(&mut self) {
        // The global proxy is only replaced after a successful detach.
        debug_assert!(self.configured.is_none());
        if let Some(api) = ffx::api().filter(|_| !self.handle.is_null()) {
            // SAFETY: our swap chain context; its presents were waited for (`off`).
            unsafe { api.call(|exports| (exports.destroy)(&mut self.handle, std::ptr::null())) };
        }
    }
}

/// `JAXE_FSR_FG_SWAPCHAIN=1`: FSR frame generation presents through AMD's swap chain.
pub(crate) fn proxy_requested() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_FSR_FG_SWAPCHAIN").is_ok_and(|v| v.trim() == "1"))
}

/// Whether `chain` is AMD's swap chain (the pictures of FSR frame generation go there once each).
pub(crate) fn on_proxy(chain: &windows::Win32::Graphics::Dxgi::IDXGISwapChain3) -> bool {
    PROXY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|p| p.chain.as_raw() == chain.as_raw())
}

/// AMD's swap chain for the window, in place of a plain one; `None`: not offered or not made (the plain one then).
pub(crate) fn make_proxy(
    factory: &windows::Win32::Graphics::Dxgi::IDXGIFactory2,
    queue: &windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue,
    hwnd: windows::Win32::Foundation::HWND,
    desc: &windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_DESC1,
) -> Option<windows::Win32::Graphics::Dxgi::IDXGISwapChain3> {
    let made = (|| -> Result<_, String> {
        ffx::prepare()?;
        let api = ffx::api().ok_or("no FidelityFX runtime")?;
        let offered = ffx::versions(CREATE_SWAP_CHAIN);
        // The 4.0 presenter (driver pacing) by default, as larp 1.3.2 runs it; `JAXE_FSR_FG_SWAPCHAIN_VERSION=3.1`
        // asks for the older presenter (larp saw a device removal with 4.0 on one RDNA 4 setup).
        let asked = std::env::var("JAXE_FSR_FG_SWAPCHAIN_VERSION").ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let want = asked.as_deref().unwrap_or("4.0");
        let found = offered
            .iter()
            .find(|(_, n)| n.starts_with(want))
            .or_else(|| offered.iter().find(|(_, n)| n.starts_with("4.")))
            .or_else(|| offered.iter().find(|(_, n)| n.starts_with("3.1")));
        tracing::info!(offered = ?offered.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(), want,
            "FSR frame generation: AMD swap chain versions");
        let (id, name) = found.ok_or_else(|| format!("no AMD frame generation swap chain offered ({offered:?})"))?;
        let mut version = CreateVersion { header: Header::new(SWAP_CHAIN_VERSION), version: (4 << 22) };
        let mut pin = OverrideVersion { header: Header { kind: ffx::OVERRIDE_VERSION, next: &mut version.header }, id: *id };
        let mut raw = std::ptr::null_mut();
        let factory: windows::Win32::Graphics::Dxgi::IDXGIFactory = factory.cast().map_err(|e| e.to_string())?;
        let mut create = CreateSwapChain {
            header: Header { kind: CREATE_SWAP_CHAIN, next: &mut pin.header },
            swap_chain: &mut raw,
            hwnd,
            desc,
            fullscreen: std::ptr::null(),
            factory: factory.as_raw(),
            queue: queue.as_raw(),
        };
        let mut handle = std::ptr::null_mut();
        // SAFETY: live factory, window, queue and descriptions for the call.
        let result = unsafe {
            api.call(|exports| (exports.create)(&mut handle, &mut create.header, std::ptr::null()))
        };
        if result != OK || handle.is_null() || raw.is_null() {
            if !handle.is_null() {
                // SAFETY: the context the call made.
                unsafe { api.call(|exports| (exports.destroy)(&mut handle, std::ptr::null())) };
            }
            return Err(format!("creating AMD's swap chain returned FidelityFX {result}"));
        }
        // SAFETY: the call hands one owned reference out.
        let chain4 = unsafe { windows::Win32::Graphics::Dxgi::IDXGISwapChain4::from_raw(raw) };
        let chain: windows::Win32::Graphics::Dxgi::IDXGISwapChain3 = chain4.cast().map_err(|e| e.to_string())?;
        tracing::info!(version = %name, "FSR frame generation: AMD's swap chain made (it paces the generated frames)");
        Ok(Proxy { handle, chain, configured: None, retired: None })
    })();
    match made {
        Ok(p) => {
            let chain = p.chain.clone();
            let mut slot = PROXY.lock().unwrap_or_else(|e| e.into_inner());
            if slot.as_mut().is_some_and(|previous| !off(previous)) {
                return None;
            }
            *slot = Some(p);
            Some(chain)
        }
        Err(why) => {
            tracing::warn!(%why, "FSR frame generation: AMD's swap chain not made; jaxe's presenting paces the frames");
            None
        }
    }
}

/// Frame generation off on AMD's swap chain (resize, generation turned off): its presents are waited for and the
/// frame generation context is detached. Nothing when none is configured.
pub(crate) fn proxy_off() -> bool {
    PROXY.lock().unwrap_or_else(|e| e.into_inner()).as_mut().is_none_or(off)
}

fn wait_for_presents(p: &mut Proxy) -> bool {
    let Some(api) = ffx::api() else { return false };
    // SAFETY: the live swap chain context; this waits for its outstanding presents.
    let result = unsafe {
        api.call(|exports| (exports.dispatch)(&mut p.handle, &Header::new(WAIT_FOR_PRESENTS)))
    };
    if result != OK {
        tracing::warn!(result, "FSR frame generation: waiting for AMD's presents failed");
    }
    result == OK
}

fn off(p: &mut Proxy) -> bool {
    if p.configured.is_none() {
        return true;
    }
    let drained = wait_for_presents(p);
    detach(
        &mut p.configured,
        &mut p.retired,
        drained,
        |effect, frame| disable(effect, frame, p.chain.as_raw()),
        destroy_effect,
    )
}

// Even if the Context is gone, keep its effect and textures together until
// the last reader has finished and the callback has been removed.
fn detach<T>(
    configured: &mut Option<(ffx::Context, u64)>,
    retired: &mut Option<T>,
    drained: bool,
    disable: impl FnOnce(ffx::Context, u64) -> bool,
    destroy: impl FnOnce(ffx::Context),
) -> bool {
    let Some((effect, frame)) = *configured else { return true };
    if !drained || !disable(effect, frame) {
        return false;
    }
    *configured = None;
    if let Some(_scenes) = retired.take() {
        destroy(effect);
    }
    true
}

#[test]
fn failed_drain_or_detach_keeps_the_retired_effect_until_retry() {
    use std::rc::Rc;
    let effect = std::ptr::dangling_mut();
    let mut configured = Some((effect, 12));
    let scenes = Rc::new(());
    let mut retired = Some(scenes.clone());
    for (wait, disabled) in [(false, true), (true, false), (true, true)] {
        let mut destroyed = false;
        let done = detach(
            &mut configured,
            &mut retired,
            wait,
            |h, frame| {
                assert!(wait);
                assert_eq!((h, frame), (effect, 12));
                disabled
            },
            |h| {
                assert_eq!(h, effect);
                assert_eq!(Rc::strong_count(&scenes), 2);
                destroyed = true;
            },
        );
        assert_eq!(done, wait && disabled);
        assert_eq!(destroyed, done);
        assert_eq!(configured.is_some(), !done);
        assert_eq!(Rc::strong_count(&scenes), if done { 1 } else { 2 });
    }

    // Detaching a context that is still owned must not destroy it.
    configured = Some((effect, 15));
    assert!(detach(&mut configured, &mut retired, true, |_, _| true, |_| panic!()));
    assert!(configured.is_none());
}

fn disable(effect: ffx::Context, frame: u64, chain: *mut c_void) -> bool {
    let Some(api) = ffx::api() else { return false };
    let off = Configure {
        header: Header::new(ffx::CONFIGURE_FRAMEGENERATION),
        swap_chain: chain,
        present_callback: std::ptr::null(),
        present_callback_context: std::ptr::null_mut(),
        generation_callback: std::ptr::null(),
        generation_callback_context: std::ptr::null_mut(),
        enabled: false,
        allow_async: false,
        hudless: Resource::NONE,
        flags: 0,
        only_generated: false,
        rect: [0; 4],
        frame,
    };
    let mut handle = effect;
    // SAFETY: the frame generation context is still live (its drop calls this first).
    let result = unsafe { api.call(|exports| (exports.configure)(&mut handle, &off.header)) };
    if result != OK {
        tracing::warn!(result, "FSR frame generation: detaching from AMD's swap chain failed");
        return false;
    }
    true
}

/// AMD's presenter calls this with its own list, back buffer and output: the generation itself.
unsafe extern "C" fn generation_callback(params: *mut Header, effect: *mut c_void) -> u32 {
    let Some(api) = ffx::api() else { return ffx::ERROR };
    let mut effect = effect;
    // SAFETY: the SDK's dispatch description; the effect lives while configured (`off` before its drop).
    let result = unsafe { api.call(|exports| (exports.dispatch)(&mut effect, params)) };
    // AMD's chain presents the generated frame itself: counted with ours (F1 counter, benchmark).
    if result == OK {
        crate::overlay::perf::presented();
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| tracing::info!(result, "FSR frame generation: AMD's swap chain generated its first frame"));
    result
}

/// The size of AMD's swap chain's buffers, while there is one.
fn proxy_size() -> Option<[u32; 2]> {
    PROXY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|p| chain_size(&p.chain))
}

fn chain_size(chain: &windows::Win32::Graphics::Dxgi::IDXGISwapChain3) -> Option<[u32; 2]> {
    // SAFETY: a plain query of a live swap chain.
    let d = unsafe { chain.GetDesc1() }.ok()?;
    Some([d.Width, d.Height])
}
