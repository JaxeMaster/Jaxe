//! AMD FSR in place of the title's FidelityFX upscaler: the second answer
//! of [`crate::dlss`], whose four entry points pass a context made for FSR
//! here. The title's descriptions are FidelityFX's public API, the same
//! structures AMD's PC runtime takes ([`crate::ffx`]), so FSR is the title's
//! own calls passed on with what names the console replaced by the host's:
//! the backend description, the command list and the resources.
//!
//! The runtime picks the newest upscaler the card has (FSR 4 on the AMD
//! cards that have it, else FSR 3.1); [`version`] says which.
//!
//! AMD's documents ask that every input be readable by a compute shader
//! when the dispatch is recorded, and the output writable
//! (`super-resolution-upscaler.md`, "Input resources"). A title texture's
//! host texture is driven by enhanced barriers alone (`crate::barriers`),
//! and is in the layout the title's barriers leave it in: the state the
//! title states in the description. So each resource is stated as the
//! title states it where that holds the read or unordered access the
//! runtime needs; one stated without (the title's reactive and
//! transparency masks, left as its mask pass wrote them,
//! `gctx_ffx_dispatch_pass_q`) is moved for the
//! dispatch and back by a transition of the title's kind
//! ([`crate::barriers::title_transition`]). A format alias reads a separate
//! texture instead. Refresh it before moving any potential source, and
//! omit it if the copy failed. The SDK has no backend source, so whether
//! the runtime records additional barriers is unknown.

mod highlights;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::core::Interface;

use crate::dlss::InputAlias;
use crate::ffx::{self, Header};
use crate::object::This;

/// `ffxCreateContextDescUpscale`.
#[repr(C)]
#[derive(Clone, Copy)]
struct CreateUpscale {
    header: Header,
    flags: u32,
    max_render: [u32; 2],
    max_upscale: [u32; 2],
    message: Option<Message>,
}

/// `ffxCreateContextDescUpscaleVersion`: the version of the headers the
/// descriptions' layout is from.
#[repr(C)]
struct UpscaleVersion {
    header: Header,
    version: u32,
}

/// `ffxApiMessage`.
type Message = unsafe extern "C" fn(kind: u32, text: *const u16);

/// `ffxDispatchDescUpscale` (its booleans as bytes, as the title writes
/// them).
#[repr(C)]
#[derive(Clone, Copy)]
struct DispatchUpscale {
    header: Header,
    command_list: *mut c_void,
    /// Colour, depth, motion vectors, exposure, reactive, transparency and
    /// composition, output.
    resources: [ffx::Resource; 7],
    jitter: [f32; 2],
    vectors_scale: [f32; 2],
    render: [u32; 2],
    upscale: [u32; 2],
    sharpen: u8,
    sharpness: f32,
    frame_ms: f32,
    pre_exposure: f32,
    reset: u8,
    planes: [f32; 2],
    fov: f32,
    meters: f32,
    flags: u32,
}

const _: () = {
    assert!(std::mem::size_of::<ffx::Resource>() == 0x30);
    assert!(std::mem::size_of::<CreateUpscale>() == 0x30);
    assert!(std::mem::offset_of!(DispatchUpscale, jitter) == 0x168);
    assert!(std::mem::offset_of!(DispatchUpscale, sharpness) == 0x18C);
    assert!(std::mem::offset_of!(DispatchUpscale, reset) == 0x198);
    assert!(std::mem::size_of::<DispatchUpscale>() == 0x1B0);
};

const OUTPUT: usize = 6;
/// The inputs the dispatch cannot do without: colour, depth, motion
/// vectors.
const REQUIRED: [usize; 3] = [0, 1, 2];

/// `FFX_UPSCALE_ENABLE_*` create flags the frame generation is told.
const DISPLAY_RESOLUTION_MV: u32 = 1 << 1;
const MV_JITTERED: u32 = 1 << 2;
const DEPTH_INVERTED: u32 = 1 << 3;

/// The runtime's answer, at the first ask.
static PREPARED: OnceLock<Result<String, String>> = OnceLock::new();

/// Makes the runtime ready ([`crate::ffx::prepare`]) and checks that it
/// offers an upscaler on the host device. Ok: the line to print; Err: why
/// FSR is not used.
pub fn prepare() -> Result<String, String> {
    PREPARED
        .get_or_init(|| {
            let line = ffx::prepare()?;
            if ffx::versions(ffx::CREATE_UPSCALE).is_empty() {
                return Err(format!(
                    "the FidelityFX runtime offers no upscaler on this device ({line})"
                ));
            }
            Ok(line)
        })
        .clone()
}

/// FSR can answer: [`prepare`] found the runtime and an upscaler.
pub fn ready() -> bool {
    PREPARED.get().is_some_and(Result::is_ok)
}

/// The version the last context made runs, as the runtime names it.
static RUNNING: Mutex<Option<String>> = Mutex::new(None);

/// The upscaler version the F10 menu (or the launcher, through the settings file) asks for: "3.1", "4.1"; `None`:
/// `JAXE_FSR_VERSION`'s, else the newest the runtime offers. Taken by the next context made ([`create`]): the
/// title makes its context again at its frame reset, which a change asks for ([`asked_version_key`]).
static ASKED_VERSION: Mutex<Option<String>> = Mutex::new(None);
static ASKED_VERSION_KEY: AtomicU32 = AtomicU32::new(0);

/// Asks for an upscaler version ("3.1", "4.1"; `None` as without the setting), from any thread.
pub fn ask_version(version: Option<&str>) {
    let version = version.map(str::trim).filter(|v| !v.is_empty());
    // Its digits as a number (3.1 -> 31), for the upscaler's choice ([`crate::dlss`]): a change raises the title's
    // frame reset, which makes the context again.
    let key = version.map_or(0, |v| {
        v.chars()
            .filter_map(|c| c.to_digit(10))
            .take(3)
            .fold(0, |n, d| n * 10 + d)
    });
    *ASKED_VERSION.lock().unwrap_or_else(|e| e.into_inner()) = version.map(str::to_owned);
    ASKED_VERSION_KEY.store(key, Relaxed);
}

/// [`ask_version`]'s choice as a number (0: none), part of what the upscaler takes at the title's frame reset.
pub(crate) fn asked_version_key() -> u32 {
    ASKED_VERSION_KEY.load(Relaxed)
}

/// The FSR version that answers: the one the last context made runs, else
/// the newest the runtime offers (the one it picks).
pub fn version() -> Option<String> {
    let running = RUNNING.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // (The overlay asks every 500 ms, upscaler off too: what the runtime offers is asked once, a native
    // query on the display thread each time made frame spikes.)
    static OFFERED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    running.or_else(|| {
        if !ready() {
            return None;
        }
        OFFERED
            .get_or_init(|| {
                ffx::versions(ffx::CREATE_UPSCALE)
                    .into_iter()
                    .next()
                    .map(|v| v.1)
            })
            .clone()
    })
}

/// The runtime's context. Destroyed when the last share goes: the title's
/// context's, and each host list's that recorded a dispatch of it
/// ([`crate::host::HostList::hold`]), let go once it has run: the runtime
/// releases its resources at once.
struct Runtime {
    /// One caller at a time (`crate::ffx::Api`).
    context: Mutex<ffx::Context>,
    anr: Mutex<crate::anr::Upscaler>,
    /// What the context was made for: the title's flags, its render and
    /// upscale sizes and the headers' version. A cached runtime is adopted
    /// again only for the same.
    identity: Identity,
    highlights: Option<highlights::Pass>,
    fsr4: bool,
    /// Whether the next dispatch asks the runtime to reset: the temporal
    /// history is gone after context reuse or a missed dispatch.
    reset_next: AtomicBool,
}

/// What an upscaler context was made for, to tell one from another.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    flags: u32,
    max_render: [u32; 2],
    max_upscale: [u32; 2],
    version: Option<u32>,
    /// The version the F10 menu asked for ([`asked_version_key`]): a change
    /// remakes the context, so a cached runtime of the old version is not
    /// taken back.
    asked: u32,
}

/// One reusable runtime, kept across the title's frame resets: the title
/// destroys and re-creates its context at every reset, and making a new one
/// costs the card a full set of resources (about 1.2 ms on an RX 9070 XT).
/// A cached runtime is adopted again for the same flags and sizes; its
/// temporal history is lost, so the first dispatch after that asks the
/// runtime to reset.
static CACHED: Mutex<Option<Arc<Runtime>>> = Mutex::new(None);

/// Frees the cached runtime (the upscaler changed, or the card is going
/// away).
pub(crate) fn clear_cache() {
    let old = CACHED.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(old);
}

// SAFETY: the runtime's handle, used under its lock.
unsafe impl Send for Runtime {}
// SAFETY: as above.
unsafe impl Sync for Runtime {}

impl Drop for Runtime {
    fn drop(&mut self) {
        // The runtime is gone for good: the cache was cleared, or it was
        // replaced by another one. The runtime's context goes with it.
        let Some(api) = ffx::api() else { return };
        let context = self.context.get_mut().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a context the runtime made, used by nothing still to run.
        let result = unsafe { api.call(|exports| (exports.destroy)(context, std::ptr::null())) };
        if result != ffx::OK {
            tracing::warn!(result, "FSR: a context could not be destroyed");
        }
        DESTROYED.fetch_add(1, Relaxed);
    }
}

/// The FSR side of a context the title made: the runtime's, if it made one.
pub(crate) struct Context {
    runtime: Option<Arc<Runtime>>,
}

impl Drop for Context {
    fn drop(&mut self) {
        // The title destroyed its context: the runtime is kept for the next
        // one of the same kind (see [`CACHED`]), so the card does not make a
        // new set of resources for it. Its temporal history is gone with the
        // title's context, so the next dispatch after it is adopted again
        // asks the runtime to reset.
        if let Some(rt) = self.runtime.take() {
            rt.reset_next.store(true, Relaxed);
            let old = CACHED.lock().unwrap_or_else(|e| e.into_inner()).replace(rt);
            drop(old);
        }
    }
}

/// Since the start: contexts made and destroyed, and refused.
static CREATED: AtomicU64 = AtomicU64::new(0);
static DESTROYED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
/// Since the last report: dispatches recorded, failed, and with nothing
/// recorded (no host list, resource or context).
static EVALUATED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);

/// The runtime's messages, the first 50.
unsafe extern "C" fn message(kind: u32, text: *const u16) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if text.is_null() || SAID.fetch_add(1, Relaxed) >= 50 {
        return;
    }
    let mut len = 0;
    // SAFETY: the runtime passes a terminated string, valid for the call.
    while unsafe { text.add(len).read() } != 0 {
        len += 1;
    }
    // SAFETY: `len` characters, read above.
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) });
    let kind = if kind == 0 { "error" } else { "warning" };
    tracing::warn!(kind, "FSR: the runtime says: {}", text.trim_end());
}

/// The version description in the chain of the title's creation, if it has
/// one.
fn title_version(desc: *const u8) -> Option<u32> {
    // SAFETY: the title's description, its header first.
    let mut next = unsafe { desc.cast::<Header>().read_unaligned() }.next;
    // (The title chains two: its console backend's and the version.)
    for _ in 0..8 {
        if next.is_null() {
            return None;
        }
        // SAFETY: a description of the title's chain.
        let header = unsafe { next.read_unaligned() };
        if header.kind == ffx::CREATE_UPSCALE_VERSION {
            // SAFETY: `ffxCreateContextDescUpscaleVersion`.
            return Some(unsafe { next.cast::<UpscaleVersion>().read_unaligned() }.version);
        }
        next = header.next;
    }
    None
}

/// The title's `ffxCreateContextDescUpscale` made on the PC runtime: its
/// flags and sizes, its version description, the host device's backend in
/// place of its console's, and a message callback of ours (the title gives
/// none). Returns the context and the runtime's result; a refused context
/// has no runtime, and its dispatches record nothing.
pub(crate) fn create(desc: *const u8) -> (Context, u32) {
    let _zone = jaxe_tracy::zone!("upscaler: FSR context");
    // SAFETY: the title's description of this type.
    let mut title = unsafe { desc.cast::<CreateUpscale>().read_unaligned() };
    if ffx::force_auto_exposure() {
        title.flags |= ffx::AUTO_EXPOSURE;
    }
    let refused = |why: &str, result: u32| {
        REFUSED.fetch_add(1, Relaxed);
        tracing::error!(
            result,
            "FSR: the title's upscaler context was not made: {why}; its dispatches record nothing and the output keeps \
             what it had"
        );
        (
            Context { runtime: None },
            if result == ffx::OK {
                ffx::ERROR
            } else {
                result
            },
        )
    };
    let Some(api) = ffx::api() else {
        return refused("no FidelityFX runtime", ffx::ERROR);
    };
    let Some(mut backend) = ffx::backend() else {
        return refused("no host device", ffx::ERROR);
    };
    let version = title_version(desc);
    // A runtime kept from an earlier context of the same kind (the title
    // destroys and re-creates its context at every frame reset): the card
    // does not make a new set of resources for it.
    let identity = Identity {
        flags: title.flags,
        max_render: title.max_render,
        max_upscale: title.max_upscale,
        version,
        asked: asked_version_key(),
    };
    {
        let mut cache = CACHED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rt) = cache.take() {
            if rt.identity == identity {
                tracing::info!(
                    "FSR: the title's upscaler context made again: the runtime of the earlier one is taken back (its \
                     temporal history is gone, so the first dispatch resets it)"
                );
                rt.reset_next.store(true, Relaxed);
                return (Context { runtime: Some(rt) }, ffx::OK);
            }
            drop(rt);
        }
    }
    let mut version_desc = UpscaleVersion {
        header: Header::new(ffx::CREATE_UPSCALE_VERSION),
        version: version.unwrap_or(0),
    };
    let asked = ASKED_VERSION
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut override_desc = asked
        .or_else(|| std::env::var("JAXE_FSR_VERSION").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .and_then(|want| {
            ffx::versions(ffx::CREATE_UPSCALE)
                .into_iter()
                .find(|(_, name)| name == &want || name.starts_with(&format!("{want}.")))
                .map(|(id, name)| {
                    tracing::info!(requested = %want, selected = %name, id = format_args!("{id:#x}"), "FSR: overriding upscaler version (settings or JAXE_FSR_VERSION)");
                    ffx::OverrideVersion {
                        header: Header::new(ffx::OVERRIDE_VERSION),
                        version_id: id,
                    }
                })
        });
    if version.is_some() {
        // Linked from its end: the override after the version, then the version after the backend.
        if let Some(ref mut ov) = override_desc {
            version_desc.header.next = &mut ov.header;
        }
        backend.header.next = &mut version_desc.header;
    } else if let Some(ref mut ov) = override_desc {
        backend.header.next = &mut ov.header;
    }
    let mut create = CreateUpscale {
        header: Header {
            kind: ffx::CREATE_UPSCALE,
            next: &mut backend.header,
        },
        flags: title.flags,
        max_render: title.max_render,
        max_upscale: title.max_upscale,
        message: Some(message as Message),
    };
    let mut context: ffx::Context = std::ptr::null_mut();
    // (What the context takes of the card is in no pool of the account:
    // the system's figures around its making say it.)
    let memory = |when| {
        if let Some(host) = crate::host::host() {
            host.log_video_memory(when);
        }
    };
    memory("right before the FSR context is made");
    // SAFETY: the runtime's call with a chain of our descriptions, alive
    // for the call.
    let result = unsafe {
        api.call(|exports| (exports.create)(&mut context, &mut create.header, std::ptr::null()))
    };
    memory("right after the FSR context is made");
    if result != ffx::OK || context.is_null() {
        return refused("the runtime refused it", result);
    }
    CREATED.fetch_add(1, Relaxed);
    let running = ffx::provider(&mut context);
    tracing::info!(
        flags = format_args!("{:#x}", title.flags),
        max_render = format_args!("{}x{}", title.max_render[0], title.max_render[1]),
        max_upscale = format_args!("{}x{}", title.max_upscale[0], title.max_upscale[1]),
        headers = version.map_or("none".to_owned(), |v| format!(
            "{}.{}.{}",
            v >> 22,
            (v >> 12) & 0x3FF,
            v & 0xFFF
        )),
        runs = running.as_deref().unwrap_or("?"),
        "FSR: the title's upscaler context made"
    );
    let fsr4 = running.as_deref().is_some_and(|v| v.starts_with("4."));
    if title.flags & (MV_JITTERED | DISPLAY_RESOLUTION_MV) == 0 {
        crate::headlights::prepare();
    }
    let highlights = highlights::Pass::for_provider(running.as_deref(), title.flags);
    *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = running;
    (
        Context {
            runtime: Some(Arc::new(Runtime {
                context: Mutex::new(context),
                anr: Mutex::default(),
                identity,
                fsr4,
                highlights,
                reset_next: AtomicBool::new(false),
            })),
        },
        ffx::OK,
    )
}

/// `ffxQuery` on an FSR context: the jitter phase count, jitter offset and
/// memory queries passed to the runtime on its context, with no chain (each
/// is a header, plain values and out pointers into the title's memory).
/// None: not passed (no runtime context, or another query), for
/// [`crate::dlss::query`] to answer.
pub(crate) fn query(ctx: &Context, desc: *mut u8) -> Option<u32> {
    let runtime = ctx.runtime.as_ref()?;
    let api = ffx::api()?;
    // SAFETY: the title's description, its header first.
    let kind = unsafe { desc.cast::<Header>().read_unaligned() }.kind;
    let size = match kind {
        ffx::QUERY_UPSCALE_JITTER_PHASE_COUNT => 0x20,
        ffx::QUERY_UPSCALE_JITTER_OFFSET => 0x28,
        ffx::QUERY_UPSCALE_GPU_MEMORY => 0x18,
        _ => return None,
    };
    let mut copy = [0u64; 5];
    // SAFETY: the title's description of `size` bytes, into ours of 40.
    unsafe {
        std::ptr::copy_nonoverlapping(desc.cast_const(), copy.as_mut_ptr().cast::<u8>(), size)
    };
    copy[1] = 0;
    let mut context = runtime.context.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the runtime's context and a description of the type it names.
    Some(unsafe { api.call(|exports| (exports.query)(&mut *context, copy.as_mut_ptr().cast())) })
}

/// `FfxApiResourceState` bits as the legacy D3D12 states the runtime's
/// barriers give them (`ffxGetDX12StateFromResourceState`).
fn legacy_state(state: u32) -> u32 {
    const MAP: [(u32, u32); 9] = [
        (ffx::STATE_UNORDERED_ACCESS, 0x8),
        (ffx::STATE_COMPUTE_READ, 0x40),
        (1 << 3, 0x80),  // pixel read
        (1 << 4, 0x800), // copy source
        (1 << 5, 0x400), // copy destination
        (1 << 6, 0x200), // indirect argument
        (1 << 8, 0x4),   // render target
        (1 << 9, 0x10),  // depth attachment
        (1 << 0, 0),     // common
    ];
    MAP.iter()
        .filter(|(bit, _)| state & bit != 0)
        .fold(0, |s, (_, legacy)| s | legacy)
}

fn once_failed(what: &str, result: u32) {
    FAILED.fetch_add(1, Relaxed);
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::error!(
            what,
            result,
            "FSR: a call failed; the title's upscaled picture is not written (said once; counted)"
        );
    }
}

// Alias preparation follows VGLALALA's skuza-oss/vodka#3606 and
// LarpCity/larp#187, integrated with Jaxe's barrier batching.
/// Only independent textures can share one barrier group. Preserve the
/// original scalar calls for depth twins, pooled aliases and repeated
/// host resources, and for states outside legacy_state's mapping.
struct UpscalePlan {
    aliases: [InputAlias; OUTPUT],
    transitions: [(usize, u32, u32); 7],
    count: usize,
    batch: bool,
    states: [u32; 7],
}

impl UpscalePlan {
    fn new(
        named: [This; 7],
        mut states: [u32; 7],
        mut prepare: impl FnMut(This) -> InputAlias,
        mut lookup: impl FnMut(This) -> Option<(usize, bool)>,
    ) -> Self {
        let mut aliases = [InputAlias::Direct; OUTPUT];
        let mut transitions = [(0, 0, 0); 7];
        let mut count = 0;
        let mut seen = [0; 7];
        let mut batch = true;
        for (i, &resource) in named.iter().enumerate() {
            if resource.is_null() {
                continue;
            }
            // Refresh every view before record() can move its source. The
            // title describes the producer's layout. A separate copy rests
            // in COMMON, which already permits the shader read.
            if i != OUTPUT {
                // The SDK cannot sample its own output. Check before a
                // copy could overwrite it, including on a skipped frame.
                aliases[i] = if resource == named[OUTPUT] {
                    InputAlias::Failed
                } else {
                    prepare(resource)
                };
                match aliases[i] {
                    InputAlias::Direct => {}
                    InputAlias::Copied => {
                        states[i] = ffx::STATE_COMPUTE_READ;
                        continue;
                    }
                    InputAlias::Failed => continue,
                }
            }
            let Some((id, shared)) = lookup(resource) else {
                continue;
            };
            let repeated = seen[..i].contains(&id);
            batch &= !repeated;
            seen[i] = id;
            let need = if i == OUTPUT {
                ffx::STATE_UNORDERED_ACCESS
            } else {
                ffx::STATE_COMPUTE_READ
            };
            // The same direct mask may occupy both slots. Move it only
            // once and report the resulting state at every binding.
            if repeated
                && transitions[..count]
                    .iter()
                    .any(|t| t.0 == resource as usize)
            {
                states[i] = need;
                continue;
            }
            if states[i] & need == 0 {
                const KNOWN: u32 = 0x37f; // bits 0..=6, 8 and 9 in legacy_state
                batch &= !shared && states[i] != 0 && states[i] & !KNOWN == 0;
                transitions[count] = (resource as usize, legacy_state(states[i]), legacy_state(need));
                states[i] = need;
                if repeated {
                    for j in 0..i {
                        if named[j] == resource {
                            states[j] = need;
                        }
                    }
                }
                count += 1;
            }
        }
        Self {
            aliases,
            transitions,
            count,
            batch,
            states,
        }
    }

    /// Never fall back to stale contents, even if a host texture exists.
    fn bind<T>(
        &self,
        named: [This; 7],
        mut input: impl FnMut(This, bool) -> Option<T>,
        output: impl FnOnce(This) -> Option<T>,
    ) -> [Option<T>; 7] {
        let mut host = [const { None }; 7];
        for (i, alias) in self.aliases.iter().enumerate() {
            if !named[i].is_null() && *alias != InputAlias::Failed {
                host[i] = input(named[i], *alias == InputAlias::Copied);
            }
        }
        host[OUTPUT] = output(named[OUTPUT]);
        host
    }

    fn record(&self, list: &crate::host::HostList, restore: bool) {
        static BATCH: OnceLock<bool> = OnceLock::new();
        // Copies need ordering even when all direct bindings already
        // have the right layout. One dependency covers all the inputs.
        if !restore && self.aliases.contains(&InputAlias::Copied) {
            crate::barriers::upscale_copy_wait(list);
        }
        if self.count == 0 {
            return;
        }
        let batch = self.batch && self.count > 1 && *BATCH.get_or_init(|| {
            match std::env::var("JAXE_FSR_BATCH_BARRIERS").as_deref() {
                Ok("0") => false,
                Ok("1") => true,
                _ => crate::host::host().is_some_and(|host| host.is_rdna4()),
            }
        });
        crate::barriers::upscale_transitions(
            list,
            &self.transitions[..self.count],
            restore,
            batch,
        );
    }
}

#[test]
fn upscale_plan_brackets_only_present_resources_that_change_state() {
    let direct = |_| InputAlias::Direct;
    let named = [1, 2, 3, 0, 4, 5, 6].map(|n| n as This);
    let mut states = [ffx::STATE_COMPUTE_READ; 7];
    states[3..6].fill(ffx::STATE_UNORDERED_ACCESS);
    let plan = UpscalePlan::new(named, states, direct, |p| Some((p as usize, false)));
    assert!(plan.batch);
    assert_eq!(
        &plan.transitions[..plan.count],
        &[(4, 8, 64), (5, 8, 64), (6, 64, 8)]
    );
    assert_eq!(plan.states[3], ffx::STATE_UNORDERED_ACCESS);
    assert_eq!(plan.states[4], ffx::STATE_COMPUTE_READ);
    assert_eq!(plan.states[OUTPUT], ffx::STATE_UNORDERED_ACCESS);
    let unchanged = UpscalePlan::new(named, plan.states, direct, |p| Some((p as usize, false)));
    assert_eq!(unchanged.count, 0);
    assert_eq!(UpscalePlan::new(named, states, direct, |_| None).count, 0);
    assert!(!UpscalePlan::new(named, states, direct, |_| Some((1, false))).batch);
    assert!(!UpscalePlan::new(named, states, direct, |p| Some((p as usize, true))).batch);
    states[4] = 1 << 20;
    assert!(!UpscalePlan::new(named, states, direct, |p| Some((p as usize, false))).batch);
}

#[test]
fn copied_mask_is_readable_and_failed_mask_never_binds_its_old_texture() {
    let named = [1, 2, 3, 0, 5, 6, 7].map(|n| n as This);
    let mut states = [ffx::STATE_COMPUTE_READ; 7];
    states[4..6].fill(ffx::STATE_UNORDERED_ACCESS);
    for (failed, copied) in [(4, 5), (5, 4)] {
        let mut prepared = Vec::new();
        let plan = UpscalePlan::new(
            named,
            states,
            |p| {
                prepared.push(p as usize);
                if p == named[failed] {
                    InputAlias::Failed
                } else if p == named[copied] {
                    InputAlias::Copied
                } else {
                    InputAlias::Direct
                }
            },
            |p| Some((p as usize, false)),
        );
        assert_eq!(prepared, [1, 2, 3, 5, 6]);
        assert_eq!(&plan.transitions[..plan.count], &[(7, 64, 8)]);
        let host = plan.bind(
            named,
            |p, is_copy| {
                assert_ne!(p, named[failed]);
                assert_eq!(is_copy, p == named[copied]);
                Some(p)
            },
            Some,
        );
        assert_eq!(host[failed], None);
        assert_eq!(host[copied], Some(named[copied]));
        assert_eq!(plan.states[copied], ffx::STATE_COMPUTE_READ);
        assert_eq!(host[3], None);
        assert_eq!(host[OUTPUT], Some(named[OUTPUT]));
    }
}

#[test]
#[ignore = "requires a D3D12 adapter with enhanced barriers"]
fn copied_masks_without_layout_changes_record_on_device() {
    let mut states = [ffx::STATE_COMPUTE_READ; 7];
    states[4..].fill(ffx::STATE_UNORDERED_ACCESS);
    let plan = UpscalePlan::new(
        [1, 2, 3, 0, 5, 6, 7].map(|n| n as This),
        states,
        |p| match p as usize {
            5 | 6 => InputAlias::Copied,
            _ => InputAlias::Direct,
        },
        |p| Some((p as usize, false)),
    );
    assert_eq!(plan.count, 0);
    let host = crate::host::host().unwrap();
    let list = host.new_list().unwrap();
    plan.record(&list, false);
    plan.record(&list, true);
    list.close();
    host.execute(&[&list]);
    assert_eq!(host.log_messages(), None);
    // SAFETY: the live device is queried after submission.
    unsafe { host.device.GetDeviceRemovedReason() }.unwrap();
}

/// The runtime ended this process with 0xC0000005 where the title makes its
/// context on a removed device.
#[test]
#[ignore = "run alone, needs JAXE_FSR_PATH and removes this process's D3D12 device"]
fn a_removed_device_is_not_given_to_the_runtime() {
    use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
    use windows::core::Interface;
    prepare().unwrap();
    let make = |width| {
        let desc = CreateUpscale {
            header: Header::new(ffx::CREATE_UPSCALE),
            flags: ffx::AUTO_EXPOSURE,
            max_render: [width, 360],
            max_upscale: [1280, 720],
            message: None,
        };
        create((&raw const desc).cast())
    };
    let (live, code) = make(640);
    assert_eq!((live.runtime.is_some(), code), (true, ffx::OK));
    let cached = ffx::api().unwrap();
    let mut calls = 0;
    let mut count = |_: &ffx::Exports| {
        calls += 1;
        ffx::OK
    };
    assert_eq!(cached.call(&mut count), ffx::OK);
    let device = &crate::host::host().unwrap().device;
    // SAFETY: this process's own device; nothing of the test runs on it.
    unsafe { device.cast::<ID3D12Device5>().unwrap().RemoveDevice() };
    // (Another size: the first context's runtime is not taken back for it.)
    let (refused, code) = make(320);
    assert_eq!((refused.runtime.is_some(), code), (false, ffx::ERROR));
    assert!(ffx::api().is_none());
    assert!(ffx::versions(ffx::CREATE_UPSCALE).is_empty());
    assert_eq!(cached.call(&mut count), ffx::ERROR);
    assert_eq!(calls, 1, "the cached API entered the runtime after removal");
}

fn missing_required<T>(host: &[Option<T>; 7]) -> impl Iterator<Item = usize> + '_ {
    REQUIRED
        .into_iter()
        .chain([OUTPUT])
        .filter(|&i| host[i].is_none())
}

#[test]
fn shared_masks_move_once_and_output_is_never_sampled() {
    let named = [1, 2, 3, 7, 5, 5, 7].map(|n| n as This);
    let mut states = [ffx::STATE_COMPUTE_READ; 7];
    states[3..6].fill(ffx::STATE_UNORDERED_ACCESS);
    for first in [ffx::STATE_UNORDERED_ACCESS, ffx::STATE_PIXEL_COMPUTE_READ] {
        states[4] = first;
        let plan = UpscalePlan::new(
            named,
            states,
            |p| {
                assert_ne!(p, named[OUTPUT]);
                InputAlias::Direct
            },
            |p| Some((p as usize, false)),
        );
        assert!(!plan.batch);
        assert_eq!(&plan.transitions[..plan.count], &[(5, 8, 64), (7, 64, 8)]);
        assert_eq!(plan.states[4..6], [ffx::STATE_COMPUTE_READ; 2]);
        let host = plan.bind(named, |p, _| Some(p), Some);
        assert!(host[3].is_none());
        assert_eq!(host[4], host[5]);
        assert_eq!(host[OUTPUT], Some(named[OUTPUT]));
        assert!(missing_required(&host).next().is_none());
    }
}

#[test]
fn failed_copy_blocks_dispatch_only_for_required_inputs() {
    let named = [1, 2, 3, 4, 5, 6, 7].map(|n| n as This);
    for slot in 0..OUTPUT {
        let plan = UpscalePlan::new(
            named,
            [ffx::STATE_UNORDERED_ACCESS; 7],
            |p| {
                if p == named[slot] {
                    InputAlias::Failed
                } else {
                    InputAlias::Direct
                }
            },
            |p| Some((p as usize, false)),
        );
        let host = plan.bind(named, |p, _| Some(p), Some);
        assert!(host[slot].is_none());
        assert_eq!(missing_required(&host).next(), (slot < 3).then_some(slot));
        assert!(
            plan.transitions[..plan.count]
                .iter()
                .all(|t| t.0 != named[slot] as usize)
        );
    }
}

/// `ffxDispatch` on an FSR context: the title's description recorded by the
/// runtime into the title's host list where the dispatch stands, with the
/// host list and host resources in place of the title's (each described as
/// the host texture is, the runtime's views being made of it), and the
/// layer's sharpening ([`crate::sharpen`]; the title asks none).
pub(crate) fn dispatch(ctx: &Context, ctx_flags: u32, desc: *const u8, title_list: This) -> u32 {
    let _zone = jaxe_tracy::zone!("upscaler: FSR dispatch");
    // SAFETY: the title's description of this type.
    let title = unsafe { desc.cast::<DispatchUpscale>().read_unaligned() };
    let Some(api) = ffx::api() else {
        return ffx::ERROR;
    };
    let Some(runtime) = ctx.runtime.clone() else {
        SKIPPED.fetch_add(1, Relaxed);
        return ffx::ERROR;
    };
    let mut code = ffx::ERROR;
    let mut ran = false;
    let anr = crate::anr::requested() != 0;
    crate::list::with_upscaler(title_list, anr && crate::anr::available(), |list, parts, state| {
        ran = true;
        let finish = parts.map_or(list, |(_, after)| after);
        let named = title.resources.map(|r| r.resource as This);
        let plan = UpscalePlan::new(
            named,
            title.resources.map(|r| r.state),
            |resource| crate::dlss::prepare_input(list, resource),
            |resource| {
                crate::resource::host_side(resource).map(|(copy, twin)| {
                    (copy.texture.as_raw() as usize, twin.is_some() || copy.pooled())
                })
            },
        );
        plan.record(list, false);
        let host = plan.bind(
            named,
            |resource, copied| crate::dlss::prepared_input_resource(list, resource, copied),
            |resource| crate::dlss::output_resource(list, resource),
        );
        let mut d = title;
        let mut result = None;
        if missing_required(&host).next().is_none() {
            d.header.next = std::ptr::null_mut();
            d.command_list = finish.list.as_raw();
            // The upscaler and frame generation need the same history boundary.
            if runtime.reset_next.swap(false, Relaxed) | crate::frame_work::take_ray_reset() {
                d.reset = 1;
            }
            if crate::dlssfg::travel::update(d.frame_ms, d.reset != 0) {
                d.reset = 1;
            }
            for (i, resource) in d.resources.iter_mut().enumerate() {
                let stated = plan.states[i];
                *resource = match host[i] {
                    Some(h) => ffx::resource(h, stated),
                    None => ffx::Resource::NONE,
                };
            }
            let sharpness = crate::sharpen::strength();
            d.sharpen = u8::from(sharpness > 0.0);
            d.sharpness = sharpness;
            crate::frame_lab::fsr(d.render[0], d.upscale[0]);
            crate::lighting_probe::fsr(list, &host, d.pre_exposure, d.reset != 0, d.render, d.vectors_scale);
            d.pre_exposure = ffx::pre_exposure(d.pre_exposure, "FSR");
            if let Some(frame) = crate::lighting::trace_frame() {
                tracing::info!(frame, render = ?d.render, output = ?d.upscale, raw = title.pre_exposure,
                    multiplier = d.pre_exposure, auto = runtime.identity.flags & ffx::AUTO_EXPOSURE != 0,
                    texture = host[3].is_some(), reset = d.reset, sharpness,
                    aliases = ?plan.aliases, reactive = host[4].is_some(),
                    transparency = host[5].is_some(), formats = ?d.resources.map(|r| r.description.format),
                    "optics FSR");
            }
            let mode = if anr { None } else { crate::nr::mode() };
            let reset = d.reset != 0;
            let neural = |mode: crate::nr::Mode| {
                let named_at = |i: usize| crate::nr::Named {
                    resource: named[i],
                    state: legacy_state(plan.states[i]),
                };
                let i = if mode.before { 0 } else { OUTPUT };
                crate::nr::Pass {
                    color: host[i]?,
                    depth: host[1]?,
                    vectors: host[2]?,
                    exposure: host[3].map(|texture| (texture, named_at(3))),
                    picture: named_at(i),
                    render: d.render,
                    upscale: d.upscale,
                    vectors_scale: d.vectors_scale,
                    pre_exposure: d.pre_exposure,
                    reset,
                    flags: ctx_flags,
                }
                .record(list, mode)
            };
            let prepared = mode.filter(|m| m.before).and_then(neural);
            if let Some(copy) = &prepared {
                d.resources[0] = ffx::resource(copy.texture(), ffx::STATE_COMPUTE_READ);
            }
            let mut context = runtime.context.lock().unwrap_or_else(|e| e.into_inner());
            list.note_gpu_work();
            let (native, switched) = if anr {
                runtime.anr.lock().unwrap_or_else(|e| e.into_inner()).record(list, parts, crate::anr::Frame {
                    textures: host, states: plan.states.map(legacy_state),
                    render: d.render, output: d.upscale, flags: ctx_flags,
                    planes: d.planes, fov: d.fov, jitter: d.jitter, scale: d.vectors_scale,
                    pre_exposure: d.pre_exposure, reset: d.reset != 0,
                })
            } else {
                (false, false)
            };
            d.reset |= u8::from(switched);
            let list = finish;
            if parts.is_some() {
                list.note_gpu_work();
            }
            result = Some(if native {
                ffx::OK
            } else {
                // SAFETY: the runtime's context, open list and prepared resources.
                unsafe { api.call(|exports| (exports.dispatch)(&mut *context, &d.header)) }
            });
            drop(context);
            if let Some(copy) = prepared {
                copy.finish(list);
            }
            if result == Some(ffx::OK) && let Some(output) = host[OUTPUT] {
                if let Some(mode) = mode.filter(|m| !m.before) {
                    neural(mode);
                }
                if native && sharpness > 0.0 {
                    crate::sharpen::record(list, state, output.as_raw(), ctx_flags & 1 != 0);
                }
                if !native && let Some(pass) = &runtime.highlights {
                    pass.record(list, output, d.upscale);
                }
                if crate::headlights::enabled() && !native
                    && ctx_flags & (MV_JITTERED | DISPLAY_RESOLUTION_MV) == 0
                    && d.vectors_scale == [1.0, 1.0]
                    && matches!(plan.states[2], ffx::STATE_COMPUTE_READ | ffx::STATE_PIXEL_COMPUTE_READ)
                    && let Some(motion) = host[2]
                {
                    crate::headlights::remember(list, output, motion, d.render, d.upscale, d.reset != 0, runtime.fsr4);
                }
                crate::lighting_probe::output(list, output, d.upscale);
            }
        } else {
            SKIPPED.fetch_add(1, Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    missing = ?missing_required(&host).collect::<Vec<_>>(),
                    "FSR: a dispatch recorded nothing; a resource the title named (by its place: colour 0, depth 1, \
                     motion vectors 2, output 6) has no usable host copy, and the output keeps what it had (said once; counted)"
                );
            }
        }
        let list = finish;
        plan.record(list, true);
        let Some(result) = result else { return };
        // The runtime left the list in a state of its own.
        if parts.is_none() {
            state.after_foreign(list);
        }
        // The list's run needs the context: destroyed only after it.
        list.hold(Box::new(runtime.clone()));
        if result != ffx::OK {
            once_failed("dispatching", result);
            return;
        }
        EVALUATED.fetch_add(1, Relaxed);
        code = ffx::OK;
        // The frame's depth, motion vectors and camera, for the frame
        // generated at its present.
        crate::dlssfg::dispatched(
            list,
            title_list,
            &crate::dlssfg::Dispatched {
                depth: named[1],
                vectors: named[2],
                render: title.render,
                upscale: title.upscale,
                vectors_scale: title.vectors_scale,
                jitter: title.jitter,
                reset: d.reset != 0,
                planes: title.planes,
                fov: title.fov,
                depth_inverted: ctx_flags & DEPTH_INVERTED != 0,
                vectors_jittered: ctx_flags & MV_JITTERED != 0,
                vectors_at_output: ctx_flags & DISPLAY_RESOLUTION_MV != 0,
            },
        );
    });
    if !ran {
        SKIPPED.fetch_add(1, Relaxed);
    }
    if code != ffx::OK {
        // Motion vectors on the next frame refer to a frame FSR missed.
        runtime.reset_next.store(true, Relaxed);
    }
    code
}

/// The FSR part of the upscaler's report line (diagnostics builds).
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) -> String {
    let per = |v: &AtomicU64| v.swap(0, Relaxed) as f64 / frames;
    format!(
        "FSR {:.2} dispatched, {:.2} failed, {:.2} with nothing recorded (no host list, resource or context); since \
         the start {} contexts made, {} destroyed, {} refused",
        per(&EVALUATED),
        per(&FAILED),
        per(&SKIPPED),
        CREATED.load(Relaxed),
        DESTROYED.load(Relaxed),
        REFUSED.load(Relaxed),
    )
}
