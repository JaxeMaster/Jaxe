//! Compiled host pipelines kept on disk, one cached blob each.
//!
//! Each host pipeline's own cache, `GetCachedBlob`, is kept in a file of
//! its own, named by a hash of all that its host description holds
//! ([`name`]: kind, root signature, the translated shaders' code, which
//! changes when a translation does, and the graphics state), and handed
//! back at creation as `D3D12_CACHED_PIPELINE_STATE`. A pipeline is
//! written once, when it is made, and nothing written is written again.
//!
//! The host's pipeline library, which this replaced, is written whole at
//! every save: 5.35 GB with the pipelines of earlier translations in it,
//! over 79 s under Proton, and a run that ended before a save did lost all
//! it had compiled (two runs compiled the same 2,500 one after
//! the other).
//!
//! - An entry is `blobs/<first two hex digits>/<the rest>` beside the
//!   library's file: a header of ours (a tag, the blob's length and a hash
//!   of it), then the host's blob. A file that is short, of another tag or
//!   whose hash does not match is counted as damaged and taken as absent.
//! - Entries are written once, by one writer thread below normal priority
//!   fed by a channel, to a temporary name and renamed when complete: a
//!   file under an entry's name is always whole. The one lock shared with
//!   creation is the map of blobs still queued, held for a lookup, an
//!   insert or a removal and never over a disk call. What the queue holds
//!   when the process is killed is lost and compiled again by the next run.
//! - The host refuses a blob of another adapter, driver or vkd3d-proton
//!   build (`D3D12_ERROR_ADAPTER_NOT_FOUND`, `D3D12_ERROR_DRIVER_VERSION_MISMATCH`,
//!   also for a blob it finds damaged) or of another description
//!   (`E_INVALIDARG`): vkd3d-proton's `d3d12_cached_pipeline_state_validate`.
//!   The pipeline is then created without it, the code counted, and the
//!   entry replaced.
//!   Under vkd3d-proton each such host has a folder of its own
//!   ([`vkd3d_host`]), so only a blob it finds damaged is refused there.
//! - Under vkd3d-proton a pipeline made without a library has a
//!   `VkPipelineCache` of its own, and its blob holds that cache's data and
//!   the pipeline's SPIR-V, while vkd3d-proton keeps no cache of its own
//!   ([`prepare_host`]); with its own cache a blob holds no driver data.
//! - The list of the title's creations (`created`) is appended to by the
//!   writer (at most every 20 s, from the sweep), and at the end.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;

/// The cache's folder for pipelines: the entries in `blobs/` under it, the
/// lists of the title's creations (`super::created`) beside them.
static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Keeps compiled pipelines and the lists of the title's creations in
/// `dir` from now on.
pub fn use_pipeline_cache(dir: PathBuf) {
    let _ = DIR.set(dir);
}

/// The folder they are kept in, if any.
pub(crate) fn dir() -> Option<&'static PathBuf> {
    DIR.get()
}

/// The entries' folder: one of its own with the GPU capture library in
/// the process, which the host takes no other run's pipelines with
/// (`crate::pix`), and under vkd3d-proton one for each host the blobs are
/// made for ([`vkd3d_host`]).
fn entries() -> Option<PathBuf> {
    static ENTRIES: OnceLock<PathBuf> = OnceLock::new();
    let dir = DIR.get()?;
    if jaxe_shader::emit::legacy_gpu() {
        let mode = jaxe_shader::emit::compatibility();
        let barriers = if crate::barriers::legacy::enabled() { "legacy" } else { "enhanced" };
        return Some(dir.join(format!("blobs-compat-v1-{mode}-{barriers}")));
    }
    if jaxe_shader::emit::rdna1() {
        return Some(dir.join(format!("blobs-rdna1-v1-{}", jaxe_shader::emit::compatibility())));
    }
    if crate::barriers::legacy::enabled() {
        return Some(dir.join("blobs-polaris-v1"));
    }
    Some(
        ENTRIES
            .get_or_init(|| {
                if crate::pix::capturing() {
                    dir.join("blobs-pix")
                } else if let Some(host) = vkd3d_host() {
                    dir.join(format!("blobs-{host}"))
                } else {
                    dir.join("blobs")
                }
            })
            .clone(),
    )
}

/// Under vkd3d-proton, what it takes a cached blob by, as 16 hex digits:
/// a hash of the blob header's version, vendor and device, its build, its
/// shader interface key and the driver's cache UUID
/// (`struct vkd3d_pipeline_blob`, `d3d12_cached_pipeline_state_validate`:
/// a blob that differs in one of them is refused), read from the blob of
/// a pipeline of our own (`crate::indirect::own_pipeline`). `None` on
/// Windows, where a blob's layout is the driver's own, and if that
/// pipeline or its blob is not to be had.
///
/// The entries of each such host are in a folder of their own, so a run
/// of one neither is refused the other's nor writes its own over them:
/// the interface key differs by `VKD3D_CONFIG` (`fault`,
/// `descriptor_qa_checks`) and by the extensions left to vkd3d-proton
/// (`VKD3D_DISABLE_EXTENSIONS`), the UUID by driver version. In one folder,
/// 818 compute pipelines of one run were refused the blobs an earlier run
/// of another interface key had written under their names, and compiled
/// for 5 s each at the load.
fn vkd3d_host() -> Option<&'static str> {
    static HOST: OnceLock<Option<String>> = OnceLock::new();
    HOST.get_or_init(|| {
        if !jaxe_shader::emit::on_vkd3d() {
            return None;
        }
        let Some(pso) = crate::indirect::own_pipeline() else {
            tracing::warn!("pipeline blobs: no pipeline of ours to read the host from, the entries are in `blobs`");
            return None;
        };
        let header = export_blob(pso).ok().and_then(|blob| {
            let bytes = blob_bytes(&blob)?;
            // Version, vendor, device (12 bytes), a checksum of the
            // contents (4), then build, interface key and UUID (32).
            (bytes.len() >= 48).then(|| [&bytes[..12], &bytes[16..48]].concat())
        });
        let Some(header) = header else {
            tracing::warn!("pipeline blobs: no cached blob of our own pipeline to read the host from, the entries are in `blobs`");
            return None;
        };
        // FNV-1a, 64 bits.
        let hash = header.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
        let word = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().unwrap_or_default());
        let host = format!("{hash:016x}");
        tracing::info!(
            folder = %format!("blobs-{host}"),
            build = %format!("{:x}", word(12)),
            interface_key = %format!("{:x}", word(20)),
            cache_uuid = %header[28..44].iter().map(|b| format!("{b:02x}")).collect::<String>(),
            "pipeline blobs: this host's entries (vkd3d-proton's build, its shader interface key and the driver's cache UUID)"
        );
        Some(host)
    })
    .as_deref()
}

/// Appends the title's creations the list on disk lacks
/// (`super::created::save`), and says so.
pub(crate) fn save_created() {
    super::wait_rank::save();
    super::opening::save_slow();
    match super::created::save() {
        Some(Ok((new, listed))) if new > 0 => {
            tracing::debug!(new, listed, "pipeline creations: listed for the next start")
        }
        Some(Err(e)) => {
            tracing::warn!(error = %e, "pipeline creations: the list for the next start is not saved")
        }
        _ => {}
    }
    super::warm::save_recent();
}

/// The option of vkd3d-proton's `VKD3D_CONFIG` that has it keep compiled
/// pipelines in the application's library.
const APP_CACHE: &str = "pipeline_library_app_cache";

/// Called before the host device is made: under Wine (vkd3d-proton), with
/// pipelines kept on disk, asks vkd3d-proton to keep no cache of its own,
/// so that a pipeline's cached blob holds what it is made from.
///
/// vkd3d-proton keeps a shader cache of its own (`vkd3d-proton.cache` in
/// the working folder) and then gives the application a library of names
/// only: it enforces `global_pipeline_cache` (`device_workarounds.c`,
/// "shader_cache is used, global_pipeline_cache is enforced"), with which
/// `CreatePipelineLibrary` stores neither the SPIR-V nor the driver's
/// compiled pipeline (`d3d12_device_CreatePipelineLibrary`). Its own cache
/// on an NVIDIA card holds shader module identifiers only (2,407 entries of
/// 200 bytes in one), which answer only while the driver's cache
/// still has the pipeline; else the DXIL is converted and compiled again.
/// Measured offline under Proton on the RTX 5090 with the driver's cache
/// off, 11 compute pipelines, made by one process and loaded by the next:
/// as before, a library of 1,816 bytes and every load as slow as a compile
/// (1.7-2.6 s for the 300 KB programs); with this option, 4.2 MB and each
/// load 1-23 ms. A pipeline made without a library then has a
/// `VkPipelineCache` of its own, and its cached blob holds that cache's
/// data and the pipeline's SPIR-V (`vkd3d_serialize_pipeline_state`).
/// vkd3d-proton reads `VKD3D_CONFIG` once, when the first
/// device is made, from this process's environment.
pub(crate) fn prepare_host() {
    if DIR.get().is_none() || !jaxe_shader::emit::on_vkd3d() {
        return;
    }
    let config = std::env::var("VKD3D_CONFIG").unwrap_or_default();
    if config.split([',', ';']).any(|o| o.trim() == APP_CACHE) {
        return;
    }
    let config = if config.trim().is_empty() {
        APP_CACHE.to_owned()
    } else {
        format!("{config},{APP_CACHE}")
    };
    // SAFETY: on Windows the standard library sets the variable under its
    // own lock with SetEnvironmentVariableW, which is safe to call while
    // other threads run; nothing holds a pointer into the environment.
    unsafe { std::env::set_var("VKD3D_CONFIG", &config) };
    tracing::info!(
        config,
        "vkd3d-proton: keeps compiled pipelines in their cached blobs, not in a cache of its own"
    );
}

/// Host pipelines made, and created from their blobs, since the start.
pub(crate) static MADE: AtomicU64 = AtomicU64::new(0);
pub(crate) static LOADED: AtomicU64 = AtomicU64::new(0);

/// The pipeline creations running now: thread, what (load, make), the
/// pipeline, and since when (`crate::host::now_us`).
static CALLS: Mutex<Vec<(u32, &'static str, String, u64)>> = Mutex::new(Vec::new());

thread_local! {
    /// The pipeline this thread is making (its shaders), for [`CALLS`].
    static LABEL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

#[repr(C)]
#[derive(Default)]
struct SehFault {
    code: u32,
    access_kind: u32,
    address: u64,
    access_address: u64,
}

unsafe extern "C" {
    fn jaxe_seh_call(
        f: unsafe extern "C" fn(*mut std::ffi::c_void),
        ctx: *mut std::ffi::c_void,
        fault: *mut SehFault,
    ) -> i32;
}

/// Whether the host's `Create*PipelineState` runs under an SEH guard
/// (`JAXE_COMPILER_GUARD`: on or off; on AMD cards by default): a fault of the
/// driver's shader compiler while a pipeline is made (seen as amdxc64 access
/// violations) skips that pipeline, logged, instead of ending the game.
fn compiler_guard() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        match std::env::var("JAXE_COMPILER_GUARD")
            .ok()
            .as_deref()
            .map(str::trim)
        {
            Some("1" | "on" | "true") => true,
            Some("0" | "off" | "false") => false,
            _ => crate::host::host().is_some_and(|h| h.is_amd()),
        }
    })
}

/// The module and offset of `address` (`amdxc64.dll+0x861b9f`).
fn module_offset(address: usize) -> String {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleFileNameW, GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    // SAFETY: a query of the module holding `address`; no reference taken.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        )
    };
    if found == 0 {
        return format!("{address:#x}");
    }
    let mut path = [0u16; 260];
    // SAFETY: a loaded module and the buffer's length.
    let len = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) };
    let path = String::from_utf16_lossy(&path[..len as usize]);
    format!(
        "{}+{:#x}",
        path.rsplit('\\').next().unwrap_or(&path),
        address.saturating_sub(module as usize)
    )
}

/// Return None for a native fault so a cached load cannot trigger an
/// immediate retry through the same driver. Ordinary cache misses can retry.
fn guarded<T, F>(mode: &str, create: F) -> Option<windows::core::Result<T>>
where
    F: FnOnce() -> windows::core::Result<T>,
{
    if !compiler_guard() {
        return Some(create());
    }
    struct Ctx<T, F> {
        func: Option<F>,
        result: Option<windows::core::Result<T>>,
    }
    unsafe extern "C" fn trampoline<T, F: FnOnce() -> windows::core::Result<T>>(
        raw: *mut std::ffi::c_void,
    ) {
        // SAFETY: the matching context lives on the caller's stack.
        let ctx = unsafe { &mut *raw.cast::<Ctx<T, F>>() };
        if let Some(func) = ctx.func.take() {
            ctx.result = Some(func());
        }
    }
    let mut ctx: Ctx<T, F> = Ctx {
        func: Some(create),
        result: None,
    };
    let mut fault = SehFault::default();
    // SAFETY: the trampoline runs inside the guard's frame, with `ctx` alive.
    let ok = unsafe { jaxe_seh_call(trampoline::<T, F>, (&raw mut ctx).cast(), &raw mut fault) };
    if ok != 0 {
        return ctx.result;
    }
    tracing::error!(
        mode,
        shaders = %label_now(),
        exception = %format_args!("{:#010x}", fault.code),
        at = %module_offset(fault.address as usize),
        access = %format_args!("{:#x}", fault.access_address),
        "host pipeline: the driver's shader compiler faulted during this operation (JAXE_COMPILER_GUARD)"
    );
    None
}

// Export can re-enter the driver compiler after a successful creation.
// A failed export is a cache miss. The working pipeline remains usable.
fn export_blob(
    pso: &ID3D12PipelineState,
) -> windows::core::Result<windows::Win32::Graphics::Direct3D::ID3DBlob> {
    // SAFETY: this live pipeline stays borrowed across the synchronous call.
    guarded("cache export", || unsafe { pso.GetCachedBlob() })
        .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_ABORT))?
}

fn valid_blob_range(ptr: *const u8, len: usize) -> bool {
    !ptr.is_null() && len != 0 && len <= isize::MAX as usize && (ptr as usize).checked_add(len).is_some()
}

fn blob_bytes(blob: &windows::Win32::Graphics::Direct3D::ID3DBlob) -> Option<&[u8]> {
    // SAFETY: both queries use the same live driver blob.
    let len = unsafe { blob.GetBufferSize() };
    let ptr = unsafe { blob.GetBufferPointer() }.cast::<u8>();
    // SAFETY: ID3DBlob owns these bytes for the lifetime of the borrow.
    valid_blob_range(ptr, len).then(|| unsafe { std::slice::from_raw_parts(ptr, len) })
}

#[test]
fn empty_or_invalid_exports_never_form_a_byte_slice() {
    let bytes = [1u8, 2, 3];
    assert!(valid_blob_range(bytes.as_ptr(), bytes.len()));
    assert!(!valid_blob_range(bytes.as_ptr(), 0));
    assert!(!valid_blob_range(std::ptr::null(), 8));
    assert!(!valid_blob_range(bytes.as_ptr(), usize::MAX));
    assert!(!valid_blob_range(std::ptr::without_provenance(usize::MAX), 2));
}

/// Inspection variants share the compiler budget and fault handling, but
/// never store a cache entry or invalidate a working primary pipeline.
pub(super) fn inspection(
    create: impl FnOnce() -> windows::core::Result<ID3D12PipelineState>,
) -> Option<ID3D12PipelineState> {
    let _permit = super::compile::driver();
    guarded("wireframe", create)?.ok()
}

// A driver exception is different from a rejected cache entry. Retrying
// the same pipeline immediately after a fault defeats the guard.
pub(super) static COMPILER_FAILURES: AtomicU64 = AtomicU64::new(0);

fn compiler_fault() -> windows::core::Error {
    COMPILER_FAILURES.fetch_add(1, Relaxed);
    windows::core::Error::from(windows::Win32::Foundation::E_ABORT)
}

pub(super) fn fatal_error(code: windows::core::HRESULT) -> bool {
    use windows::Win32::Foundation::{E_ABORT, E_OUTOFMEMORY};
    device_failure(code) || matches!(code, E_ABORT | E_OUTOFMEMORY)
}

#[test]
fn normal_cache_rejection_can_retry_but_device_loss_cannot() {
    use windows::Win32::{Foundation::*, Graphics::Dxgi::*};
    assert!(!fatal_error(E_INVALIDARG));
    assert!(fatal_error(E_ABORT));
    assert!(fatal_error(E_OUTOFMEMORY));
    assert!(fatal_error(DXGI_ERROR_DEVICE_REMOVED));
    assert!(fatal_error(DXGI_ERROR_DEVICE_HUNG));
    assert!(fatal_error(DXGI_ERROR_DEVICE_RESET));
}

fn device_failure(code: windows::core::HRESULT) -> bool {
    use windows::Win32::Graphics::Dxgi::{
        DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    };
    matches!(code, DXGI_ERROR_DEVICE_HUNG | DXGI_ERROR_DEVICE_REMOVED
        | DXGI_ERROR_DEVICE_RESET | DXGI_ERROR_DRIVER_INTERNAL_ERROR)
}

/// Names the pipeline this thread makes next: its shaders.
pub(crate) fn label(text: String) {
    LABEL.with(|l| *l.borrow_mut() = text);
}

/// The pipeline this thread is making ([`label`]).
fn label_now() -> String {
    LABEL.with(|l| l.borrow().clone())
}

/// A creation of this thread, listed in [`CALLS`] until dropped.
struct Call(u32, u64, #[allow(dead_code)] jaxe_tracy::Zone);

fn call(what: &'static str, name: &str) -> Call {
    let (thread, since) = (crate::host::thread_id(), crate::host::now_us());
    let label = LABEL.with(|l| l.borrow().clone());
    let zone = jaxe_tracy::Zone::at(match what {
        "load" => jaxe_tracy::location!("pipeline: load"),
        _ => jaxe_tracy::location!("pipeline: create"),
    });
    zone.text(format_args!("{label}"));
    CALLS.lock().unwrap_or_else(|e| e.into_inner()).push((
        thread,
        what,
        format!("{name} {label}"),
        since,
    ));
    Call(thread, since, zone)
}

impl Drop for Call {
    fn drop(&mut self) {
        CALLS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|c| (c.0, c.3) != (self.0, self.1));
    }
}

/// For the report when the host device is removed: the pipeline creations
/// running at that moment.
pub(crate) fn removal_note() -> String {
    use std::fmt::Write;
    let now = crate::host::now_us();
    let mut text = String::from("pipelines: ");
    let calls = CALLS.lock().unwrap_or_else(|e| e.into_inner());
    if calls.is_empty() {
        text.push_str("no creation running");
    }
    for (i, (thread, what, name, since)) in calls.iter().enumerate() {
        let _ = write!(
            text,
            "{}{what} of {name} running for {:.1} ms on thread {thread}",
            if i == 0 { "" } else { ", " },
            now.saturating_sub(*since) as f64 / 1000.0
        );
    }
    text
}

/// A pipeline's name on disk: the hash of what its host
/// description holds.
pub(crate) fn name(kind: &str, root: &[u8], code: &[&[u8]], state: &str) -> String {
    let mut h = blake3::Hasher::new();
    for part in [kind.as_bytes(), root]
        .into_iter()
        .chain(code.iter().copied())
        .chain([state.as_bytes()])
    {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part);
    }
    h.finalize().to_hex()[..32].to_owned()
}

/// The entry's file for the pipeline named `name` ([`name`], 32 hex
/// digits).
fn path_of(dir: &Path, name: &str) -> PathBuf {
    let split = name.len().min(2);
    dir.join(&name[..split]).join(&name[split..])
}

/// An entry's header: [`TAG`], the blob's length (u64, little-endian) and
/// the first 16 bytes of its blake3 hash; the blob follows.
const TAG: &[u8; 8] = b"VICBLOB1";
pub(super) mod repair;
const HEADER: usize = 8 + 8 + 16;

pub(super) fn header(blob: &[u8]) -> [u8; HEADER] {
    let mut header = [0u8; HEADER];
    header[..8].copy_from_slice(TAG);
    header[8..16].copy_from_slice(&(blob.len() as u64).to_le_bytes());
    header[16..].copy_from_slice(&blake3::hash(blob).as_bytes()[..16]);
    header
}

thread_local! {
    /// This thread makes a pipeline only for its blob ([`unless_on_disk`]),
    /// and whether [`pipeline`] passed one over because it had one.
    static WARMING: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
}

/// `make`'s result and whether it was passed over: with `warming`, a
/// graphics or mesh pipeline [`pipeline`] is asked for on this thread
/// meanwhile is not created if its entry is on disk or queued for the
/// writer ([`on_disk`]); `make` then sees the creation fail, and says
/// nothing of it ([`passed_over`]). For a pipeline made at the menu for
/// its blob alone (`super::make`): at a start after the first, every one.
pub(crate) fn unless_on_disk<T>(warming: bool, make: impl FnOnce() -> T) -> (T, bool) {
    WARMING.set((warming, false));
    let made = make();
    let (_, passed) = WARMING.replace((false, false));
    (made, passed)
}

/// Whether [`pipeline`] passed over the creation it was last asked for on
/// this thread ([`unless_on_disk`]): not a failure, and not to be tried
/// another way.
pub(crate) fn passed_over() -> bool {
    WARMING.get().1
}

/// Whether the entry named `name` is queued for the writer or on disk at
/// its full header's length (a damaged one is found when it is read).
fn on_disk(name: &str) -> bool {
    if QUEUED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|q| q.contains_key(name))
    {
        return true;
    }
    entries().is_some_and(|dir| {
        std::fs::metadata(path_of(&dir, name)).is_ok_and(|m| m.len() > HEADER as u64)
    })
}

/// What [`read`] found for a pipeline.
enum Found {
    /// The host's blob.
    Blob(Arc<[u8]>),
    /// No entry.
    Absent,
    /// An entry that is short, of another tag or whose hash does not match.
    Damaged,
}

/// The entry named `name`: still in the writer's queue, or on disk.
fn read(name: &str) -> Found {
    if let Some(blob) = QUEUED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|q| q.get(name))
    {
        return Found::Blob(blob.clone());
    }
    let Some(dir) = entries() else {
        return Found::Absent;
    };
    let _zone = jaxe_tracy::zone!("pipeline blob: read");
    let began = Instant::now();
    let bytes = std::fs::read(path_of(&dir, name));
    let found = match bytes {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Found::Absent,
        Err(_) => Found::Damaged,
        Ok(bytes) => {
            let whole = bytes.len() >= HEADER
                && &bytes[..8] == TAG
                && u64::from_le_bytes(bytes[8..16].try_into().unwrap_or_default())
                    == (bytes.len() - HEADER) as u64
                && bytes[16..HEADER] == blake3::hash(&bytes[HEADER..]).as_bytes()[..16];
            if whole {
                Found::Blob(Arc::from(&bytes[HEADER..]))
            } else {
                Found::Damaged
            }
        }
    };
    COUNTS.read.add(began.elapsed());
    found
}

/// A time measured many times: how many, the total and the longest, in
/// microseconds.
struct Timed([AtomicU64; 3]);

impl Timed {
    const fn new() -> Timed {
        Timed([const { AtomicU64::new(0) }; 3])
    }

    fn add(&self, took: Duration) {
        let us = took.as_micros() as u64;
        self.0[0].fetch_add(1, Relaxed);
        self.0[1].fetch_add(us, Relaxed);
        self.0[2].fetch_max(us, Relaxed);
    }

    fn n(&self) -> u64 {
        self.0[0].load(Relaxed)
    }

    /// "<n> in <total> ms, longest <longest> ms".
    fn text(&self) -> String {
        let ms = |i: usize| self.0[i].load(Relaxed) as f64 / 1e3;
        format!("{} in {:.1} ms, longest {:.1} ms", self.n(), ms(1), ms(2))
    }
}

/// The kinds of pipeline [`pipeline`] is given.
const KINDS: [&str; 3] = ["compute", "graphics", "mesh"];

/// A blob does not necessarily contain the driver's compiled program: after a
/// driver-cache reset, loading it can take as long as compiling the pipeline.
static DRIVER_CACHE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static DRIVER_SAMPLES: Mutex<(usize, Duration)> = Mutex::new((0, Duration::ZERO));
const DRIVER_SAMPLES_JUDGED: usize = 256;
const DRIVER_COLD_FROM: Duration = Duration::from_millis(20);

pub(crate) fn driver_cache_maybe_cold() -> bool {
    DRIVER_CACHE.load(Relaxed) != 1
}

fn driver_cold_for(mean: Duration) -> bool {
    mean >= DRIVER_COLD_FROM
}

fn note_driver_load(kind: &str, driver: Duration) {
    if kind != "compute" || DRIVER_CACHE.load(Relaxed) != 0 {
        return;
    }
    let mut samples = DRIVER_SAMPLES.lock().unwrap_or_else(|e| e.into_inner());
    if DRIVER_CACHE.load(Relaxed) != 0 {
        return;
    }
    samples.0 += 1;
    samples.1 += driver;
    if samples.0 < DRIVER_SAMPLES_JUDGED {
        return;
    }
    let mean = samples.1 / samples.0 as u32;
    let cold = driver_cold_for(mean);
    DRIVER_CACHE.store(if cold { 2 } else { 1 }, Relaxed);
    tracing::info!(
        mean_ms = format_args!("{:.1}", mean.as_secs_f64() * 1e3),
        samples = samples.0,
        cold,
        "pipeline blobs: the driver's own pipeline cache judged from the first compute pipelines created from their blobs"
    );
}

struct Counts {
    /// Pipelines whose entry was not on disk, was damaged, or was refused
    /// by the host (and created without it).
    absent: AtomicU64,
    damaged: AtomicU64,
    /// Entries written, and their bytes (header included); writes that
    /// failed; `GetCachedBlob` calls that failed.
    written: AtomicU64,
    written_bytes: AtomicU64,
    write_failed: AtomicU64,
    blob_failed: AtomicU64,
    /// Entries in the writer's queue now, and the most at once.
    queue: AtomicU64,
    queue_peak: AtomicU64,
    write: Timed,
    get_blob: Timed,
    read: Timed,
    /// Creation by kind ([`KINDS`]): with a blob (accepted), and without.
    with_blob: [Timed; 3],
    without: [Timed; 3],
    /// The bytes of the blobs pipelines were created with, by kind: what a
    /// pipeline kept alive holds on the host's side is about its blob.
    blob_bytes: [AtomicU64; 3],
}

static COUNTS: Counts = Counts {
    absent: AtomicU64::new(0),
    damaged: AtomicU64::new(0),
    written: AtomicU64::new(0),
    written_bytes: AtomicU64::new(0),
    write_failed: AtomicU64::new(0),
    blob_failed: AtomicU64::new(0),
    queue: AtomicU64::new(0),
    queue_peak: AtomicU64::new(0),
    write: Timed::new(),
    get_blob: Timed::new(),
    read: Timed::new(),
    with_blob: [const { Timed::new() }; 3],
    without: [const { Timed::new() }; 3],
    blob_bytes: [const { AtomicU64::new(0) }; 3],
};

/// Blobs the host refused at creation, by result code.
static REFUSED: Mutex<BTreeMap<i32, u64>> = Mutex::new(BTreeMap::new());

/// Pipelines not created because their entry was there ([`unless_on_disk`]).
pub(crate) static PASSED_OVER: AtomicU64 = AtomicU64::new(0);

/// Blobs handed to the writer and not on disk yet, by name: a second
/// pipeline of the same name meanwhile is given this one.
static QUEUED: Mutex<Option<HashMap<String, Arc<[u8]>>>> = Mutex::new(None);

/// The pipeline named `name`, of `kind`: by `create` with its cached blob
/// if there is one, else (or if the host refuses it) by `create(None)`,
/// its blob then queued for the writer. Returned at once in every case.
pub(crate) fn pipeline(
    name: &str,
    kind: &str,
    create: impl Fn(Option<&[u8]>) -> windows::core::Result<ID3D12PipelineState>,
) -> windows::core::Result<ID3D12PipelineState> {
    // (`super::make` warms a compute pipeline only when the lazy preload left it out.)
    if WARMING.get().0 && on_disk(name) {
        WARMING.set((true, true));
        PASSED_OVER.fetch_add(1, Relaxed);
        return Err(windows::core::Error::from(
            windows::Win32::Foundation::E_ABORT,
        ));
    }
    let kind_name = kind;
    let kind = KINDS
        .iter()
        .position(|&k| k == kind)
        .unwrap_or(KINDS.len() - 1);
    let began = Instant::now();
    let (found, replace) = match read(name) {
        Found::Blob(blob) => {
            let permit = super::compile::driver();
            let created = Instant::now();
            let made = {
                let _call = call("load", name);
                guarded("load", || create(Some(&blob))).ok_or_else(compiler_fault)?
            };
            drop(permit);
            match made {
                Ok(pso) => {
                    let driver = created.elapsed();
                    COUNTS.with_blob[kind].add(driver);
                    note_driver_load(kind_name, driver);
                    COUNTS.blob_bytes[kind].fetch_add(blob.len() as u64, Relaxed);
                    LOADED.fetch_add(1, Relaxed);
                    crate::host::trail(|| {
                        format!(
                            "pipeline blobs: created {} from its blob in {:.1} ms",
                            label_now(),
                            began.elapsed().as_secs_f64() * 1e3
                        )
                    });
                    return Ok(pso);
                }
                Err(e) if fatal_error(e.code()) => {
                    COMPILER_FAILURES.fetch_add(1, Relaxed);
                    return Err(e);
                }
                Err(e) => {
                    let first = {
                        let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
                        let first = refused.is_empty();
                        *refused.entry(e.code().0).or_default() += 1;
                        first
                    };
                    if first {
                        tracing::debug!(
                            error = %e,
                            "pipeline blobs: the host refused a cached blob (another driver, adapter or vkd3d-proton \
                             build, or a damaged blob), the pipeline is made without it and its entry replaced; the \
                             counts line has them by code"
                        );
                    }
                    (format!("its blob refused: {e}"), true)
                }
            }
        }
        Found::Absent => {
            COUNTS.absent.fetch_add(1, Relaxed);
            ("no blob".to_owned(), false)
        }
        Found::Damaged => {
            COUNTS.damaged.fetch_add(1, Relaxed);
            ("its blob damaged".to_owned(), true)
        }
    };
    let permit = super::compile::driver();
    let created = Instant::now();
    let pso = {
        let _call = call("make", name);
        guarded("make", || create(None)).ok_or_else(compiler_fault)?.inspect_err(|e| {
            if fatal_error(e.code()) {
                COMPILER_FAILURES.fetch_add(1, Relaxed);
            }
        })?
    };
    drop(permit);
    COUNTS.without[kind].add(created.elapsed());
    MADE.fetch_add(1, Relaxed);
    crate::host::trail(|| {
        format!(
            "pipeline blobs: made {} in {:.1} ms ({found})",
            label_now(),
            began.elapsed().as_secs_f64() * 1e3
        )
    });
    if DIR.get().is_none() {
        return Ok(pso);
    }
    // Creation released its permit above. Some drivers still do compiler
    // work during cache export. Keep the optional serial path exclusive
    // through copying the blob, then release before queueing disk I/O.
    let export = super::compile::serial_amd().then(super::compile::driver);
    let asked = Instant::now();
    let getting = jaxe_tracy::zone!("pipeline blob: get from the host");
    let blob = export_blob(&pso).and_then(|blob| {
        blob_bytes(&blob)
            .map(Arc::<[u8]>::from)
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
    });
    drop(getting);
    drop(export);
    COUNTS.get_blob.add(asked.elapsed());
    match blob {
        Ok(blob) if !blob.is_empty() => queue(name, blob, replace),
        Ok(_) => {
            COUNTS.blob_failed.fetch_add(1, Relaxed);
        }
        Err(e) => {
            if COUNTS.blob_failed.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(error = %e, "pipeline blobs: the host gave none for a pipeline, it is compiled again by the next run");
            }
        }
    }
    Ok(pso)
}

static TRIM_PENDING: AtomicBool = AtomicBool::new(false);

/// What the writer is given.
enum Job {
    /// An entry: written unless one is there already, or over it
    /// (`replace`: the one there was refused or damaged).
    Entry {
        name: String,
        blob: Arc<[u8]>,
        replace: bool,
    },
    /// The list of the title's creations, and the counts' line after it.
    Created,
    /// Only the small priority lists, without rebuilding the creation cache.
    Waits,
    /// Release empty spare D3D12 buffer heaps that exceeded their idle timeout.
    TrimIdleHeaps,
}

static WAITS_PENDING: AtomicBool = AtomicBool::new(false);

/// A prolonged wait must not pile up jobs behind a busy cache writer.
pub(super) fn save_waits_soon() {
    if dir().is_some()
        && !ENDING.load(Relaxed)
        && !WAITS_PENDING.swap(true, Relaxed)
        && !send(Job::Waits)
    {
        WAITS_PENDING.store(false, Relaxed);
    }
}

/// Hands `blob` to the writer.
fn queue(name: &str, blob: Arc<[u8]>, replace: bool) {
    QUEUED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(name.to_owned(), blob.clone());
    COUNTS
        .queue_peak
        .fetch_max(COUNTS.queue.fetch_add(1, Relaxed) + 1, Relaxed);
    if !send(Job::Entry {
        name: name.to_owned(),
        blob,
        replace,
    }) {
        if !ENDING.load(Relaxed) {
            COUNTS.write_failed.fetch_add(1, Relaxed);
        }
        forget(name);
    }
}

/// The entry named `name` is no longer in the queue.
fn forget(name: &str) {
    if let Some(queued) = QUEUED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        queued.remove(name);
    }
    COUNTS.queue.fetch_sub(1, std::sync::atomic::Ordering::Release);
}

/// Sends `job` to the writer, started on first use; whether it went.
fn send(job: Job) -> bool {
    // Ending: no new entries ([`end`]); their pipelines are made again by the next run.
    if ENDING.load(Relaxed) && matches!(job, Job::Entry { .. }) {
        return false;
    }
    static WRITER: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();
    let writer = WRITER.get_or_init(|| {
        let (sender, jobs) = channel::<Job>();
        let spawned = std::thread::Builder::new().name("jaxe-pipeline-blobs".into()).spawn(move || {
            // At normal priority: at below normal it starved while every core compiled, its queue grew to
            // thousands, and a crash lost them all. A write is cheap next to a compile.
            let mut raised = false;
            for job in jobs {
                // At the end ([`end`]) the writer runs at normal priority: what it still holds is otherwise lost.
                if !raised && ENDING.load(Relaxed) {
                    raised = true;
                    // SAFETY: a plain call on our own thread.
                    unsafe {
                        use windows::Win32::System::Threading::*;
                        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL);
                    }
                }
                match job {
                    Job::Entry { name, blob, replace } => {
                        write(&name, &blob, replace);
                        forget(&name);
                    }
                    Job::Created => {
                        save_created();
                        say("a save of the list");
                    }
                    Job::Waits => {
                        super::wait_rank::save();
                        super::opening::save_slow();
                        WAITS_PENDING.store(false, Relaxed);
                    }
                    Job::TrimIdleHeaps => {
                        if !ENDING.load(Relaxed) {
                            let now = crate::host::now_ms();
                            let available = crate::host::memory_headroom();
                            crate::heaps::release_idle(now, available);
                        }
                        TRIM_PENDING.store(false, Relaxed);
                    }
                }
            }
        });
        match spawned {
            Ok(_) => Some(Mutex::new(sender)),
            Err(e) => {
                tracing::warn!(error = %e, "pipeline blobs: no thread to write them, pipelines are not kept");
                None
            }
        }
    });
    writer.as_ref().is_some_and(|sender| {
        sender
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(job)
            .is_ok()
    })
}

/// Writes the entry named `name` (the writer's thread): to a temporary
/// name beside it, renamed over it when whole.
fn write(name: &str, blob: &[u8], replace: bool) {
    let Some(dir) = entries() else { return };
    let _zone = jaxe_tracy::zone!("pipeline blob: write");
    let path = path_of(&dir, name);
    if !replace && path.is_file() {
        return;
    }
    let began = Instant::now();
    let tmp = path.with_extension("tmp");
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| {
            use std::io::Write;
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(&header(blob))?;
            file.write_all(blob)
        })
        .and_then(|()| std::fs::rename(&tmp, &path));
    COUNTS.write.add(began.elapsed());
    match written {
        Ok(()) => {
            COUNTS.written.fetch_add(1, Relaxed);
            COUNTS
                .written_bytes
                .fetch_add((HEADER + blob.len()) as u64, Relaxed);
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            if COUNTS.write_failed.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(error = %e, path = %path.display(), "pipeline blobs: an entry was not written");
            }
        }
    }
}

/// Called once a second by the host's sweep: at most
/// every 20 s, when the title created pipelines the list lacks or
/// entries were written since the last time, the writer appends to the
/// list and says the counts.
pub(crate) fn save_soon() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    static WRITTEN: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    // Host sweeps once per second; coalesce so at most one trim job is queued.
    if !ENDING.load(Relaxed)
        && crate::heaps::may_have_spare()
        && !TRIM_PENDING.swap(true, Relaxed)
        && !send(Job::TrimIdleHeaps)
    {
        TRIM_PENDING.store(false, Relaxed);
    }
    if now < LAST.load(Relaxed) + 20_000 {
        return;
    }
    let written = COUNTS.written.load(Relaxed);
    if !super::created::waiting()
        && !super::warm::recent_waiting()
        && !super::wait_rank::waiting()
        && !super::opening::slow_waiting()
        && WRITTEN.load(Relaxed) == written
    {
        return;
    }
    LAST.store(now, Relaxed);
    WRITTEN.store(written, Relaxed);
    send(Job::Created);
}

/// Set at the end: the writer goes to normal priority.
static ENDING: AtomicBool = AtomicBool::new(false);

/// Stop waiting for the optional pipeline writer before process teardown.
/// Saves and the list of created pipelines have separate lifetimes.
pub(crate) fn end() {
    drain_writer(false);
}

/// Offline, allow a busy writer to finish. A large rebuild can still have
/// thousands of pending writes when the last pipeline job completes.
pub(super) fn finish_precompile() -> Result<(), String> {
    let left = drain_writer(true);
    let failed = COUNTS.write_failed.load(Relaxed);
    if left != 0 || failed != 0 {
        return Err(format!("pipeline cache incomplete ({left} pending, {failed} failed writes)"));
    }
    Ok(())
}

fn writer_deadlines(offline: bool, windows_radv: bool) -> (Option<Duration>, Duration) {
    if offline {
        (None, Duration::from_secs(60))
    } else if windows_radv {
        (Some(Duration::from_millis(400)), Duration::from_millis(200))
    } else {
        (Some(Duration::from_secs(15)), Duration::from_secs(3))
    }
}

#[test]
fn short_exit_budget_only_applies_to_windows_radv_play() {
    assert_eq!(writer_deadlines(true, true), (None, Duration::from_secs(60)));
    assert_eq!(writer_deadlines(true, false), writer_deadlines(true, true));
    assert_eq!(writer_deadlines(false, false), (Some(Duration::from_secs(15)), Duration::from_secs(3)));
    assert_eq!(writer_deadlines(false, true), (Some(Duration::from_millis(400)), Duration::from_millis(200)));
}

fn drain_writer(offline: bool) -> u64 {
    use std::sync::atomic::Ordering::Acquire;
    ENDING.store(true, Relaxed);
    let began = Instant::now();
    let at_start = COUNTS.queue.load(Acquire);
    let mut left = at_start;
    let mut last_move = began;
    let mut report = began;
    // Snapshot only. Never initialize a device or queue on the way out.
    // Entries are published by rename, so a missing entry can be
    // recompiled on the next launch without exposing a partial blob.
    let radv = !offline && left != 0 && crate::host::exit_fences().is_some();
    let (limit, stall) = writer_deadlines(offline, radv);
    while left > 0 && limit.is_none_or(|limit| began.elapsed() < limit) {
        if offline && Instant::now() >= report {
            println!("precompile: saving pipeline cache ({left} entries remaining)");
            report = Instant::now() + Duration::from_secs(1);
        }
        std::thread::sleep(Duration::from_millis(20));
        let previous = left;
        left = COUNTS.queue.load(Acquire);
        if left < previous {
            last_move = Instant::now();
        } else if last_move.elapsed() > stall {
            break;
        }
    }
    tracing::info!(
        queued_at_the_end = at_start,
        left,
        ms = began.elapsed().as_millis() as u64,
        "pipeline blobs: finished waiting for the writer"
    );
    say("the end");
    left
}

/// The counts' line, said `at` a save of the list, the end, or the
/// diagnostics report.
pub(crate) fn say(at: &str) {
    let refused = {
        let refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
        let n: u64 = refused.values().sum();
        let codes: Vec<String> = refused
            .iter()
            .map(|(code, n)| format!("{n} with {:#x}", *code as u32))
            .collect();
        if codes.is_empty() {
            "0".to_owned()
        } else {
            format!("{n} ({})", codes.join(", "))
        }
    };
    let by_kind = |timed: &[Timed; 3]| {
        KINDS
            .iter()
            .zip(timed)
            .map(|(kind, t)| format!("{kind} {}", t.text()))
            .collect::<Vec<_>>()
            .join("; ")
    };
    let blob_mb = KINDS
        .iter()
        .zip(&COUNTS.blob_bytes)
        .map(|(kind, b)| format!("{kind} {:.0}", b.load(Relaxed) as f64 / 1e6))
        .collect::<Vec<_>>()
        .join("; ");
    let loaded: u64 = COUNTS.with_blob.iter().map(Timed::n).sum();
    let made: u64 = COUNTS.without.iter().map(Timed::n).sum();
    // At info level: the run's log has info lines, and this is the one line
    // that says what the driver's own compile of a pipeline costs (the count,
    // the total and the longest, by kind), which is the number that says
    // whether the queue or the driver is the bottleneck.
    tracing::info!(
        at,
        loaded_with_blob = loaded,
        made_without = made,
        no_entry = COUNTS.absent.load(Relaxed),
        damaged = COUNTS.damaged.load(Relaxed),
        refused = %refused,
        written = COUNTS.written.load(Relaxed),
        written_mb = format_args!("{:.1}", COUNTS.written_bytes.load(Relaxed) as f64 / 1e6),
        write_failed = COUNTS.write_failed.load(Relaxed),
        no_blob_from_host = COUNTS.blob_failed.load(Relaxed),
        queue_now = COUNTS.queue.load(Relaxed),
        queue_peak = COUNTS.queue_peak.load(Relaxed),
        writes = %COUNTS.write.text(),
        get_cached_blob = %COUNTS.get_blob.text(),
        reads = %COUNTS.read.text(),
        create_with_blob = %by_kind(&COUNTS.with_blob),
        create_without = %by_kind(&COUNTS.without),
        blob_mb = %blob_mb,
        "pipeline blobs since the start: pipelines created with their blob and made without one (no entry \
         on disk, a damaged entry, or a blob the host refused, by result code), entries written by the writer \
         thread and their MB, its queue now and at most, and the times: writes, GetCachedBlob, reads, creation \
         with a blob and without by kind, and the MB of the blobs created with by kind"
    );
}

/// The diagnostics report's line (`copystat`).
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    say("the diagnostics report");
}
