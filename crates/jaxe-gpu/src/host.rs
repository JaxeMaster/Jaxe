//! The host GPU: one D3D12 device, two queues (`crate::queues`: the title's
//! graphics queue and the layer's own work on one, the title's compute
//! queues on the other), and a window to present on.
//!
//! Submissions are sent ahead and land on a thread of their own ([`late`]);
//! in the timing run every submission is waited for, so CPU and GPU never
//! overlap there.

#[cfg(test)]
mod diagnostic_tests;
#[cfg(test)]
mod feedback_probe;
mod frame_schedule;
pub(crate) mod hitches;
pub(crate) mod mip_tiles;
pub(crate) mod refill;
pub(crate) mod stream_copy;
mod streaming;

/// `JAXE_SEND_AS_PREPARED`: a submission's lists go to the queue in groups, each once
/// prepared (`1`), or the gain is timed (`report`). Off by default.
pub(crate) mod sendprep;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, w};

use crate::askwhy::{Ask, Who};
use crate::hostmem::Pool;

/// Run in an isolated test process with JAXE_DIRECT_UPLOADS=1. Each upload
/// overwrites the preceding compute read's source without a CPU wait.
#[test]
#[ignore = "requires a physical AMD adapter and an isolated D3D12 host"]
fn shared_upload_timeline_on_graphics() {
    use crate::queues::{COMPUTE, GRAPHICS};
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    let h = host().expect("D3D12");
    eprintln!("Upload test on {}", h.adapter_name());
    assert!(h.direct_uploads);
    assert_eq!(h.copy_queue.as_raw(), h.queues[GRAPHICS].as_raw());
    const SIZE: usize = 32768;
    const N: usize = 128;
    let bytes = (N * SIZE) as u64;
    let expected: Vec<u8> = (0..bytes)
        .map(|i| (i ^ (i >> 15) ^ (i >> 5)) as u8)
        .collect();
    let (src, ptr) = h.upload_buffer(Pool::Upload, bytes).unwrap();
    let dst = h.uav_buffer(Pool::Copies, SIZE as u64).unwrap();
    let back = h.read_back_buffer(Pool::ReadBack, bytes).unwrap();
    // SAFETY: mapped for the full input, before any GPU use.
    unsafe {
        std::ptr::copy_nonoverlapping(expected.as_ptr(), ptr, expected.len());
        src.Unmap(0, None);
    }
    let mut submitted = h.submitted.lock().unwrap();
    let mut keep = Vec::new();
    for i in 0..N {
        let offset = (i * SIZE) as u64;
        let parts = 1 + (i % 2);
        let len = (SIZE / parts) as u64;
        let copies: Vec<_> = (0..parts)
            .map(|j| {
                let at = j as u64 * len;
                (&src, offset + at, at, len)
            })
            .collect();
        h.copy_send_same(1 + i as u64, CopyClass::Pieces, &dst, &copies);
        h.sends_signal(&mut submitted, true);
        assert_eq!(h.sends_at.load(Ordering::Acquire), 1 + i as u64);
        h.compute_lists(&Touch::default(), 0, 0, false);
        h.behind_copies(COMPUTE);
        let (lease, list) = h
            .small_list_of(crate::queues::allocator_kind(COMPUTE))
            .unwrap();
        // SAFETY: unique readback range per list, resources kept to last fence.
        unsafe {
            list.CopyBufferRegion(&back, offset, &dst, 0, SIZE as u64);
            list.Close().unwrap();
        }
        lease.closed();
        h.send_lists(&mut submitted, COMPUTE, &[Some(list.cast().unwrap())])
            .unwrap();
        keep.push((lease, list));
    }
    assert_eq!(h.copy_sent.load(Ordering::Acquire), 0);
    // SAFETY: final compute fence covers all uploads and readbacks.
    unsafe {
        let event = CreateEventW(None, false, false, None).unwrap();
        h.fences[COMPUTE]
            .SetEventOnCompletion(submitted[COMPUTE], event)
            .unwrap();
        assert_eq!(WaitForSingleObject(event, 10000), WAIT_OBJECT_0);
        CloseHandle(event).unwrap();
        h.device.GetDeviceRemovedReason().unwrap();
        let mut mapped = std::ptr::null_mut();
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let got = std::slice::from_raw_parts(mapped.cast::<u8>(), expected.len());
        let mismatch = got.iter().zip(&expected).position(|(a, b)| a != b);
        back.Unmap(0, None);
        assert_eq!(mismatch, None, "first mismatched byte");
    }
}

/// Check the upload and paging paths on one isolated host, without a title.
#[test]
#[ignore = "requires a D3D12 device with asynchronous residency and an isolated host"]
fn folded_upload_and_async_texture_on_device() {
    use crate::queues::GRAPHICS;
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

    let h = host().expect("D3D12");
    eprintln!("Upload and paging test on {}", h.adapter_name());
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 1024,
        Height: 1024,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let flags = crate::paging::texture_heap_flag(&h.device);
    assert_eq!(flags, D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT);
    const SIZE: u64 = 32768;
    let (src, ptr) = h.upload_buffer(Pool::Upload, SIZE).unwrap();
    let dst = h.uav_buffer(Pool::Copies, SIZE).unwrap();
    let back = h.read_back_buffer(Pool::ReadBack, SIZE).unwrap();
    let (first, upload) = h.small_list().unwrap();
    let (second, read) = h.small_list().unwrap();
    let mut submitted = h.submitted.lock().unwrap();
    // SAFETY: two open direct lists and distinct live buffers. Wait for the
    // covering fence before mapping the readback or releasing either list.
    unsafe {
        std::ptr::write_bytes(ptr, 0x5a, SIZE as usize);
        src.Unmap(0, None);
        upload.CopyBufferRegion(&dst, 0, &src, 0, SIZE);
        finish_uploads(&upload, [&dst, &dst]);
        upload.Close().unwrap();
        first.closed();
        read.CopyBufferRegion(&back, 0, &dst, 0, SIZE);
        read.Close().unwrap();
        second.closed();

        let mut texture = None;
        h.device
            .CreateCommittedResource(
                &heap,
                flags,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut texture,
            )
            .unwrap();
        let texture = texture.unwrap();
        assert!(crate::paging::enqueue(&h.device, &texture));
        let value = h
            .send_lists(
                &mut submitted,
                GRAPHICS,
                &[Some(upload.cast().unwrap()), Some(read.cast().unwrap())],
            )
            .unwrap();
        crate::paging::settle(&texture);
        let event = CreateEventW(None, false, false, None).unwrap();
        h.fences[GRAPHICS]
            .SetEventOnCompletion(value, event)
            .unwrap();
        assert_eq!(WaitForSingleObject(event, 10000), WAIT_OBJECT_0);
        CloseHandle(event).unwrap();
        h.device.GetDeviceRemovedReason().unwrap();
        let mut mapped = std::ptr::null_mut();
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let got = std::slice::from_raw_parts(mapped.cast::<u8>(), SIZE as usize);
        let mismatch = got.iter().position(|&b| b != 0x5a);
        back.Unmap(0, None);
        assert_eq!(mismatch, None, "first mismatched byte");
        assert_eq!(crate::paging::async_counts()[0], 1);
    }
}

/// Resource states without the console's own bits (compression hints from
/// bit 25 up), which the host rejects.
pub(crate) fn pc_state(state: u32) -> u32 {
    state & 0x01ff_ffff
}

/// A console state as a host texture state: PC bits only, and none of the
/// buffer-only ones the console allows on textures (vertex, constant and
/// index buffer, stream out, indirect arguments, as in "generic read").
pub(crate) fn texture_state(state: u32) -> u32 {
    const BUFFER_ONLY: u32 = 0x1 | 0x2 | 0x100 | 0x200;
    pc_state(state) & !BUFFER_ONLY
}

/// The render target slots of a thread's own view heap ([`Host::rtv`]):
/// as many as a list binds at once.
const TARGET_SLOTS: u32 = D3D12_SIMULTANEOUS_RENDER_TARGET_COUNT;

/// A thread's own host target views ([`Host::rtv`], [`Host::dsv`]):
/// [`TARGET_SLOTS`] render target slots and one depth slot, in heaps made
/// at the thread's first view. A view lives only until the command that
/// names it is recorded (`OMSetRenderTargets` or a `Clear*View`: D3D12
/// copies the descriptors at that call), and only the thread that owns a
/// slot writes it, so no other thread's view can take its place between
/// the making and the recording. Every caller records before it makes
/// another view at the same slot: the targets of a draw take one slot each,
/// by their place; a clear and a layer pass make one view and record it at
/// once. The heaps are released when the thread ends; the host device,
/// static, outlives them.
struct TargetViews {
    rtvs: ID3D12DescriptorHeap,
    dsvs: ID3D12DescriptorHeap,
}

thread_local! {
    static TARGET_VIEWS: std::cell::OnceCell<TargetViews> = const { std::cell::OnceCell::new() };
}

pub(crate) struct Host {
    pub(crate) dynamic_depth_bias: bool,
    immediate_writes: D3D12_COMMAND_LIST_SUPPORT_FLAGS,
    pub(crate) device: ID3D12Device,
    /// The host queues, by `crate::queues::GRAPHICS` and `COMPUTE`.
    queues: [ID3D12CommandQueue; 2],
    /// Each queue's fence, signalled behind what goes to it.
    fences: [ID3D12Fence; 2],
    /// The last value signalled on each queue's fence, behind the
    /// submission lock.
    submitted: Mutex<[u64; 2]>,
    /// The same values once their signals are on the queues, for threads
    /// that do not hold the submission lock (the relay's fetch).
    signalled: [std::sync::atomic::AtomicU64; 2],
    /// Per queue, the value of the other queue's fence it was told to wait
    /// for last ([`Host::order`]); held while a wait is put on a queue, so
    /// that what any thread sends after it is behind it.
    waited: Mutex<[u64; 2]>,
    /// Per host queue, the other queue's fence value the title's waits put
    /// its work behind, the highest so far ([`Host::title_ordered`]).
    ordered: [std::sync::atomic::AtomicU64; 2],
    /// A send of the layer's went to the graphics queue in the submission
    /// being prepared ([`Host::graphics_send`], [`Host::sends_signal`]).
    sends_made: std::sync::atomic::AtomicBool,
    /// The graphics queue's fence value signalled behind the layer's last
    /// sends ([`Host::sends_signal`]).
    sends_at: std::sync::atomic::AtomicU64,
    /// Uploads use either a dedicated SDMA queue or the graphics timeline.
    /// Immutable over the lifetime of the copy list pool.
    direct_uploads: bool,
    copy_queue: ID3D12CommandQueue,
    copy_fence: ID3D12Fence,
    /// The last value signalled on `copy_fence` (sent under the submission
    /// lock).
    copy_sent: std::sync::atomic::AtomicU64,
    /// Per host queue, the value of `copy_fence` it was told to wait for
    /// last, or found reached ([`Host::behind_copies`]).
    copy_waited: Mutex<[u64; 2]>,
    /// Signalled on the graphics queue behind each send that maps chunks
    /// of the pieces' buffers ([`Host::geometry_tiles_sent`]): the last
    /// value signalled, and the value the copy queue was told to wait for
    /// last ([`Host::copies_behind_tiles`]). Both under the submission lock.
    tiles_fence: ID3D12Fence,
    tiles_sent: std::sync::atomic::AtomicU64,
    tiles_waited: std::sync::atomic::AtomicU64,
    /// Waited on under the submission lock, for `fences[GRAPHICS]`.
    event: HANDLE,
    /// The size of a render target descriptor, for the slots of the
    /// threads' own view heaps ([`TargetViews`]; the depth heap has one).
    rtv_size: u32,
    /// With `JAXE_D3D12_DEBUG` set: the debug layer's messages.
    messages: Option<ID3D12InfoQueue>,
    first_validation_error: Mutex<Option<String>>,
    presenter: Mutex<Option<Presenter>>,
    /// The adapter the device is on, for its memory budget
    /// ([`Host::video_memory`]); `None` if the system does not name it.
    adapter: Option<IDXGIAdapter3>,
}

// SAFETY: D3D12 devices, queues, fences and descriptor heaps are
// free-threaded; the event handle is only waited on under `submitted`.
unsafe impl Send for Host {}
// SAFETY: as above.
unsafe impl Sync for Host {}

/// Host objects the title let go of while a submission may still use them
/// (a texture its descriptors name, a descriptor slot's old resource), by
/// the submission count they wait for. The title's descriptor writes and
/// releases reach the host at once, from its own threads, while the host
/// runs a submission: freeing there is a GPU page fault on the freed
/// texture (a device hang).
static RETIRED: Mutex<Vec<(u64, Retired)>> = Mutex::new(Vec::new());
/// Submissions started and finished (waited for).
static STARTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FINISHED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Total host `ExecuteCommandLists` calls since the last frame-rate line,
/// for the `JAXE_SUBMIT_STATS` diagnostics.
static HOST_ECL_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Host submissions started so far, and the number up to which they have
/// finished: what is noted at the first is read by no list the card may
/// still run once the second has reached it.
pub(crate) fn submissions() -> (u64, u64) {
    (
        STARTED.load(Ordering::Acquire),
        FINISHED.load(Ordering::Acquire),
    )
}

/// A list of ours sent ahead of a submission, open, and the lease of the
/// allocator it records from (`crate::allocators`).
type Small = (crate::allocators::Lease, ID3D12GraphicsCommandList);

/// The graphics queue's lists of the layer's sends ([`Host::small_list`]:
/// readback objects' bytes up to their copies, [`Host::small_send`]; the
/// texture events' uploads; title lists' waits
/// recorded anew), each with the submission it went in, the lease of the
/// allocator it was recorded from and the copies it names, held until that
/// submission has finished ([`FINISHED`]); then the lease goes back and the
/// list is used again.
type SmallList = (
    u64,
    Option<crate::allocators::Lease>,
    ID3D12GraphicsCommandList,
    Vec<std::sync::Arc<crate::shadow::Shadow>>,
);
static SMALL_LISTS: Mutex<Vec<SmallList>> = Mutex::new(Vec::new());
/// [`SMALL_LISTS`] of compute lists (`crate::queues::hw_compute`): the
/// title's waits recorded again ahead of a compute list ([`Host::sync_list`]).
static SMALL_COMPUTE_LISTS: Mutex<Vec<SmallList>> = Mutex::new(Vec::new());

/// The small lists' pool of allocator kind `kind`.
fn small_pool(kind: usize) -> &'static Mutex<Vec<SmallList>> {
    if kind == crate::allocators::COMPUTE {
        &SMALL_COMPUTE_LISTS
    } else {
        &SMALL_LISTS
    }
}

/// The copy queue's lists ([`Host::copy_send`]), each with the submission
/// it went ahead of and the lease of the allocator it was recorded from:
/// given back, and the list used again, once that submission has finished
/// ([`FINISHED`]), which its queue ran behind the list's copies.
type CopyList = (
    u64,
    Option<crate::allocators::Lease>,
    ID3D12GraphicsCommandList,
);
static COPY_LISTS: Mutex<std::collections::VecDeque<CopyList>> =
    Mutex::new(std::collections::VecDeque::new());
static READY_COPY_LISTS: Mutex<Vec<ID3D12GraphicsCommandList>> = Mutex::new(Vec::new());

static SMALL_PARTS: [std::sync::atomic::AtomicU64; 3] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 3];
static TEX_PARTS: [std::sync::atomic::AtomicU64; 4] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 4];
/// `(calls, one_calls, multi_copies, kept_ranges, exec_lists, runs_us, rec_us, exec_us, bytes)`
static COPY_STATS: [std::sync::atomic::AtomicU64; 9] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 9];
/// `(ops, created, barriers, find_us, rec_us, exec_us, post_us)`
static MIPS_STATS: [std::sync::atomic::AtomicU64; 7] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 7];

/// Keeps `small`, closed and sent ahead of submission `number`, with the
/// copies it names ([`SMALL_LISTS`]).
fn keep_small(number: u64, small: Small, held: Vec<std::sync::Arc<crate::shadow::Shadow>>) {
    keep_small_of(crate::allocators::DIRECT, number, small, held);
}

/// [`keep_small`] into the pool of allocator kind `kind`.
fn keep_small_of(
    kind: usize,
    number: u64,
    (lease, list): Small,
    held: Vec<std::sync::Arc<crate::shadow::Shadow>>,
) {
    lease.closed();
    small_pool(kind)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((number, Some(lease), list, held));
}

/// Keeps `copy`, closed and sent ahead of submission `number` on the copy
/// queue ([`COPY_LISTS`]).
fn keep_copy(number: u64, (lease, list): Small) {
    lease.closed();
    COPY_LISTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push_back((number, Some(lease), list));
}

/// Copies were sent to the copy queue ([`Host::copy_send`]) that its fence
/// is not yet signalled behind: signalled where the next host submission's
/// queue goes behind them ([`Host::behind_copies`]).
static COPIES_UNSIGNALLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Uploads were sent on the graphics queue ([`Host::uploads_on_graphics`]) that
/// the copy queue has not been put behind.
static COPIES_ON_GRAPHICS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Since the last frame line: host submissions whose queue was to go behind
/// copies of the copy queue it was not behind yet ([`Host::behind_copies`]),
/// and of them those for which the copy queue had not reached them (a wait
/// was put on the queue); waits put on the copy queue for a flight that writes
/// a buffer of an upload ([`Host::copies_behind_writers`]).
static COPY_WAITS: [std::sync::atomic::AtomicU64; 3] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// Since the last frame line: per [`CopyClass`], the copies the copy queue
/// was sent and their bytes; then its lists (each an `ExecuteCommandLists`
/// call of its own) and its fence signals.
static COPY_COUNTS: [std::sync::atomic::AtomicU64; 2 * COPY_CLASSES + 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2 * COPY_CLASSES + 2];
const COPY_LIST_COUNT: usize = 2 * COPY_CLASSES;
const COPY_SIGNAL_COUNT: usize = 2 * COPY_CLASSES + 1;

/// `JAXE_BATCH_SIGNALS=1`: `send_groups` sends all of a submission's list
/// groups to the queue in a single `ExecuteCommandLists` call followed by
/// one fence signal, instead of one ECL+signal per group. Every group mark
/// then names the final signal value, which is conservative for `late_met`
/// (each mark covers at least as much work as its original group's signal,
/// since the fence value is monotonically increasing). Off by default.
fn batch_signals() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_BATCH_SIGNALS").is_ok_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
        });
        if on {
            tracing::info!("JAXE_BATCH_SIGNALS=1: one ECL + one signal per submission's groups");
        }
        on
    })
}

/// `JAXE_COPY_ON_GRAPHICS=1`: host buffer/piece uploads go on the graphics queue
/// rather than the separate SDMA `copy_queue`, eliminating cross-queue WDDM fence
/// waits (`behind_copies`). Ported from a community build.
pub(crate) fn copy_on_graphics() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_COPY_ON_GRAPHICS").is_ok_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
        });
        if on {
            tracing::info!("JAXE_COPY_ON_GRAPHICS=1: routing host buffer/piece copies onto GRAPHICS queue");
        }
        on
    })
}

/// `JAXE_HOST_BATCH=0` turns off host->device upload batching (on by default).
/// When on, adjacent copies to the same destination buffer are merged into
/// fewer `CopyBufferRegion` calls.
fn host_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("JAXE_HOST_BATCH").is_ok_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
        });
        tracing::info!(on, "host upload batching (JAXE_HOST_BATCH)");
        on
    })
}

/// `JAXE_COALESCE_LAYER=0`: give each layer send its own `ExecuteCommandLists`
/// call instead of holding the layer's closed graphics lists during a title
/// submission and sending them with that submission. On by default.
fn coalesce_layer() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let off = std::env::var("JAXE_COALESCE_LAYER").is_ok_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
        });
        let on = !off;
        if on {
            tracing::info!("JAXE_COALESCE_LAYER: layer lists join the title submission's ECL batches (default on)");
        } else {
            tracing::info!("JAXE_COALESCE_LAYER=0: layer lists use separate ECL calls");
        }
        on
    })
}

/// `JAXE_COPY_ECL_BATCH=0` turns off ECL batching for graphics-queue copies
/// (on by default). When on, all command lists of a `copy_send_on_graphics`
/// call are submitted in a single `ExecuteCommandLists` instead of one per run.
fn copy_ecl_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("JAXE_COPY_ECL_BATCH").is_ok_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
        });
        tracing::info!(on, "copy ECL batching (JAXE_COPY_ECL_BATCH)");
        on
    })
}

/// Automatic folding only re-records submissions with compatible boundaries.
/// Explicit full folding can also append preludes to still-open title lists.
/// Ported from victory-bogdy V2.4 (`vb-engine` `host.rs` `fold_barriers` /
/// `close_title` / `flush_prelude`, GPL-3.0-or-later).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Folding {
    Off,
    Compatible,
    Full,
}

fn folding() -> Folding {
    static MODE: OnceLock<Folding> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("JAXE_FOLD_BARRIER_LISTS") {
        Ok(v)
            if matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "on" | "true" | "yes"
            ) =>
        {
            tracing::info!(
                "command lists: folding barrier-only lists and preludes onto open title lists"
            );
            Folding::Full
        }
        Err(_) if crate::stream_work::barrier_batches() => {
            tracing::info!("command lists: folding compatible barrier boundaries");
            Folding::Compatible
        }
        _ => Folding::Off,
    })
}

/// Direct layer ECLs, coalesced ECL groups, send batches joined into those
/// groups, and layer ECL calls eliminated, since the last frame-rate line.
static LAYER_ECL_STATS: [std::sync::atomic::AtomicU64; 4] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 4];
const LAYER_DIRECT: usize = 0;
const LAYER_GROUPS: usize = 1;
const LAYER_BATCHES: usize = 2;
const LAYER_SAVED: usize = 3;

fn fold_sends() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = ["JAXE_COALESCE_SENDS", "JAXE_FOLD_SENDS"]
            .iter()
            .all(|key| {
                !std::env::var(key).is_ok_and(|v| {
                    matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "0" | "off" | "false" | "no"
                    )
                })
            });
        tracing::info!(on, "Jaxe folds graphics uploads (JAXE_FOLD_SENDS)");
        on
    })
}

// ZonX 539c2dc / sousanamain rc.6-beta.2. A buffer implicitly promoted
// for a copy does not decay between lists submitted in the same call.
fn finish_uploads<'a>(
    list: &ID3D12GraphicsCommandList,
    destinations: impl IntoIterator<Item = &'a ID3D12Resource>,
) {
    let mut seen = std::collections::HashSet::new();
    let transitions: Vec<_> = destinations
        .into_iter()
        .filter(|r| seen.insert(r.as_raw() as usize))
        .map(|r| {
            transition(
                r,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_COMMON,
            )
        })
        .collect();
    if !transitions.is_empty() {
        // SAFETY: all destinations were just written on this open direct list.
        unsafe { list.ResourceBarrier(&transitions) };
    }
}

fn folding_uploads() -> bool {
    LAYER_SENDS.with_borrow(|sends| sends.active && fold_sends())
}

/// Only explicitly transitioned uploads can share an execute with game lists.
/// Keep the original fence boundary for mixed batches and separate card checks.
fn fold_prefix(all_uploads: bool, has_title: bool, card_check: bool) -> bool {
    all_uploads && has_title && !card_check && fold_sends()
}

#[test]
fn separate_checks_and_mixed_uploads_keep_their_boundary() {
    assert!(!fold_prefix(false, true, false));
    assert!(!fold_prefix(true, false, false));
    assert!(!fold_prefix(true, true, true));
}

#[derive(Default)]
struct LayerSends {
    only_uploads: bool,
    active: bool,
    lists: Vec<Option<ID3D12CommandList>>,
    batches: u64,
}

thread_local! {
    static LAYER_SENDS: std::cell::RefCell<LayerSends> =
        std::cell::RefCell::new(LayerSends::default());
}

/// Keeps coalescing scoped to one submission on the submitting thread.
struct LayerSendScope;

impl LayerSendScope {
    fn new(active: bool) -> Self {
        LAYER_SENDS.with_borrow_mut(|sends| {
            debug_assert!(!sends.active && sends.lists.is_empty());
            sends.active = active;
            sends.only_uploads = true;
            sends.lists.clear();
            sends.batches = 0;
        });
        Self
    }
}

impl Drop for LayerSendScope {
    fn drop(&mut self) {
        LAYER_SENDS.with_borrow_mut(|sends| {
            sends.active = false;
            sends.lists.clear();
            sends.batches = 0;
        });
    }
}

/// What a copy on the copy queue carries (for the counts only).
#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum CopyClass {
    /// The fed graphics heap (`crate::heapfeed`).
    Heap = 0,
    /// A buffer object's bytes (`crate::bufobj`, `crate::shadow::owned_sends`).
    Object = 1,
    /// A taken buffer's bytes (`crate::wcheap`, `crate::shadow::owned_sends`).
    Taken = 2,
    /// Pieces' bytes (`crate::pieces`, [`Host::pieces_send`]).
    Pieces = 3,
}

/// How many [`CopyClass`]es there are.
const COPY_CLASSES: usize = 4;

static JOINT_UPLOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A copy the copy queue makes ([`Host::copy_send`]): `len` bytes from
/// `offset` of upload buffer `from` to offset `at` of buffer `to` in the
/// card's memory.
pub(crate) struct CopyUp {
    pub(crate) class: CopyClass,
    pub(crate) to: ID3D12Resource,
    pub(crate) from: ID3D12Resource,
    pub(crate) offset: u64,
    pub(crate) at: u64,
    pub(crate) len: u64,
}

/// Disjoint ranges `[from, to)` of one buffer sorted by start, with touching ranges joined.
/// Uses `BTreeMap<from, to>` for O(log N) covers/meets/add instead of O(N) Vec operations.
#[cfg(test)]
#[derive(Default)]
struct Spans(std::collections::BTreeMap<u64, u64>);

#[cfg(test)]
impl Spans {
    fn clear(&mut self) {
        self.0.clear();
    }

    /// Whether one range holds all of `[from, to)`.
    fn covers(&self, from: u64, to: u64) -> bool {
        if from >= to {
            return true;
        }
        // Find the range with the largest start <= from
        self.0
            .range(..=from)
            .next_back()
            .is_some_and(|(_, &end)| end >= to)
    }

    /// Whether a range shares a byte with `[from, to)`.
    fn meets(&self, from: u64, to: u64) -> bool {
        if from >= to {
            return false;
        }
        // Check if any existing range overlaps [from, to)
        // A range (a, b) overlaps if a < to && b > from
        // Since ranges are disjoint and sorted, we only need to check the range
        // with the largest start < to (it's the only one that could overlap)
        self.0
            .range(..to)
            .next_back()
            .is_some_and(|(_, &end)| end > from)
    }

    /// Build spans from a pre-sorted list of ranges (by `from` ascending).
    /// O(N) bulk build.
    fn build_from_sorted(&mut self, ranges: &mut [(u64, u64)]) {
        self.0.clear();
        if ranges.is_empty() {
            return;
        }
        ranges.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
        let mut cur = ranges[0];
        for &r in &ranges[1..] {
            if r.0 <= cur.1 {
                cur.1 = cur.1.max(r.1);
            } else {
                self.0.insert(cur.0, cur.1);
                cur = r;
            }
        }
        self.0.insert(cur.0, cur.1);
    }

    #[inline]
    fn add(&mut self, from: u64, to: u64) {
        if from >= to {
            return;
        }
        if self.0.is_empty() {
            self.0.insert(from, to);
            return;
        }
        self.add_nonempty(from, to, None);
    }

    /// Checks whether `[from, to)` is already covered; if not, adds/merges it in one pass.
    #[inline]
    fn covers_and_add(&mut self, from: u64, to: u64) -> bool {
        if from >= to {
            return true;
        }
        if self.0.is_empty() {
            self.0.insert(from, to);
            return false;
        }
        let prev = self.0.range(..=from).next_back().map(|(&s, &e)| (s, e));
        if let Some((_, end)) = prev
            && end >= to
        {
            return true;
        }
        self.add_nonempty(from, to, Some(prev));
        false
    }

    #[inline]
    fn add_nonempty(&mut self, from: u64, to: u64, pre_prev: Option<Option<(u64, u64)>>) {
        // Stack-allocated buffer for typical case (few overlapping ranges).
        // Most calls merge 0-2 ranges; only pathological cases exceed 16.
        let mut to_merge: [u64; 16] = [0; 16];
        let mut to_merge_len = 0;
        let mut new_from = from;
        let mut new_to = to;

        // Check range at or before `from` (could cover or extend into [from, to))
        let mut first_processed: Option<u64> = None;
        let prev = match pre_prev {
            Some(p) => p,
            None => self.0.range(..from).next_back().map(|(&s, &e)| (s, e)),
        };
        if let Some((start, end)) = prev {
            if end >= from {
                new_from = new_from.min(start);
                new_to = new_to.max(end);
                to_merge[0] = start;
                to_merge_len = 1;
                first_processed = Some(start);
            }
        }

        // Iterate from new_from to find all overlapping ranges
        for (&start, &end) in self.0.range(new_from..) {
            if let Some(first) = first_processed {
                if start == first {
                    continue;
                }
            }
            if start > new_to {
                break; // disjoint, no more merging
            }
            new_from = new_from.min(start);
            new_to = new_to.max(end);
            if to_merge_len < 16 {
                to_merge[to_merge_len] = start;
                to_merge_len += 1;
            }
        }

        if to_merge_len >= 16 {
            let mut heap_merge: Vec<u64> = Vec::with_capacity(to_merge_len + 16);
            heap_merge.extend_from_slice(&to_merge[..16]);
            for (&start, &end) in self.0.range(new_from..) {
                if start > new_to {
                    break;
                }
                heap_merge.push(start);
                new_to = new_to.max(end);
            }
            for start in heap_merge {
                self.0.remove(&start);
            }
        } else {
            for i in 0..to_merge_len {
                self.0.remove(&to_merge[i]);
            }
        }

        self.0.insert(new_from, new_to);
    }
}

/// Scratch buffers used by `copy_runs_into` so zero temporary allocations occur per batch.
#[derive(Default)]
struct CopyRunsScratch {
    coords_u64: Vec<u64>,
    coords_pair: Vec<(usize, u64)>,
    ranges: Vec<(u32, u32)>,
    dsu_next: Vec<u32>,
    seg_tree: Vec<u64>,
    kept: Vec<bool>,
    runs_data: Vec<usize>,
    run_bounds: Vec<(usize, usize)>,
}

#[inline(always)]
fn dsu_find(next: &mut [u32], mut x: u32) -> u32 {
    while next[x as usize] != x {
        let p = next[x as usize];
        let gp = next[p as usize];
        next[x as usize] = gp;
        x = p;
    }
    x
}

#[inline(always)]
fn seg_push(tree: &mut [u64], node: usize) {
    let v = tree[node];
    let lazy = (v >> 32) as u32;
    if lazy != 0 {
        let packed = u64::from(lazy) | (u64::from(lazy) << 32);
        tree[node * 2] = packed;
        tree[node * 2 + 1] = packed;
        tree[node] = v & 0xFFFF_FFFF;
    }
}

fn seg_has_val(
    tree: &mut [u64],
    node: usize,
    nl: u32,
    nr: u32,
    ql: u32,
    qr: u32,
    val: u32,
) -> bool {
    let v = tree[node];
    let max = v as u32;
    if max < val || qr <= nl || nr <= ql {
        return false;
    }
    let lazy = (v >> 32) as u32;
    if lazy == val || (ql <= nl && nr <= qr) {
        return true;
    }
    seg_push(tree, node);
    let mid = nl + (nr - nl) / 2;
    seg_has_val(tree, node * 2, nl, mid, ql, qr, val)
        || seg_has_val(tree, node * 2 + 1, mid, nr, ql, qr, val)
}

fn seg_assign(tree: &mut [u64], node: usize, nl: u32, nr: u32, ql: u32, qr: u32, val: u32) {
    if qr <= nl || nr <= ql {
        return;
    }
    if ql <= nl && nr <= qr {
        tree[node] = u64::from(val) | (u64::from(val) << 32);
        return;
    }
    seg_push(tree, node);
    let mid = nl + (nr - nl) / 2;
    seg_assign(tree, node * 2, nl, mid, ql, qr, val);
    seg_assign(tree, node * 2 + 1, mid, nr, ql, qr, val);
    let lmax = tree[node * 2] as u32;
    let rmax = tree[node * 2 + 1] as u32;
    tree[node] = u64::from(lmax.max(rmax)) | (tree[node] & 0xFFFF_FFFF_0000_0000);
}

fn finish_runs(
    copies_len: usize,
    kept: &mut Vec<bool>,
    ranges: &[(u32, u32)],
    dsu_next: &mut Vec<u32>,
    seg_tree: &mut Vec<u64>,
    runs_data: &mut Vec<usize>,
    run_bounds: &mut Vec<(usize, usize)>,
    coords_len: usize,
) {
    kept.clear();
    kept.resize(copies_len, false);
    runs_data.clear();
    run_bounds.clear();
    if coords_len < 2 {
        return;
    }
    dsu_next.clear();
    dsu_next.extend(0..coords_len as u32);
    for i in (0..copies_len).rev() {
        let (l, r) = ranges[i];
        if l >= r {
            continue;
        }
        let mut cur = dsu_find(dsu_next, l);
        if cur < r {
            kept[i] = true;
            while cur < r {
                let nxt = dsu_find(dsu_next, cur + 1);
                dsu_next[cur as usize] = nxt;
                cur = nxt;
            }
        }
    }
    let num_elem = (coords_len - 1) as u32;
    let tree_len = (num_elem as usize).next_power_of_two() * 2;
    seg_tree.clear();
    seg_tree.resize(tree_len, 0);
    let mut run_id = 1u32;
    let mut cur_start = 0usize;
    for i in 0..copies_len {
        if !kept[i] {
            continue;
        }
        let (l, r) = ranges[i];
        if run_bounds.is_empty() {
            run_bounds.push((0, 0));
        } else if seg_has_val(seg_tree, 1, 0, num_elem, l, r, run_id) {
            let prev_end = runs_data.len();
            if let Some(last) = run_bounds.last_mut() {
                *last = (cur_start, prev_end);
            }
            cur_start = prev_end;
            run_bounds.push((cur_start, cur_start));
            run_id += 1;
        }
        seg_assign(seg_tree, 1, 0, num_elem, l, r, run_id);
        runs_data.push(i);
    }
    if let Some(last) = run_bounds.last_mut() {
        *last = (cur_start, runs_data.len());
    }
}

/// Computes non-overlapping sequential runs into `scratch.runs_data` and `scratch.run_bounds`,
/// skipping copies completely covered by later writes, in O(N log N) over flat reusable buffers.
fn copy_runs_into(copies: &[(usize, u64, u64)], same_dest: bool, scratch: &mut CopyRunsScratch) {
    scratch.kept.clear();
    scratch.runs_data.clear();
    scratch.run_bounds.clear();
    if copies.is_empty() {
        return;
    }
    // The heap feed already resolved last-writer order. A disjoint batch
    // needs just one command list and no coordinate compression.
    if same_dest
        && copies.iter().all(|c| c.2 != 0)
        && copies.windows(2).all(|w| w[0].1 + w[0].2 <= w[1].1)
    {
        scratch.runs_data.extend(0..copies.len());
        scratch.run_bounds.push((0, copies.len()));
        return;
    }
    scratch.ranges.clear();
    scratch.ranges.reserve(copies.len());
    if same_dest {
        scratch.coords_u64.clear();
        scratch.coords_u64.reserve(copies.len() * 2);
        for &(_, at, len) in copies {
            if len > 0 {
                scratch.coords_u64.push(at);
                scratch.coords_u64.push(at + len);
            }
        }
        scratch.coords_u64.sort_unstable();
        scratch.coords_u64.dedup();
        for &(_, at, len) in copies {
            if len == 0 {
                scratch.ranges.push((0, 0));
            } else {
                let l = scratch.coords_u64.binary_search(&at).unwrap_or(0) as u32;
                let r = scratch.coords_u64.binary_search(&(at + len)).unwrap_or(0) as u32;
                scratch.ranges.push((l, r));
            }
        }
        finish_runs(
            copies.len(),
            &mut scratch.kept,
            &scratch.ranges,
            &mut scratch.dsu_next,
            &mut scratch.seg_tree,
            &mut scratch.runs_data,
            &mut scratch.run_bounds,
            scratch.coords_u64.len(),
        );
    } else {
        scratch.coords_pair.clear();
        scratch.coords_pair.reserve(copies.len() * 2);
        for &(to, at, len) in copies {
            if len > 0 {
                scratch.coords_pair.push((to, at));
                scratch.coords_pair.push((to, at + len));
            }
        }
        scratch.coords_pair.sort_unstable();
        scratch.coords_pair.dedup();
        for &(to, at, len) in copies {
            if len == 0 {
                scratch.ranges.push((0, 0));
            } else {
                let l = scratch.coords_pair.binary_search(&(to, at)).unwrap_or(0) as u32;
                let r = scratch
                    .coords_pair
                    .binary_search(&(to, at + len))
                    .unwrap_or(0) as u32;
                scratch.ranges.push((l, r));
            }
        }
        finish_runs(
            copies.len(),
            &mut scratch.kept,
            &scratch.ranges,
            &mut scratch.dsu_next,
            &mut scratch.seg_tree,
            &mut scratch.runs_data,
            &mut scratch.run_bounds,
            scratch.coords_pair.len(),
        );
    }
}

/// The report's line of the copy queue, per frame: copies and
/// megabytes by [`CopyClass`], lists and fence signals, and the host
/// submissions put behind it ([`Host::behind_copies`]) with those it had
/// not reached. Said only when there is something to say.
pub(crate) fn copy_line(frames: f64) {
    let c: [u64; 2 * COPY_CLASSES + 2] =
        std::array::from_fn(|i| COPY_COUNTS[i].swap(0, Ordering::Relaxed));
    let waits = COPY_WAITS.each_ref().map(|c| c.swap(0, Ordering::Relaxed));
    if c.iter().all(|&v| v == 0) && waits == [0; 3] {
        return;
    }
    let n = |v: u64| v as f64 / frames;
    let mb = |v: u64| v as f64 / 1e6 / frames;
    let class = |k: CopyClass| (n(c[2 * k as usize]), mb(c[2 * k as usize + 1]));
    let [h, o, t, w] = [
        CopyClass::Heap,
        CopyClass::Object,
        CopyClass::Taken,
        CopyClass::Pieces,
    ]
    .map(class);
    tracing::debug!(
        "the copy queue per frame: copies sent (MB) of the fed graphics heap {:.1} ({:.2}), of buffer objects {:.1} \
         ({:.2}), of taken buffers {:.1} ({:.2}), of pieces {:.1} ({:.2}); {:.1} lists, {:.1} fence \
         signals; host submissions put behind it {:.1}, of them {:.1} it had not reached; itself put behind a \
         writer of an upload's buffer {:.2}",
        h.0,
        h.1,
        o.0,
        o.1,
        t.0,
        t.1,
        w.0,
        w.1,
        n(c[COPY_LIST_COUNT]),
        n(c[COPY_SIGNAL_COUNT]),
        n(waits[0]),
        n(waits[1]),
        n(waits[2]),
    );
}

/// A retired object, dropped on whatever thread finishes the submission.
struct Retired(#[allow(dead_code)] Box<dyn std::any::Any>);
// SAFETY: what is retired is D3D12 objects (free-threaded) and the
// reference-counted wrappers holding them, dropped once.
unsafe impl Send for Retired {}

/// Milliseconds since the first call.
pub(crate) fn now_ms() -> u64 {
    static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
    EPOCH
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// [`now_ms`] as it was last moved ([`tick`]): at every submission, at
/// every frame begun and every 100 ms by the thread that watches for stalls
/// (`crate::stall`). 0: not moved yet. A host object is noted as used at
/// every bind that names it (a run's profile: the clock was 4% of the
/// recording threads' samples), for an idle time of seconds.
static COARSE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Moves [`COARSE_MS`] to the clock (never back, whichever thread moves it
/// last).
pub(crate) fn tick() {
    COARSE_MS.fetch_max(now_ms(), Ordering::Relaxed);
}

/// This moment, for telling later how long ago it was ([`long_ago`]): the
/// frames begun so far (high half, `crate::frame::current`) and tenths of a
/// second since the start, by [`COARSE_MS`] (the clock itself until that is
/// first moved). Host copies of title memory and host textures note when
/// they were last used with it.
pub(crate) fn moment() -> u64 {
    let ms = match COARSE_MS.load(Ordering::Relaxed) {
        0 => now_ms(),
        ms => ms,
    };
    (crate::frame::current() << 32) | ((ms / 100) & 0xffff_ffff)
}

/// A number no earlier call gave, never 0: what a container of the bind
/// path's takes each time it is emptied (a host list's [`HostList::id`] at
/// its reset), so that a note of the number says "this container, with
/// nothing emptied since", whichever list or state is pooled and used again.
pub(crate) fn fresh_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Notes in `used` that it was used at this [`moment`]: stored only where
/// that changes, so that threads binding the same object within a tenth of
/// a second read its line and leave it shared.
pub(crate) fn note_used(used: &std::sync::atomic::AtomicU64) {
    let now = moment();
    if used.load(Ordering::Relaxed) != now {
        used.store(now, Ordering::Relaxed);
    }
}

/// Whether `moment` lies at least `ms` milliseconds and `frames` frames
/// back. Both: at seconds per frame, what every frame uses is not touched
/// for seconds, and at many frames per second not for many frames. (A title
/// that never waits for frames has no frame count: nothing is then idle.)
pub(crate) fn long_ago(moment: u64, ms: u64, frames: u64) -> bool {
    let now = self::moment();
    let tenths = (now & 0xffff_ffff).saturating_sub(moment & 0xffff_ffff);
    (now >> 32).saturating_sub(moment >> 32) >= frames && tenths * 100 >= ms
}

fn discrete_device(device: &ID3D12Device) -> bool {
    let mut arch = D3D12_FEATURE_DATA_ARCHITECTURE1::default();
    // SAFETY: node zero, with the corresponding feature structure and its exact size.
    unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_ARCHITECTURE1,
            (&raw mut arch).cast(),
            size_of_val(&arch) as u32,
        )
    }.is_ok() && !arch.UMA.as_bool()
}

#[test]
#[ignore = "requires a discrete D3D12 adapter, run alone with --ignored"]
fn live_memory_profile() -> windows::core::Result<()> {
    // SAFETY: read-only queries against the same adapter selected for gameplay.
    let (bytes, discrete, budget) = unsafe {
        let (device, _) = create_host_device()?;
        let adapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
            .EnumAdapterByLuid::<IDXGIAdapter3>(device.GetAdapterLuid())?;
        let mut local = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let mut shared = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut local)?;
        adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut shared)?;
        let bytes = adapter.GetDesc1()?.DedicatedVideoMemory as u64;
        eprintln!("dedicated={} MiB local={} MiB shared={} MiB", bytes >> 20,
            local.Budget >> 20, shared.Budget >> 20);
        (bytes, discrete_device(&device), local.Budget)
    };
    assert!(discrete && budget > 0 && memory_headroom().is_some());
    crate::cardmem::auto::init(bytes, discrete);
    let f = crate::cardmem::Figures { used: 0, budget, system: budget };
    eprintln!("profile={:?} target={} MiB", crate::cardmem::auto::status(), f.target() >> 20);
    assert!(f.target() > 0 && f.target() <= budget);
    Ok(())
}

/// Available physical RAM on the host in bytes, from `GlobalMemoryStatusEx`.
pub(crate) fn available_physical_ram() -> Option<u64> {
    system_memory().map(|(ram, _)| ram)
}

fn system_memory() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data the call fills in.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    let ok = unsafe { GlobalMemoryStatusEx(&mut m) } != 0;
    ok.then_some((m.ullAvailPhys, m.ullAvailPageFile))
}

/// Check system commit on the one-second memory sample only. The process may
/// have a tighter commit limit than the system (e.g. a job object).
pub(crate) fn memory_headroom() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
    let (ram, process) = system_memory()?;
    // SAFETY: plain output structure with its exact byte length.
    let mut info: PERFORMANCE_INFORMATION = unsafe { std::mem::zeroed() };
    let len = std::mem::size_of_val(&info) as u32;
    if unsafe { GetPerformanceInfo(&mut info, len) } == 0 {
        return Some((ram, process));
    }
    let pages = info.CommitLimit.saturating_sub(info.CommitTotal);
    Some((ram, process.min(pages.saturating_mul(info.PageSize) as u64)))
}

/// Select a cache idle timeout from available physical RAM (`[normal, <4 GiB, <2 GiB]`).
/// A failed query uses `normal`.
pub(crate) fn ram_idle_ms(available: Option<u64>, [normal, moderate, high]: [u64; 3]) -> u64 {
    const GIB: u64 = 1024 * 1024 * 1024;
    match available {
        Some(bytes) if bytes < 2 * GIB => high,
        Some(bytes) if bytes < 4 * GIB => moderate,
        _ => normal,
    }
}

/// The least free RAM and process commit, in MiB, for new card-side copies
/// (`JAXE_HOST_RAM_FLOOR_MB`, default 768; `0` turns the gate off; ported from
/// upstream, GPL-3.0-or-later).
fn host_ram_floor_mb() -> u64 {
    static FLOOR: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *FLOOR.get_or_init(|| {
        host_ram_floor_from(std::env::var("JAXE_HOST_RAM_FLOOR_MB").ok().as_deref())
    })
}

fn host_ram_floor_from(value: Option<&str>) -> u64 {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(768)
        .min(1 << 26)
}

fn host_ram_ok_for(avail: Option<(u64, u64)>, floor_mb: u64) -> bool {
    floor_mb == 0 || avail.is_none_or(|(ram, commit)| (ram.min(commit) >> 20) >= floor_mb)
}

/// Whether an optional card-side shadow copy may be made now.
pub(crate) fn host_ram_ok() -> bool {
    host_ram_ok_for(system_memory(), host_ram_floor_mb())
}

#[cfg(test)]
mod host_ram_floor_tests {
    use super::*;

    #[test]
    fn the_ram_floor_is_a_megabyte_count_with_a_sane_default() {
        assert_eq!(host_ram_floor_from(None), 768);
        assert_eq!(host_ram_floor_from(Some("512")), 512);
        assert_eq!(host_ram_floor_from(Some(" 0 ")), 0);
        assert_eq!(host_ram_floor_from(Some("soon")), 768);
    }

    #[test]
    fn the_measured_death_state_is_not_room() {
        assert!(!host_ram_ok_for(Some((147 << 20, 8 << 30)), 768));
        assert!(host_ram_ok_for(Some((768 << 20, 8 << 30)), 768));
        assert!(!host_ram_ok_for(Some(((768 << 20) - (1 << 20), 8 << 30)), 768));
    }

    #[test]
    fn unknown_ram_and_a_zero_floor_count_as_room() {
        assert!(!host_ram_ok_for(Some((12 << 30, 767 << 20)), 768));
        assert!(host_ram_ok_for(Some((12 << 30, 768 << 20)), 768));
        assert!(host_ram_ok_for(Some((12 << 30, 0)), 0));
        assert!(host_ram_ok_for(None, 768));
        assert!(host_ram_ok_for(Some((0, 8 << 30)), 0));
        assert!(host_ram_ok_for(None, 0));
    }
}

/// How many references are held on a host object (its COM count): ours
/// all, since the host's views and commands hold none. A buffer or texture
/// with one is held by its owner alone: no descriptor slot keeps it
/// (`HostHeap::kept`) and no list (`HostList::keep`).
pub(crate) fn references(object: &impl Interface) -> u32 {
    type Method = unsafe extern "system" fn(*mut std::ffi::c_void) -> u32;
    let raw = object.as_raw();
    // SAFETY: a live COM object, whose first three methods are those of
    // `IUnknown` (query, add a reference, release one); the pair leaves the
    // count as it was, and the release returns it. The first is not called.
    unsafe {
        let methods = *raw.cast::<*const [Method; 3]>();
        ((*methods)[1])(raw);
        ((*methods)[2])(raw)
    }
}

/// Once a second, before a submission starts: lets go of what nothing
/// names any more (copies of windows of title memory).
fn sweep() {
    tick();
    // Staged views, every few frames (`crate::descriptor::stage`).
    crate::descriptor::stage::sweep();
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = now_ms();
    let last = LAST.load(Ordering::Relaxed);
    if now < last + 1000
        || LAST
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    crate::pipeline::save_lists_soon();
    crate::shadow::let_go_idle();
    crate::shadow::reclaim_pressure();
    trim_idle_scratch(crate::cardmem::auto::level());
    trim_empty_heaps_over_budget(now);
}

/// `JAXE_OVERBUDGET_RECLAIM=0` turns it off (on by default; ported from a fork of this layer,
/// GPL-3.0-or-later): while the card's use is above its budget, the buffer
/// pools give back empty heaps. Auto can start earlier at a profile-specific interval.
pub(crate) fn trim_empty_heaps_over_budget(now: u64) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = !std::env::var("JAXE_OVERBUDGET_RECLAIM").is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false" | "no"));
        tracing::info!(on, "card memory: empty buffer-pool heaps given back over the budget (JAXE_OVERBUDGET_RECLAIM)");
        on
    });
    if !on {
        return;
    }
    let Some(f) = crate::cardmem::figures() else {
        return;
    };
    let urgent = crate::cardmem::auto::take_urgent_trim() && f.target() != 0 && f.used >= f.target();
    if f.budget == 0 {
        return;
    }
    // A card-only request must never postpone the regular sweep of all pools.
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let level = crate::cardmem::auto::level();
    let regular = (f.used > f.budget || level != 0)
        && now.saturating_sub(LAST.load(Ordering::Relaxed)) >= crate::cardmem::auto::trim_ms();
    if !urgent && !regular {
        return;
    }
    if regular {
        LAST.store(now, Ordering::Relaxed);
    }
    let idle = if f.used > f.budget || level >= 3 { 0 } else { 1000 };
    let (heaps, bytes) = crate::heaps::trim_empty(now, regular.then_some(idle), urgent);
    crate::cardmem::auto::released(bytes);
    if urgent || heaps > 0 {
        tracing::info!(
            urgent,
            "card memory: above trim threshold, {heaps} empty pool heaps given back ({} MB); used {} / budget {} MB",
            bytes >> 20,
            f.used >> 20,
            f.budget >> 20
        );
    }
}

/// At a quiet submission boundary, lets the ended views of the title stop
/// pinning a superseded pool's heap. The ordinary sweep can also run behind
/// flights, so descriptor edits must not be added to that path.
fn reclaim_pool_views() {
    static LAST: Mutex<(u64, u64, u64)> = Mutex::new((0, 0, 0));
    let before = crate::regions::pool_placements();
    if before < 2 || started() > finished() {
        return;
    }
    let now = now_ms();
    let ended = crate::descriptor::ended_count();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.0 == before && (last.1 == ended || now < last.2 + 1000) {
        return;
    }
    // A change of placement must also reconsider the views that ended
    // before the old reservation was superseded; on later passes the
    // bounded log has the ended ones.
    let entries = (last.0 == before)
        .then(|| crate::descriptor::ended_in(last.1, ended))
        .flatten()
        .map(|mut entries| {
            entries.sort_unstable();
            entries.dedup();
            entries
        });
    let count = crate::descriptor::reclaim_pool_views(before, entries.as_deref());
    if count > 0 || last.0 != before {
        tracing::info!(
            before,
            count,
            "alias pool: retired ended views of superseded placements"
        );
    }
    *last = (before, ended, now);
}

/// The number of the last submission finished (waited for, or landed).
pub(crate) fn finished() -> u64 {
    FINISHED.load(Ordering::Acquire)
}

/// The number of the last submission started.
pub(crate) fn started() -> u64 {
    STARTED.load(Ordering::Acquire)
}

/// `JAXE_NOTE_BUFFERS=1`: whether host objects of 1 MiB or more are
/// logged as they are made and as they go ([`note_buffer`], [`note_texture`]).
fn notes_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("JAXE_NOTE_BUFFERS").is_some_and(|v| v == "1"))
}

/// `JAXE_NOTE_BUFFERS=1`: a log line for each host buffer of 1 MiB or
/// more as it is made (what it is for, its size, its address on the card),
/// and one as the host destroys it ([`Gone`]), to name the objects whose
/// memory a fault report's address lay in: the report lists every range
/// that ever held the address, with the times it was bound and unbound.
pub(crate) fn note_buffer(what: &'static str, buffer: &ID3D12Resource, size: u64) {
    if size < (1 << 20) || !notes_on() {
        return;
    }
    // SAFETY: a plain query of a buffer.
    let at = unsafe { buffer.GetGPUVirtualAddress() };
    tracing::debug!(
        what,
        size,
        at = format_args!("{at:#x}"),
        "noted host objects: a buffer made"
    );
    Gone::attach(buffer, what, format!("size={size} at={at:#x}"));
}

/// `JAXE_NOTE_BUFFERS=1`: as [`note_buffer`], for a host texture of 1 MiB
/// or more (by the host's allocation size). D3D12 gives a texture no address
/// on the card: the fault report names its range by the image's size, levels
/// and format, so its line gives those.
pub(crate) fn note_texture(what: &'static str, texture: &ID3D12Resource) {
    if !notes_on() {
        return;
    }
    let Some(host) = host() else { return };
    // SAFETY: plain queries of a live texture and the device.
    let (desc, size) = unsafe {
        let desc = texture.GetDesc();
        (
            desc,
            host.device
                .GetResourceAllocationInfo(0, &[desc])
                .SizeInBytes,
        )
    };
    if size < (1 << 20) {
        return;
    }
    let shape = format!(
        "size={size} {}x{}x{} levels={} format={} flags={:#x}",
        desc.Width, desc.Height, desc.DepthOrArraySize, desc.MipLevels, desc.Format.0, desc.Flags.0
    );
    tracing::debug!(what, "noted host objects: a texture made, {shape}");
    Gone::attach(texture, what, shape);
}

/// What a noted host object was, logged when the host destroys the object:
/// kept as private data of the object, which the host releases when it
/// destroys it, after it gave back the object's memory (vkd3d-proton
/// `d3d12_resource_destroy`, as D3D12 does). A minimal COM object: its first
/// field is the table of `IUnknown`'s three methods.
#[repr(C)]
struct Gone {
    methods: &'static GoneMethods,
    refs: AtomicU32,
    what: &'static str,
    shape: String,
    /// The object, as [`LET_GO`] has it.
    #[cfg(feature = "diagnostics")]
    object: usize,
}

#[repr(C)]
struct GoneMethods {
    query: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *const windows::core::GUID,
        *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT,
    add_ref: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32,
}

/// The key of [`Gone`] in an object's private data.
const GONE_KEY: windows::core::GUID =
    windows::core::GUID::from_u128(0x5d1c_7a3e_9b42_4f0e_8c61_2a7d_e3b9_0f14);

static GONE_METHODS: GoneMethods = GoneMethods {
    query: Gone::query,
    add_ref: Gone::add_ref,
    release: Gone::release,
};

impl Gone {
    /// Gives `object` a [`Gone`] that logs `what` and `shape` when the host
    /// destroys it.
    fn attach(object: &ID3D12Resource, what: &'static str, shape: String) {
        Gone::attach_as(object, &GONE_KEY, what, shape);
    }

    /// [`Gone::attach`] under `key`: an object has one `Gone` for each key.
    fn attach_as(
        object: &ID3D12Resource,
        key: &windows::core::GUID,
        what: &'static str,
        shape: String,
    ) {
        let gone = Box::into_raw(Box::new(Gone {
            methods: &GONE_METHODS,
            refs: AtomicU32::new(1),
            what,
            shape,
            #[cfg(feature = "diagnostics")]
            object: object.as_raw() as usize,
        }));
        // SAFETY: a COM object of ours, its first field its method table;
        // the `IUnknown` made here owns the reference it was made with.
        let unknown = unsafe { windows::core::IUnknown::from_raw(gone.cast()) };
        // SAFETY: a plain call on a live object; the host takes a reference
        // of its own.
        if let Err(e) = unsafe { object.SetPrivateDataInterface(key, &unknown) } {
            tracing::warn!(error = %e, what, "noted host objects: one takes no private data; its end is not said");
        }
    }

    unsafe extern "system" fn query(
        this: *mut std::ffi::c_void,
        iid: *const windows::core::GUID,
        out: *mut *mut std::ffi::c_void,
    ) -> windows::core::HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller passes an interface id and a place for the answer.
        unsafe {
            if !iid.is_null() && *iid == windows::core::IUnknown::IID {
                Gone::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut std::ffi::c_void) -> u32 {
        // SAFETY: a live `Gone`.
        unsafe { &*this.cast::<Gone>() }
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }

    unsafe extern "system" fn release(this: *mut std::ffi::c_void) -> u32 {
        // SAFETY: a live `Gone`.
        let left = unsafe { &*this.cast::<Gone>() }
            .refs
            .fetch_sub(1, Ordering::AcqRel)
            - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `attach`.
            let gone = unsafe { Box::from_raw(this.cast::<Gone>()) };
            #[cfg(feature = "diagnostics")]
            if gone.what == crate::shows::WHAT {
                crate::shows::gone(gone.object, &gone.shape);
                return left;
            }
            tracing::debug!(
                what = gone.what,
                "noted host objects: one gone, {}",
                gone.shape
            );
            #[cfg(feature = "diagnostics")]
            if gone.what == LET_GO_WHAT {
                let mut let_go = LET_GO.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(map) = let_go.as_mut() {
                    map.remove(&gone.object);
                    LET_GO_N.store(map.len(), Ordering::Relaxed);
                }
            }
        }
        left
    }
}

/// The key of `crate::shows`'s [`Gone`] in an object's private data.
#[cfg(feature = "diagnostics")]
const SHOWN_KEY: windows::core::GUID =
    windows::core::GUID::from_u128(0x5d1c_7a3e_9b42_4f0e_8c61_2a7d_e3b9_0f16);

/// Diagnostics (`crate::shows`): `object`, written into a descriptor for
/// the first time, tells that record its end, with `shape`.
#[cfg(feature = "diagnostics")]
pub(crate) fn watch_shown(object: &ID3D12Resource, shape: String) {
    Gone::attach_as(object, &SHOWN_KEY, crate::shows::WHAT, shape);
}

/// Diagnostics: the host textures a freed slot's host slot showed when it
/// was made null with the slot still held back from the title's pool
/// (`crate::descriptor::host`, `HostHeap::make_from`; `crate::slotfree`),
/// by the object's address with what was said of it, from that null until
/// the host destroys the texture ([`Gone`] under [`LET_GO_KEY`]). A card
/// fault's dump has named destroyed textures of the sizes such nulls let
/// go, read by a program half a minute after: the lines say whether the
/// null is what ends the texture (who else holds it then), when the host
/// destroys it, and whether a slot is made of it again in between
/// ([`shown_after_let_go`]); named objects carry the null in their name,
/// so a dump says whether its texture is one of these.
#[cfg(feature = "diagnostics")]
static LET_GO: Mutex<Option<FastMap<usize, String>>> = Mutex::new(None);
#[cfg(feature = "diagnostics")]
static LET_GO_N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(feature = "diagnostics")]
const LET_GO_WHAT: &str = "a texture let go at a held slot's null";
/// The key of [`LET_GO`]'s [`Gone`] in a texture's private data.
#[cfg(feature = "diagnostics")]
const LET_GO_KEY: windows::core::GUID =
    windows::core::GUID::from_u128(0x5d1c_7a3e_9b42_4f0e_8c61_2a7d_e3b9_0f15);

/// Diagnostics ([`LET_GO`]): the host slot `slot` of the title slot at
/// `handle` is made null while the title's pool has not the slot back, and
/// lets go of `texture`, which it showed (the caller holds `texture` by a
/// reference of its own beside the slot's). `others`: the other slots of
/// the heap that keep the texture, how many and the first of them; asked
/// only when something beside the slot holds it, and at most
/// [`LET_GO_LOOKS`] times a frame (it walks the heap's slots).
#[cfg(feature = "diagnostics")]
pub(crate) fn let_go_at_null(
    texture: &ID3D12Resource,
    slot: u32,
    handle: u64,
    showed: &str,
    others: impl FnOnce() -> (usize, Vec<u32>),
) {
    /// The walks of the heap a frame, and the lines since the start.
    const LET_GO_LOOKS: u64 = 8;
    const LET_GO_SAID: u64 = 4000;
    static LOOKS: Mutex<(u64, u64)> = Mutex::new((u64::MAX, 0));
    static SAID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let raw = texture.as_raw() as usize;
    let frame = crate::frame::current();
    // (The slot's reference and the caller's.)
    let beside = references(texture).saturating_sub(2);
    // SAFETY: a plain query of a live texture.
    let d = unsafe { texture.GetDesc() };
    let shape = format!(
        "{}x{}x{} levels={} format={} flags={:#x}",
        d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Format.0, d.Flags.0
    );
    let slots = if beside == 0 {
        "none looked for".to_string()
    } else {
        let look = {
            let mut looks = LOOKS.lock().unwrap_or_else(|e| e.into_inner());
            if looks.0 != frame {
                *looks = (frame, 0);
            }
            looks.1 += 1;
            looks.1 <= LET_GO_LOOKS
        };
        if look {
            let (n, first) = others();
            format!("{n} {first:?}")
        } else {
            "not looked for (the frame's walks are spent)".to_string()
        }
    };
    let said = format!(
        "slot {slot} at {handle:#x}, frame {frame}, {shape}, object {raw:#x}; it showed {showed}; references beside the slot's {beside} (other slots of the heap, lists, staged views, the texture's owner); other slots that keep it: {slots}"
    );
    let first = {
        let mut let_go = LET_GO.lock().unwrap_or_else(|e| e.into_inner());
        let map = let_go.get_or_insert_with(Default::default);
        let first = map.insert(raw, said.clone()).is_none();
        LET_GO_N.store(map.len(), Ordering::Relaxed);
        first
    };
    if SAID.fetch_add(1, Ordering::Relaxed) < LET_GO_SAID {
        tracing::trace!(
            "freed view slots: a held slot's null lets go of a host texture{}: {said}",
            if first {
                ""
            } else {
                " (let go by another such null before)"
            }
        );
    }
    if first {
        name(texture, || {
            format!("let go at null: slot {slot} frame {frame} {shape}")
        });
        Gone::attach_as(texture, &LET_GO_KEY, LET_GO_WHAT, said);
    }
}

/// Diagnostics ([`LET_GO`]): host slot `slot` is made of `texture`; said
/// if a held slot's null let go of that texture and the host has not
/// destroyed it since.
#[cfg(feature = "diagnostics")]
pub(crate) fn shown_after_let_go(texture: &ID3D12Resource, slot: u32, by: &str) {
    if LET_GO_N.load(Ordering::Relaxed) == 0 {
        return;
    }
    static SAID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let let_go = LET_GO.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(said) = let_go
        .as_ref()
        .and_then(|map| map.get(&(texture.as_raw() as usize)))
        && SAID.fetch_add(1, Ordering::Relaxed) < 400
    {
        tracing::debug!(
            "freed view slots: slot {slot} is made ({by}) of a host texture a held slot's null let go of (frame {}): {said}",
            crate::frame::current()
        );
    }
}

/// Drops `object` once every submission running now has finished: at once
/// if none is.
pub(crate) fn retire<T: 'static>(object: T) {
    drop(retire_or_return(object));
}

/// Queue a resource still in use, or return it for the caller to drop
/// after releasing its lock. Check the submission here, at replacement.
pub(crate) fn retire_or_return<T: 'static>(object: T) -> Option<T> {
    let started = STARTED.load(Ordering::Acquire);
    if started <= FINISHED.load(Ordering::Acquire) {
        RETIREMENTS[0].fetch_add(1, Ordering::Relaxed);
        return Some(object);
    }
    RETIREMENTS[1].fetch_add(1, Ordering::Relaxed);
    RETIRED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((started, Retired(Box::new(object))));
    None
}

/// Drops a whole `Vec` of objects once active submissions finish (1 lock + 1 box instead of N).
pub(crate) fn retire_vec<T: 'static>(objects: Vec<T>) {
    if !objects.is_empty() {
        retire(objects);
    }
}

/// Drops what waited for submissions up to `finished`.
fn bury(finished: u64) {
    let done: Vec<(u64, Retired)> = {
        let mut retired = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
        if retired.is_empty() {
            return;
        }
        let (done, keep) = std::mem::take(&mut *retired)
            .into_iter()
            .partition(|(at, _)| *at <= finished);
        *retired = keep;
        done
    };
    if !done.is_empty() && crate::frame_work::enabled() {
        // Only completed flights enter the FIFO. Full/disconnected queues fall
        // back to release on this thread without waiting for the worker.
        type Batch = Vec<(u64, Retired)>;
        static TX: OnceLock<Option<std::sync::mpsc::SyncSender<Batch>>> = OnceLock::new();
        if let Some(tx) = TX.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::sync_channel::<Batch>(2);
            std::thread::Builder::new()
                .name("gpu-release".into())
                .spawn(move || {
                    while let Ok(batch) = rx.recv() {
                        drop(batch);
                    }
                })
                .ok()?;
            Some(tx)
        }) {
            if tx.try_send(done).is_ok() {
                crate::frame_work::note(crate::frame_work::Retired);
            } else {
                crate::frame_work::note(crate::frame_work::Synchronous);
            }
            return;
        }
    }
    drop(done);
}

/// Objects [`retire`] dropped at once (no submission was running) and
/// kept until a running submission finished, since the start.
static RETIREMENTS: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// For the memory line (`crate::shadow::memory_line`): the objects that
/// wait for a submission to finish now ([`RETIRED`]).
pub(crate) fn retired_waiting() -> usize {
    RETIRED.lock().unwrap_or_else(|e| e.into_inner()).len()
}

/// What the layer did to the host's objects lately, newest last (sweeps
/// that let host copies go, pipeline creations and trims): said
/// once when the host device is removed ([`log_removal_context`]), with
/// what the submitting thread and the pipeline workers were doing at that
/// moment. A device the driver removes "internally" names no command, and
/// the pass that happens to notice first names only the view it was at:
/// the three such losses, in three runs, each came within 5 ms of a
/// pipeline creation that no line of the log tied to them.
static TRAIL: Mutex<std::collections::VecDeque<(u64, u32, String)>> =
    Mutex::new(std::collections::VecDeque::new());
/// The entries kept.
const TRAIL_MOST: usize = 96;

/// Microseconds since the first call.
pub(crate) fn now_us() -> u64 {
    static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
    EPOCH
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_micros() as u64
}

/// The calling thread, as the log's other lines name threads.
pub(crate) fn thread_id() -> u32 {
    // SAFETY: a plain query.
    unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }
}

/// Notes something done to the host's objects ([`TRAIL`]).
pub(crate) fn trail(what: impl FnOnce() -> String) {
    let entry = (now_us(), thread_id(), what());
    let mut trail = TRAIL.lock().unwrap_or_else(|e| e.into_inner());
    if trail.len() >= TRAIL_MOST {
        trail.pop_front();
    }
    trail.push_back(entry);
}

/// What the submitting thread is doing (0 nothing: between submissions,
/// 1 preparing one, 2 waiting for the card to run it, 3 copying back what
/// it wrote), the lists of that submission, and since when ([`now_us`]).
static SUBMITTING: [std::sync::atomic::AtomicU64; 3] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 3];

fn submitting(phase: u64, lists: usize) {
    if phase == 1 {
        // The performance panel names this thread (`crate::overlay::threads`).
        crate::overlay::threads::submitter_is(thread_id());
    }
    SUBMITTING[1].store(lists as u64, Ordering::Relaxed);
    SUBMITTING[2].store(now_us(), Ordering::Relaxed);
    SUBMITTING[0].store(phase, Ordering::Relaxed);
}

/// What the submitting thread is doing now and for how long (the stall
/// observer's report, `crate::stall::say`).
pub(crate) fn submitting_now() -> String {
    // Match the stack dump by thread ID. The last graphics operation may
    // have run on another thread. These counters are sampled independently.
    let (started, finished) = submissions();
    let Some(thread) = crate::overlay::threads::last_submitter() else {
        return format!("no submission recorded, submissions started {started} finished {finished}");
    };
    let phase = match SUBMITTING[0].load(Ordering::Relaxed) {
        0 => "between submissions",
        1 => "preparing a submission",
        2 => "waiting for the card to run a submission",
        _ => "copying back what a submission wrote",
    };
    format!(
        "the submitting thread is {phase} (of {} lists) for {:.1} ms, last submitter thread {thread}, submissions started {started} finished {finished}",
        SUBMITTING[1].load(Ordering::Relaxed),
        now_us().saturating_sub(SUBMITTING[2].load(Ordering::Relaxed)) as f64 / 1000.0
    )
}

#[test]
#[ignore = "isolated process with an empty JAXE_DATA_DIR for stalls.log"]
fn stall_file_identifies_last_submitter_after_return_to_idle() {
    let path = std::path::PathBuf::from(std::env::var_os("JAXE_DATA_DIR").unwrap()).join("stalls.log");
    assert!(!path.exists());
    crate::stall::say("before first submission");
    let id = std::thread::spawn(|| {
        submitting(1, 3);
        crate::stall::say("active submission");
        submitting(0, 0);
        thread_id()
    })
    .join()
    .unwrap();
    crate::stall::say("empty relay");
    let log = std::fs::read_to_string(path).unwrap();
    let (before, idle) = log.split_once("stall: empty relay").unwrap();
    let (before, active) = before.split_once("stall: active submission").unwrap();
    assert!(active.contains("preparing a submission (of 3 lists)"));
    assert!(active.contains(&format!("last submitter thread {id},")));
    assert!(idle.contains(&format!("last submitter thread {id},")), "{idle}");
    assert!(idle.contains("between submissions (of 0 lists)"));
    assert!(idle.contains("submissions started 0 finished 0"));
    assert!(before.contains("no submission recorded"));
    assert!(!before.contains("between submissions"));
}

/// What was going on when the host device went: whether a submission was
/// on the card, the pipeline creations running,
/// and the trail.
pub(crate) fn removal_context() -> String {
    use std::fmt::Write;
    let now = now_us();
    let ms = |at: u64| now.saturating_sub(at) as f64 / 1000.0;
    let phase = SUBMITTING[0].load(Ordering::Relaxed);
    // Submissions sent ahead ([`late`]) run on the card whatever the
    // submitting thread is doing.
    let open = STARTED
        .load(Ordering::Relaxed)
        .saturating_sub(FINISHED.load(Ordering::Relaxed));
    let card = match (phase, open) {
        (2, _) => String::new(),
        (_, 0) => " (nothing of ours was running on the card)".to_owned(),
        (_, n) => format!(" ({n} submissions started and not finished)"),
    };
    let phase = match phase {
        0 => "between submissions",
        1 => "preparing a submission",
        2 => "waiting for the card to run a submission",
        _ => "copying back what a submission wrote",
    };
    let mut text = format!(
        "the submitting thread was {phase}{card}, of {} lists, for {:.1} ms; {}; objects let go at once {} and after a running submission {}; submissions started {} finished {}",
        SUBMITTING[1].load(Ordering::Relaxed),
        ms(SUBMITTING[2].load(Ordering::Relaxed)),
        crate::pipeline::removal_note(),
        RETIREMENTS[0].load(Ordering::Relaxed),
        RETIREMENTS[1].load(Ordering::Relaxed),
        STARTED.load(Ordering::Relaxed),
        FINISHED.load(Ordering::Relaxed),
    );
    let trail = TRAIL.lock().unwrap_or_else(|e| e.into_inner());
    let _ = write!(text, "; the last {} things done, newest last:", trail.len());
    for (at, thread, what) in trail.iter() {
        let _ = write!(
            text,
            "\n  {:.1} ms before, thread {thread}: {what}",
            ms(*at)
        );
    }
    text
}

/// Says [`removal_context`] in the log, once: called by whoever finds the
/// host device removed. Then the flights still in the line, with their
/// lists' pipelines (those the relay took out of it to land are said
/// where it finds the removal, [`Host::relay_land`]); not waited for if
/// another thread holds the line.
pub(crate) fn log_removal_context() {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SAID.swap(true, Ordering::Relaxed) {
        return;
    }
    tracing::error!("device removal: {}", removal_context());
    // What the title's ray-tracing structure builds were up to here (a release log's timed
    // line is up to a minute old).
    #[cfg(not(feature = "diagnostics"))]
    crate::rt::summary_at_removal();
    let line = match LINE.try_lock() {
        Ok(line) => line,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            tracing::error!(
                "device removal: the line of flights sent ahead was held by another thread; its flights are not said"
            );
            return;
        }
    };
    let flights = flights_of(&line);
    if !flights.is_empty() {
        say_flights(&flights, "in the line at the removal", 0, true);
    }
}

/// Time spent in submissions since the last frame-rate line, in
/// microseconds: preparing them on the CPU (title memory copies, texture
/// detiling), then waiting for the GPU.
static SUBMISSION_US: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

/// After submissions: shader-written ranges compared and copied back into
/// title memory (microseconds, bytes that differed), since the last
/// frame-rate line.
static COPY_BACK: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

/// Both queue watchers must be live before the HUD can estimate GPU time.
static CLOCK_WATCHERS: AtomicU32 = AtomicU32::new(0);
static CARD_CLOCK: OnceLock<Option<CardClock>> = OnceLock::new();

/// Sample the existing clock only. Include an open idle span so an idle GPU
/// doesn't look busy until the next submission. Never wait for the queue lock.
pub(crate) fn trace_idle_us() -> Option<u64> {
    if CLOCK_WATCHERS.load(Ordering::Relaxed) != 2
        || !(crate::overlay::shown() || Host::card_clock_held_enabled())
    {
        return None;
    }
    let state = CARD_CLOCK.get()?.as_ref()?.state.try_lock().ok()?;
    let open = state
        .none
        .map_or(0, |(at, _)| at.elapsed().as_micros() as u64);
    Some(CARD_CLOCK_US[0].load(Ordering::Relaxed) + open)
}

/// The card's clock, for the frame line of every run, in microseconds since
/// the last one: how long the card had nothing of ours queued on either
/// host queue; how much of that while the thread that holds the submission
/// lock was working (the card idle behind us: preparing and copying back
/// are done with the card standing); how long that thread stood waiting for
/// the card; how long both host queues had something of ours to run with
/// neither standing at a wait for the other (the card could run both); and
/// per queue how long it stood at a wait for the other ([`card_clock_held`]).
///
/// Every send of lists to a queue is followed by a signal on a fence of the
/// clock's own for that queue ([`Host::card_sent`]). A thread of the clock
/// per queue waits for the newest signal on it and notes the moment the
/// card reached it with nothing newer sent; the next send to that queue
/// ends that queue's idle stretch.
static CARD_CLOCK_US: [std::sync::atomic::AtomicU64; 6] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 6];

/// Of the thread that holds the submission lock: the microseconds it has
/// worked so far (preparing, copying back; not its waits for the card), and
/// since when it works now ([`now_us`] plus one; 0: it does not).
static WORKING: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// The thread that holds the submission lock starts (`on`) or stops
/// working; whether it worked until now.
fn working(on: bool) -> bool {
    let now = now_us() + 1;
    let since = WORKING[1].swap(if on { now } else { 0 }, Ordering::Relaxed);
    if since != 0 {
        WORKING[0].fetch_add(now.saturating_sub(since), Ordering::Relaxed);
    }
    since != 0
}

/// [`WORKING`] as of now: microseconds worked so far.
fn worked() -> u64 {
    let since = WORKING[1].load(Ordering::Relaxed);
    let now = if since != 0 {
        (now_us() + 1).saturating_sub(since)
    } else {
        0
    };
    WORKING[0].load(Ordering::Relaxed) + now
}

/// The thread that holds the submission lock stood waiting for the card
/// from `since` until now ([`CARD_CLOCK_US`]).
fn stood(since: std::time::Instant) {
    CARD_CLOCK_US[2].fetch_add(since.elapsed().as_micros() as u64, Ordering::Relaxed);
}

/// What [`CARD_CLOCK_US`] is measured with.
struct CardClock {
    /// A fence per host queue.
    fences: [ID3D12Fence; 2],
    /// The host's own fence per host queue ([`Host::fences`]), which a
    /// queue's wait for the other names.
    host: [ID3D12Fence; 2],
    state: Mutex<ClockState>,
    /// Per queue: a signal was sent.
    sent: [std::sync::Condvar; 2],
    /// Per queue: a wait for the other queue was put on it.
    waits: [std::sync::Condvar; 2],
}

/// [`CardClock`]'s state.
struct ClockState {
    /// Signals sent so far on each queue's fence.
    sent: [u64; 2],
    /// Per queue, since when the card has reached its last signal (`None`
    /// while something sent to it is not run).
    idle: [Option<std::time::Instant>; 2],
    /// While both are idle: since when, and what [`worked`] said then.
    none: Option<(std::time::Instant, u64)>,
    /// Per queue, the waits for the other queue put on it and not yet
    /// watched, oldest first: the signals sent on its fence before the
    /// wait, and the value of the other queue's host fence it waits for.
    waits: [std::collections::VecDeque<(u64, u64)>; 2],
    /// Per queue, while it stands at a wait for the other queue (what was
    /// sent to it before the wait has run, the other has not reached the
    /// wait's value): since when.
    held: [Option<std::time::Instant>; 2],
    /// While both have something sent and not run and neither stands at a
    /// wait for the other: since when.
    both: Option<std::time::Instant>,
}

/// After a change of a queue's idle or held time: starts or ends the
/// stretch in which both queues run something ([`ClockState::both`]).
fn clock_both(state: &mut ClockState) {
    let on = (0..2).all(|q| state.idle[q].is_none() && state.held[q].is_none());
    if on {
        state.both.get_or_insert_with(std::time::Instant::now);
    } else if let Some(since) = state.both.take() {
        CARD_CLOCK_US[3].fetch_add(since.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
}

/// The clock's second thread for host queue `queue`: for each wait for the
/// other queue put on it, in order, notes from when the queue stands at
/// the wait (what was sent before it has run) until the other queue has
/// reached the wait's value.
fn card_clock_held(clock: &'static CardClock, queue: usize) {
    // SAFETY: a plain event of our own.
    let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
        return;
    };
    let reached = |fence: &ID3D12Fence, value: u64| {
        // SAFETY: a plain query; the fence and this thread's event.
        unsafe {
            if fence.GetCompletedValue() < value && fence.SetEventOnCompletion(value, event).is_ok()
            {
                WaitForSingleObject(event, INFINITE);
            }
        }
    };
    let other = crate::queues::other(queue);
    loop {
        let (before, value) = {
            let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
            let _noted = crate::stall::doing(crate::stall::Doing::Idle, 0);
            loop {
                if let Some(wait) = state.waits[queue].pop_front() {
                    break wait;
                }
                state = clock.waits[queue]
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner());
            }
        };
        reached(&clock.fences[queue], before);
        // SAFETY: a plain query.
        if unsafe { clock.host[other].GetCompletedValue() } >= value {
            continue;
        }
        {
            let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
            state.held[queue] = Some(std::time::Instant::now());
            clock_both(&mut state);
        }
        reached(&clock.host[other], value);
        let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(since) = state.held[queue].take() {
            CARD_CLOCK_US[4 + queue]
                .fetch_add(since.elapsed().as_micros() as u64, Ordering::Relaxed);
        }
        clock_both(&mut state);
    }
}

// SAFETY: fences (free-threaded) behind a lock.
unsafe impl Send for CardClock {}
// SAFETY: as above.
unsafe impl Sync for CardClock {}

/// The clock's thread for host queue `queue`: waits for the newest signal
/// sent to it and notes when the card got there with nothing newer behind
/// it.
fn card_clock_watch(clock: &'static CardClock, queue: usize) {
    // SAFETY: a plain event of our own.
    let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
        return;
    };
    CLOCK_WATCHERS.fetch_add(1, Ordering::Relaxed);
    let other = crate::queues::other(queue);
    let mut seen = 0;
    loop {
        let target = {
            let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
            let _noted = crate::stall::doing(crate::stall::Doing::Idle, 0);
            while state.sent[queue] == seen {
                state = clock.sent[queue]
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner());
            }
            state.sent[queue]
        };
        // SAFETY: the clock's fence and this thread's event.
        unsafe {
            if clock.fences[queue]
                .SetEventOnCompletion(target, event)
                .is_ok()
            {
                WaitForSingleObject(event, INFINITE);
            }
        }
        seen = target;
        let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.sent[queue] == target && state.idle[queue].is_none() {
            let now = std::time::Instant::now();
            state.idle[queue] = Some(now);
            clock_both(&mut state);
            if state.idle[other].is_some() {
                state.none = Some((now, worked()));
            }
        }
    }
}

/// Presents sent ahead ([`late`]), since the last frame-rate line: how many
/// earlier ones the card had not finished at each, how long the swap
/// chain's `Present` took, and how long after that call the present's own
/// flight landed (the card had copied the frame to the back buffer). For
/// the question of how far the title's frames run ahead of the picture.
#[derive(Default)]
struct PresentsAhead {
    /// Presents in the air by the submission they flew as, and when their
    /// `Present` returned.
    flying: std::collections::VecDeque<(u64, std::time::Instant)>,
    presents: u64,
    /// Earlier presents in the air at a present: summed, the most.
    air: (u64, u64),
    /// `Present` calls, microseconds: summed, the longest.
    call: (u64, u64),
    /// From `Present` returning to the flight landing, microseconds:
    /// landings, summed, the longest.
    land: (u64, u64, u64),
}

static PRESENTS_AHEAD: Mutex<Option<PresentsAhead>> = Mutex::new(None);

fn presents_ahead() -> std::sync::MutexGuard<'static, Option<PresentsAhead>> {
    PRESENTS_AHEAD.lock().unwrap_or_else(|e| e.into_inner())
}

/// A present sent ahead as submission `flown`, with `air` earlier ones not
/// finished, whose `Present` took `call`.
fn present_ahead(flown: u64, air: u64, call: std::time::Duration) {
    let mut p = presents_ahead();
    let p = p.get_or_insert_with(PresentsAhead::default);
    let us = call.as_micros() as u64;
    p.presents += 1;
    p.air = (p.air.0 + air, p.air.1.max(air));
    p.call = (p.call.0 + us, p.call.1.max(us));
    p.flying.push_back((flown, std::time::Instant::now()));
}

/// Submissions up to `last` have landed: the presents among them.
fn presents_landed(last: u64) {
    let mut p = presents_ahead();
    let Some(p) = p.as_mut() else { return };
    while let Some(&(flown, since)) = p.flying.front() {
        if flown > last {
            break;
        }
        p.flying.pop_front();
        let us = since.elapsed().as_micros() as u64;
        p.land = (p.land.0 + 1, p.land.1 + us, p.land.2.max(us));
    }
}

/// For the frame-rate line: [`PresentsAhead`].
fn presents_ahead_line() {
    let mut p = presents_ahead();
    let Some(p) = p.as_mut() else { return };
    if p.presents == 0 {
        return;
    }
    let n = p.presents as f64;
    tracing::debug!(
        "presents sent ahead: {} since the last line; earlier presents the card had not finished at each: {:.2} on \
         average, {} at most; the swap chain's Present call {:.2} ms on average, {:.1} ms the longest; from that call \
         to the present's flight landing {:.1} ms on average, {:.1} ms the longest ({} landed)",
        p.presents,
        p.air.0 as f64 / n,
        p.air.1,
        p.call.0 as f64 / n / 1000.0,
        p.call.1 as f64 / 1000.0,
        if p.land.0 == 0 {
            0.0
        } else {
            p.land.1 as f64 / p.land.0 as f64 / 1000.0
        },
        p.land.2 as f64 / 1000.0,
        p.land.0,
    );
    (p.presents, p.air, p.call, p.land) = (0, (0, 0), (0, 0), (0, 0, 0));
}

#[cfg(all(test, feature = "bench"))]
mod clock_tests;

/// For the frame-rate line: [`CARD_CLOCK_US`] per frame, `ms` being the
/// frame's time. Returns the busy share in percent and completed idle time.
fn card_clock_line(frames: f64, ms: f64, previous: &mut bool) -> (f64, u64) {
    let raw = CARD_CLOCK_US
        .each_ref()
        .map(|c| c.swap(0, Ordering::Relaxed));
    let waits = Host::card_clock_held_enabled();
    let sampled = CLOCK_WATCHERS.load(Ordering::Relaxed) == 2 && (crate::overlay::shown() || waits);
    // Ignore the partial interval when the panel reopens. A zero idle
    // counter without active watchers is not evidence of full occupancy.
    let complete = std::mem::replace(previous, sampled) && sampled;
    let card = clock_sample(raw, frames, ms, complete, waits);
    let crate::perflog::Card { busy, idle, behind, stood, both, graphics, compute } = card;
    crate::draw::vrs::sample(busy, ms, stood);
    crate::perflog::card(card);
    tracing::debug!(
        "the card's clock per frame: nothing of ours queued {idle:.1} ms (the card about {:.0}% busy by this count), \
         {behind:.1} ms of that while the submitting thread was working (the card idle behind us), the rest while the title \
         had not submitted; the submitting thread stood waiting for the card {stood:.1} ms; both host queues had \
         something of ours to run, neither standing at a wait for the other, {both:.1} ms; standing at a wait for \
         the other queue: the graphics queue {graphics:.1} ms, the compute queue {compute:.1} ms",
        busy
    );
    (busy, raw[0])
}

fn clock_sample(
    raw: [u64; 6],
    frames: f64,
    ms: f64,
    complete: bool,
    waits: bool,
) -> crate::perflog::Card {
    let [idle, behind, stood, both, graphics, compute] = raw.map(|us| us as f64 / 1000.0 / frames);
    let valid = complete && ms.is_finite() && ms > 0.0 && frames.is_finite() && frames > 0.0;
    let measured = |value| if valid { value } else { f64::NAN };
    crate::perflog::Card {
        busy: measured((100.0 * (1.0 - idle / ms)).clamp(0.0, 100.0)),
        idle: measured(idle),
        behind: measured(behind),
        // The submitting thread measures its own wait independently.
        stood,
        both: measured(both),
        graphics: if waits { measured(graphics) } else { f64::NAN },
        compute: if waits { measured(compute) } else { f64::NAN },
    }
}

#[test]
fn full_queue_samples_keep_busy_idle_and_submit_times_separate() {
    let raw = [30_000, 12_000, 60_000, 420_000, 2_100, 1_500];
    let card = clock_sample(raw, 30.0, 20.0, true, true);
    assert_eq!((card.busy, card.idle, card.stood, card.both), (95., 1., 2., 14.));
    assert_eq!((card.graphics, card.compute), (0.07, 0.05));
    let partial = clock_sample(raw, 30.0, 20.0, false, true);
    assert!(partial.busy.is_nan() && partial.both.is_nan() && partial.graphics.is_nan());
    assert_eq!(partial.stood, 2.);
    let panel = clock_sample([0; 6], 30.0, 20.0, true, false);
    assert_eq!(panel.busy, 100.);
    assert!(panel.graphics.is_nan() && panel.compute.is_nan());
    assert!(clock_sample(raw, 30.0, 0., true, true).busy.is_nan());
}

/// Of the preparing: title memory copies (microseconds, bytes), since the
/// last frame-rate line.
pub(crate) static PREPARING: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

/// Host buffers made since the start, as (count, bytes): in the upload heap
/// (staging, list scratch), shared with the processor (host copies of title
/// memory) and the graphics card's own (indirect arguments, twins' copies).
/// For the memory line: against what is alive, they show what was let go.
pub(crate) static MADE: [std::sync::atomic::AtomicU64; 6] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 6];

/// What of that is alive now, for the memory line (`MADE` counts what was
/// ever made: 42,607 upload buffers, 77.9 GB, in five minutes of one run,
/// and nothing said how many were alive): host lists; the lists' scratch
/// chunks and their bytes; of those, the chunks no list holds (kept for the
/// next list, [`Spare`]) and their bytes; chunks taken from those kept
/// instead of made, since the start; and the lists' other upload buffers
/// (texture data copied from buffers, scratch too big for a chunk) and
/// their bytes.
pub(crate) static ALIVE: [std::sync::atomic::AtomicU64; 8] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 8];

/// About host lists, for the memory line: lists made by the host since the
/// start; preludes made (a list's second list, for its prelude or its list
/// behind, made when it first needs one, [`HostList::prelude`]); and, in
/// diagnostics builds, the bytes the process's private memory grew by while
/// lists were being made
/// (what a list costs: host objects with the driver's command memory; 631
/// lists were alive in one run, each with a prelude it may never use).
/// Then the lists alive that were never reset since they were made: the
/// host sides of title lists the title made and has not used (a host list
/// cost 0.68 MB of private memory in one run: 431 MB for the 632 the title
/// makes at its start).
pub(crate) static LISTS: [std::sync::atomic::AtomicU64; 4] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// The process's private bytes (around the making of lists).
#[cfg(feature = "diagnostics")]
pub(crate) fn private_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.PagefileUsage as u64
}

/// The process's private memory that is in the PC's physical memory (the
/// performance panel's RAM row). The private bytes are not that on
/// Windows: they count every page committed, touched or not, and whatever
/// else the system charges to the process's commit. Windows reports the
/// private working set in the longer form of the counters
/// (`PROCESS_MEMORY_COUNTERS_EX2`, Windows 10 22H2 on); a system that
/// fills only the short form leaves the field 0, or refuses the longer
/// one, and the private bytes stand in: an older Windows, and Wine, whose
/// private bytes are the anonymous memory resident or swapped out, so the
/// same thing already.
pub(crate) fn private_resident() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    /// `PROCESS_MEMORY_COUNTERS_EX2`: `cb`, the page faults, six sizes
    /// (the working set's and the quotas'), `PagefileUsage`, its peak and
    /// `PrivateUsage`, `PrivateWorkingSetSize`, `SharedCommitUsage`.
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        _page_faults: u32,
        _before: [usize; 6],
        pagefile: usize,
        _between: [usize; 2],
        private_working_set: usize,
        _shared_commit: u64,
    }
    let mut c = Counters {
        cb: size_of::<Counters>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process; the structure begins as the short form does
    // and `cb` says its whole size, which is what the call may fill.
    let filled =
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast(), c.cb) } != 0;
    if filled && c.private_working_set != 0 {
        return c.private_working_set as u64;
    }
    // The short form, which every system fills.
    c = Counters {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: as above; the short form is the structure's beginning, up
    // to the peak of `PagefileUsage`.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast(), c.cb) };
    c.pagefile as u64
}

/// What the runtime does when the host GPU fails for good: report it like a
/// crash and end the run. The console has no such state, and carrying on
/// draws nothing at seconds per frame.
static ON_FAILURE: OnceLock<fn(&str) -> !> = OnceLock::new();

/// Sets what a host GPU failure does (the runtime's crash report).
pub fn on_failure(report: fn(&str) -> !) {
    let _ = ON_FAILURE.set(report);
}

/// What the runtime does the first time the card has not finished what it
/// was given for 10 s, and again when that wait ends without the device
/// removed (a line in the crash log each; the run goes on). In three
/// players' runs the title crashed by itself (a write to address 0 in its
/// code) about 20 s after its frames stopped at such a wait, the card
/// having answered after 12 to 21 s: without these lines its crash log said
/// nothing of the card. The second line is there so that a crash long after
/// a wait the card came back from is not read as the card's.
static ON_HANG: OnceLock<fn(&str)> = OnceLock::new();

/// Sets what a card that has not finished for 10 s does (the runtime's
/// crash log lines).
pub fn on_hang(report: fn(&str)) {
    let _ = ON_HANG.set(report);
}

/// Says the card's hang once a run ([`ON_HANG`]): `what` waited 10 s.
/// Whether this call said it (its wait's end is then said too,
/// [`say_answered`]).
fn say_hang(host: &Host, what: &str) -> bool {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SAID.swap(true, Ordering::Relaxed) {
        return false;
    }
    // SAFETY: plain queries.
    let done = host
        .fences
        .each_ref()
        .map(|f| unsafe { f.GetCompletedValue() });
    let sent = [
        host.signalled[0].load(Ordering::Acquire),
        host.signalled[1].load(Ordering::Acquire),
    ];
    if let Some(report) = ON_HANG.get() {
        report(&hang_text(what, done, sent, &submitting_now()));
    }
    true
}

/// Says that the wait [`say_hang`] said ended after `ms` with the device
/// still there.
fn say_answered(what: &str, ms: u64) {
    if let Some(report) = ON_HANG.get() {
        report(&answered_text(what, ms));
    }
}

/// [`say_hang`]'s line: what waited, how far each queue's fence came of
/// what was signalled on it, and what the submitting thread is doing.
fn hang_text(what: &str, done: [u64; 2], sent: [u64; 2], submitting: &str) -> String {
    format!(
        "not responding: {what} has waited 10 s for the card: graphics queue at fence {} of {}, compute queue at {} of \
         {}; {submitting}. The run continues. A later message reports when this wait ends.",
        done[0], sent[0], done[1], sent[1]
    )
}

/// [`say_answered`]'s line.
fn answered_text(what: &str, ms: u64) -> String {
    format!(
        "responding again: {what}'s wait for the card ended after {ms} ms. Frame progress is unconfirmed."
    )
}

#[cfg(test)]
#[test]
fn hang_text_says_both_queues() {
    let text = hang_text(
        "the relay",
        [10, 4],
        [12, 4],
        "the submitting thread is between submissions (of 0 lists) for 10.0 ms",
    );
    assert!(
        text.starts_with("not responding: the relay has waited 10 s for the card"),
        "{text}"
    );
    assert!(
        text.contains("graphics queue at fence 10 of 12, compute queue at 4 of 4"),
        "{text}"
    );
    assert!(text.contains("between submissions"), "{text}");
    let text = answered_text("the relay", 12_533);
    assert!(
        text.starts_with("responding again: the relay's wait for the card ended after 12533 ms"),
        "{text}"
    );
    // The launcher asks about a crash where the log's last lines have these words.
    for line in [
        hang_text("the relay", [0; 2], [0; 2], ""),
        answered_text("the relay", 1),
    ] {
        assert!(
            !line.contains("device removed")
                && !line.contains("unhandled exception")
                && !line.contains("panicked")
        );
    }
}

/// How the host device's making went ([`create`]): the time from the device to
/// the end of its making (queues, fences, the adapter's identity: a few ms),
/// and whether it was removed already at the end.
#[derive(Clone, Copy, Debug)]
struct DeviceMade {
    ms: u64,
    removed: bool,
}

static DEVICE_MADE: OnceLock<DeviceMade> = OnceLock::new();

/// When the host device was made ([`create`]), for how long after it a
/// removal came ([`start_note`]).
static DEVICE_MADE_AT: OnceLock<std::time::Instant> = OnceLock::new();

/// A making slower than this (ms) is said: 3002 ms on an RX 6600 whose
/// driver had not come back from a GPU failure of the run before (its
/// device removed before or at the first submission, 14 s after its making,
/// twice), 2.5 to 12.4 ms in the 44 other runs of the players' logs.
const SLOW_MAKING_MS: u64 = 1000;

/// A removal at the run's start counts as the start's only this soon (ms)
/// after the device's making: later, the run waited (a long first build of
/// pipelines) and the removal has another story.
const START_MS: u64 = 60_000;

/// What a start like that most likely is, and what to do. A guess from two
/// starts of one player: that a restart cures it is not shown.
const DRIVER_ADVICE: &str = "the graphics driver has most likely not come back from an earlier GPU failure (the crash \
                             before this run); restart the PC (or the graphics driver: Windows+Ctrl+Shift+B) before \
                             starting the game again";

/// What a removal of the host device says of the run's start: the device was
/// removed when it was made, or before or at the run's first submission
/// (`started`, the submissions started so far: [`STARTED`]), `since_ms` after
/// its making. Neither is this run's work: a list with nothing of the title's
/// in it does not hang a card in a millisecond. A driver that has not come
/// back from a GPU failure of an earlier run is the likely cause where the
/// making was slow too (one player's two starts after a failure in play:
/// both ended so, 43 s apart).
fn start_note(started: u64, made: Option<DeviceMade>, since_ms: u64) -> Option<String> {
    let made = made?;
    if made.removed {
        return Some(format!(
            "the host device was removed already when it was made, before this run gave the card any work: \
             {DRIVER_ADVICE}"
        ));
    }
    if started > 1 {
        return None;
    }
    let when = if started == 0 {
        "before this run's first submission"
    } else {
        "at this run's first submission"
    };
    let since = since_ms as f64 / 1000.0;
    if made.ms >= SLOW_MAKING_MS && since_ms <= START_MS {
        Some(format!(
            "the host device was removed {when}, {since:.1} s after it was made, and making it took {} ms (a few ms \
             where the driver is well): {DRIVER_ADVICE}",
            made.ms
        ))
    } else {
        Some(format!(
            "the host device was removed {when}, {since:.1} s after it was made (making it took {} ms)",
            made.ms
        ))
    }
}

#[cfg(test)]
#[test]
fn start_note_tells_a_driver_that_has_not_come_back() {
    let made = |ms, removed| Some(DeviceMade { ms, removed });
    // Removed when made: whatever was started since.
    let note = start_note(40, made(0, true), 5).unwrap();
    assert!(
        note.contains("removed already when it was made") && note.contains("restart the PC"),
        "{note}"
    );
    // The player's starts after a failure: 3002 ms to make, removed 14 s on, before or at the first submission.
    let note = start_note(1, made(3002, false), 14_355).unwrap();
    assert!(
        note.contains("at this run's first submission, 14.4 s after") && note.contains("3002 ms"),
        "{note}"
    );
    assert!(note.contains("restart the PC"), "{note}");
    let note = start_note(0, made(3002, false), 14_343).unwrap();
    assert!(
        note.contains("before this run's first submission") && note.contains("restart the PC"),
        "{note}"
    );
    // A slow making and a removal long after it (a first build of pipelines waited through): no advice.
    let note = start_note(0, made(3002, false), 600_000).unwrap();
    assert!(
        note.contains("600.0 s after it was made") && !note.contains("restart"),
        "{note}"
    );
    // Removed at the first submission after a quick making: said, with no advice.
    let note = start_note(0, made(4, false), 2_000).unwrap();
    assert!(
        note.contains("first submission") && !note.contains("restart"),
        "{note}"
    );
    // A removal in play says nothing of the start.
    assert_eq!(start_note(296_883, made(4, false), 9_000_000), None);
    assert_eq!(start_note(296_883, made(3002, false), 9_000_000), None);
    // No device made: nothing.
    assert_eq!(start_note(1, None, 0), None);
}

/// What the runtime prints with the diagnostics report, after the GPU side's
/// lines (`jaxe-hle`: the storage module's counts, the settings
/// manager's update), in the order they were added.
static ON_REPORT: Mutex<Vec<fn()>> = Mutex::new(Vec::new());

/// Adds to what the runtime prints with each diagnostics report.
pub fn on_report(report: fn()) {
    ON_REPORT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(report);
}

/// The controller reporter and optional import ledger both run in release builds.
static ON_EVERY_REPORT: Mutex<Vec<fn()>> = Mutex::new(Vec::new());

/// A hold on `object`, whichever of its interfaces names it: every interface begins with
/// `IUnknown`'s methods, so nothing is asked of the object but to count one holder more.
fn held(object: &impl Interface) -> windows::core::IUnknown {
    let raw = object.as_raw();
    // SAFETY: a live interface, whose table begins with `IUnknown`'s.
    let unknown = unsafe { windows::core::IUnknown::from_raw_borrowed(&raw) };
    unknown.expect("an interface is never null").clone()
}

/// Recording and submission hot-path fast paths (`JAXE_DRAW_FAST=0` turns
/// them off): calls cached `HostList::list7` directly instead of
/// per-draw COM `QueryInterface` casts, combines pipeline+root keeps under
/// one lock, and reuses the per-submission `sent_objects` set.
#[inline]
pub(crate) fn draw_fast() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(
        &ON,
        "JAXE_DRAW_FAST",
        "cached list7 calls, paired keeps and a reused submit set",
    )
}

/// Adds a periodic reporter in every build, in registration order.
pub fn on_every_report(report: fn()) {
    ON_EVERY_REPORT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(report);
}

fn run_every_report() {
    // Drop the lock before callbacks, as for diagnostics-only reports.
    let reports = ON_EVERY_REPORT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for report in reports {
        report();
    }
}

#[test]
fn import_and_input_reporters_both_run_on_each_report() {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static IMPORTS: AtomicU32 = AtomicU32::new(0);
    static INPUT: AtomicU32 = AtomicU32::new(0);
    on_every_report(|| {
        IMPORTS.fetch_add(1, Relaxed);
    });
    on_every_report(|| {
        INPUT.fetch_add(1, Relaxed);
    });
    for expected in 1..=2 {
        run_every_report();
        assert_eq!(IMPORTS.load(Relaxed), expected);
        assert_eq!(INPUT.load(Relaxed), expected);
    }
}

/// What each of the layer's threads that does a frame's work beside the
/// title's threads calls first (`jaxe-hle`'s placement: binds it where
/// the title's threads run).
static ON_FRAME_THREAD: OnceLock<fn()> = OnceLock::new();

/// Sets what each of the layer's frame threads calls first.
pub fn on_frame_thread(start: fn()) {
    let _ = ON_FRAME_THREAD.set(start);
}

/// Called first by each of the layer's frame threads: the relay, its
/// helper and the lander, the memory value watcher, the shadow refresh
/// workers, the texture thread, the frame pacer. The layer's other
/// threads (pipeline compiles, writers, watchers, the window) do not call
/// it.
pub(crate) fn frame_thread() {
    if let Some(start) = ON_FRAME_THREAD.get() {
        start();
    }
}

/// Ends the run on a host GPU failure: what failed, the removal reason and
/// the debug layer's first error, if any (`JAXE_D3D12_DEBUG=1` names
/// the command, on a D3D12 that has the layer).
pub(crate) fn fail(what: std::fmt::Arguments) -> ! {
    fail_with_reason(what, None)
}

/// Keep a removal reason the caller already obtained. A second query can
/// itself block in the runtime while Windows is reporting the failure.
fn fail_with_reason(what: std::fmt::Arguments, reason: Option<windows::core::Error>) -> ! {
    let mut text = what.to_string();
    let mut removed = false;
    if let Some(host) = host() {
        // SAFETY: a plain query.
        if let Some(e) = reason.or_else(|| unsafe { host.device.GetDeviceRemovedReason() }.err()) {
            removed = true;
            text.push_str(&format!("; device removed: {e}"));
            let (overlaps, nulls) = crate::draw::guard_totals();
            text.push_str(&format!(
                "; descriptor guard: sweep_overlaps={overlaps} refused_nulls={nulls}"
            ));
            if crate::indirect::mesh_probes_enabled() {
                let totals = MESH_GUARD.each_ref().map(|n| n.load(Ordering::Relaxed));
                for probe in &crate::mesh_report::PROBES {
                    text.push_str("; ");
                    text.push_str(&probe.summary(&totals));
                }
            }
            // A copy/upload/view thread can discover the removal before a
            // submitting thread does. Collect DRED here too, or that first
            // failure loses the fault address and command-list breadcrumbs.
            if dred_on() && !has_dred_report(&text) {
                text.push_str(&host.removal_data(&[]));
            }
            log_removal_context();
            // A device removed when it was made, or before or at the first submission: not this run's work.
            let since_ms = DEVICE_MADE_AT
                .get()
                .map_or(0, |at| at.elapsed().as_millis() as u64);
            if let Some(note) = start_note(
                STARTED.load(Ordering::Relaxed),
                DEVICE_MADE.get().copied(),
                since_ms,
            ) {
                text.push_str(&format!("; {note}"));
            }
        }
        // JAXE_SHADER_OPT bit 4096: whether the programs the failure names have its form.
        if let Some(note) = crate::minmax_watch::note(&format!("{text} {}", removal_context())) {
            text.push_str(&format!("; {note}"));
        }
        let current = host.log_messages();
        let first = host.first_validation_error.lock().unwrap_or_else(|e| e.into_inner());
        match first.as_ref() {
            Some(error) => {
                text.push_str(&format!("; first debug layer error this session: {error}"));
                if let Some(current) = current && !error.ends_with(&current) {
                    text.push_str(&format!("; debug layer at failure: {current}"));
                }
            }
            None if host.messages.is_none() => text.push_str(
                "; no debug layer messages (JAXE_D3D12_DEBUG=1, where the D3D12 has the layer; \
                 vkd3d-proton has none, and reports a fault in its own log with VKD3D_CONFIG=fault and \
                 VKD3D_DEBUG=err)",
            ),
            None => {}
        }
    }
    tracing::error!("{text}");
    // Compiled pipelines still queued for the disk are written first (they need no device): a crash otherwise lost
    // them, and every start after it compiled them again.
    crate::pipeline::save_pipeline_cache();
    // The card driver's dump of the fault, if Aftermath is on: written by
    // a thread of the driver's, which the end of the process would cut off.
    #[cfg(feature = "aftermath")]
    if removed {
        crate::aftermath::wait_dump();
    }
    // vkd3d-proton marks the device removed before it writes its fault
    // report (up to 5 s to see the loss, 1 s for the driver's report: its
    // `device.c`, `d3d12_device_report_fault`); ending the process at once
    // would cut the report off.
    if removed && let Some(config) = vkd3d_reports_faults() {
        tracing::error!(
            "device removal: the process ends in 6 s, after vkd3d-proton's fault report (VKD3D_CONFIG={config})"
        );
        std::thread::sleep(std::time::Duration::from_secs(6));
    }
    match ON_FAILURE.get() {
        Some(report) => report(&text),
        None => std::process::abort(),
    }
}

/// Whether the failure text already includes a DRED report from a submission path.
fn has_dred_report(text: &str) -> bool {
    [
        "; page fault",
        "; breadcrumbs",
        "; no device-removed data",
        "; no breadcrumbs",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

#[cfg(test)]
#[test]
fn failure_text_detects_existing_dred_report() {
    for report in [
        "; page fault at 0x1234",
        "; breadcrumbs (done/count, list) []",
        "; no device-removed data from this D3D12",
        "; no breadcrumbs (0x887A0004)",
    ] {
        assert!(has_dred_report(report), "{report}");
    }
    assert!(!has_dred_report(
        "host GPU device removed after a submission"
    ));
}

/// `VKD3D_CONFIG`, if it asks vkd3d-proton for its fault report or its
/// breadcrumbs (`fault`, `breadcrumbs`, `breadcrumbs_sync`,
/// `breadcrumbs_trace`: whole names between commas or semicolons, as it
/// reads them).
fn vkd3d_reports_faults() -> Option<String> {
    let config = std::env::var("VKD3D_CONFIG").ok()?;
    config
        .split([',', ';'])
        .any(|o| {
            o == "fault"
                || o == "breadcrumbs"
                || o == "breadcrumbs_sync"
                || o == "breadcrumbs_trace"
        })
        .then_some(config)
}

/// Probes and optional upscalers can decline to run without a host.
pub(crate) fn host() -> Option<&'static Host> {
    host_result().ok()
}

/// Play must stop before starting a title thread if all adapters failed.
/// An optional upscaler may already have tried to initialize the same host.
pub fn require_gameplay_device() -> Result<(), &'static str> {
    host_result().map(|_| ())
}

fn host_result() -> Result<&'static Host, &'static str> {
    static HOST: OnceLock<Result<Host, String>> = OnceLock::new();
    initialize_host(&HOST, create)
}

fn initialize_host<T>(
    slot: &OnceLock<Result<T, String>>,
    create: impl FnOnce() -> windows::core::Result<T>,
) -> Result<&T, &str> {
    slot.get_or_init(|| {
        create().map_err(|e| {
            tracing::error!(error = %e, "host device: no D3D12 device; command lists will not run");
            let code = e.code().0 as u32;
            match code {
                0x887a_0004 if e.message() == MISSING_BARRIERS => {
                    "Jaxe requires D3D12 enhanced barriers (0x887A0004).".into()
                }
                0x887a_0004 if e.message() == SOFTWARE_ONLY => SOFTWARE_ONLY.into(),
                _ => format!("Jaxe could not initialize Direct3D 12 (0x{code:08X})."),
            }
        })
    })
    .as_ref()
    .map_err(String::as_str)
}

fn create() -> windows::core::Result<Host> {
    // Before the device: vkd3d-proton reads its options when it is made.
    crate::pipeline::prepare_host();
    // And PIX's capture libraries hook its making.
    crate::pix::load();
    // And NVIDIA's Aftermath takes no device made before it was enabled.
    #[cfg(feature = "aftermath")]
    crate::aftermath::enable();
    // SAFETY: plain D3D12 object creation with valid descriptions.
    unsafe {
        // The debug layer under its switch, in every build: a fault that
        // shows only at a release build's frame times is looked for there.
        let debug = std::env::var_os("JAXE_D3D12_DEBUG").is_some();
        if debug {
            let mut layer: Option<ID3D12Debug> = None;
            match D3D12GetDebugInterface(&mut layer) {
                Ok(()) => layer.iter().for_each(|l| l.EnableDebugLayer()),
                Err(e) => {
                    tracing::warn!(error = %e, "D3D12 debug layer: not available (JAXE_D3D12_DEBUG)")
                }
            }
            // GPU-based validation (`JAXE_D3D12_GBV`): out-of-range
            // descriptor heap indices and the like become messages naming
            // the command instead of page faults. Without state tracking
            // (directly indexed textures are not transitioned).
            if std::env::var_os("JAXE_D3D12_GBV").is_some()
                && let Some(l) = &layer
            {
                if let Ok(d1) = l.cast::<ID3D12Debug1>() {
                    d1.SetEnableGPUBasedValidation(true);
                }
                if let Ok(d2) = l.cast::<ID3D12Debug2>() {
                    d2.SetGPUBasedValidationFlags(
                        D3D12_GPU_BASED_VALIDATION_FLAGS_DISABLE_STATE_TRACKING,
                    );
                }
                tracing::debug!("D3D12 debug layer: GPU-based validation on (JAXE_D3D12_GBV)");
            }
        }
        // Device-removed data (the command that faulted, the faulting
        // address), read when the device is removed.
        if dred_on() {
            let mut dred: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
            if D3D12GetDebugInterface(&mut dred).is_ok()
                && let Some(dred) = dred
            {
                dred.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                dred.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            }
        }
        // The high-performance adapter with enhanced barriers (#852).
        let (device, dynamic_depth_bias, legacy, rdna1) = select_host_device()?;
        // A hardware probe and normal Play must never force the fallback.
        // An explicitly requested drive in a bench build exercises the same
        // initialization as Auto on a device missing enhanced barriers.
        #[cfg(any(test, feature = "bench"))]
        let (dynamic_depth_bias, legacy) = if force_polaris_drive(
            std::env::var("JAXE_SMOKE_POLARIS").ok().as_deref(),
            std::env::var("JAXE_DRIVE_BENCH").ok().as_deref(),
            std::env::var("JAXE_POLARIS_AUTO").ok().as_deref(),
        ) {
            tracing::warn!("Forcing Polaris renderer for the benchmark drive");
            (false, true)
        } else {
            (dynamic_depth_bias, legacy)
        };
        if legacy {
            crate::barriers::legacy::enable(&device);
            if rdna1.is_none() {
                jaxe_shader::emit::set_polaris();
                tracing::warn!("Polaris experimental legacy D3D12 barriers selected");
            }
        }
        if let Some(profile) = rdna1 {
            if !legacy {
                crate::barriers::legacy::probe_raster(&device);
            }
            profile.apply(legacy);
        }
        // The rest of the making takes a few ms where the driver is well ([`DeviceMade`]).
        let making = std::time::Instant::now();
        let _ = DEVICE_MADE_AT.set(making);
        // A device that is removed already: the calls below may fail on it, and then no host is made and no
        // failure reported (the run goes on with nothing drawn), so it is said here.
        if device.GetDeviceRemovedReason().is_err() {
            let _ = DEVICE_MADE.set(DeviceMade {
                ms: 0,
                removed: true,
            });
            tracing::error!(
                "host device: removed already when it was made, before this run gave the card any work: {DRIVER_ADVICE}"
            );
        }
        #[cfg(feature = "aftermath")]
        crate::aftermath::initialize(&device);
        // The runtime's background work (the driver compiling shaders again
        // on the "D3D Background Thread"s, for minutes after pipelines were
        // made or loaded) is left as it is: while those threads ran, the
        // same shot took 1,000-1,200 ms a frame, and 830-950 ms from the
        // moment they stopped (one run), but whether
        // the card is slower with the shaders it then keeps is not known.
        // `JAXE_D3D12_BACKGROUND=0` turns that work off (A/B switch).
        if std::env::var("JAXE_D3D12_BACKGROUND").is_ok_and(|v| v.trim() == "0") {
            let done = device.cast::<ID3D12Device6>().and_then(|d6| {
                d6.SetBackgroundProcessingMode(
                    D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_BACKGROUND_WORK,
                    D3D12_MEASUREMENTS_ACTION_KEEP_ALL,
                    None,
                    None,
                )
            });
            tracing::info!(ok = done.is_ok(), "host device: driver background work off (JAXE_D3D12_BACKGROUND=0)");
        }
        // `JAXE_D3D_BG_IDLE=1` keeps that work, at idle priority.
        crate::bgidle::start();
        // the widest wave the GPU runs: 32 (NVIDIA) gets console wave64 compute programs whose
        // cross-lane code stays in 32-lane halves translated for waves of 32
        let mut o1 = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        // Whether the card's wave widths are known: the RDNA detection needs them.
        let mut wave_widths_known = false;
        if device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS1,
                (&raw mut o1).cast(),
                size_of_val(&o1) as u32,
            )
            .is_ok()
        {
            wave_widths_known = true;
            crate::prof::init();
            tracing::info!(
                min = o1.WaveLaneCountMin,
                max = o1.WaveLaneCountMax,
                "host device: wave lanes"
            );
            // The widest wave the card runs, unless `JAXE_HOST_MAX_WAVE` (32 or 64, a width the
            // card supports) picks another: 32 on a card of 32 and 64 (AMD RDNA) translates with
            // the forms tested on NVIDIA. (A black picture on AMD was the view
            // heap's size, `descriptor::host::probe_view_limit`, not this.)
            let max = std::env::var("JAXE_HOST_MAX_WAVE")
                .ok()
                .and_then(|v| v.trim().parse::<u32>().ok())
                .filter(|&n| {
                    n >= o1.WaveLaneCountMin && n <= o1.WaveLaneCountMax && n.is_power_of_two()
                })
                .unwrap_or(o1.WaveLaneCountMax);
            tracing::info!(
                lanes = max,
                "host device: shaders translated for waves of this many lanes"
            );
            jaxe_shader::emit::set_host_max_wave(max);
        }
        // Native 16-bit operations, for the translator's rounding of 16-bit float
        // results where `JAXE_SHADER_OPT` asks for it (`jaxe_shader::emit::OPT_NATIVE_F16`).
        let mut o4 = D3D12_FEATURE_DATA_D3D12_OPTIONS4::default();
        let native16 = !legacy
            && device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS4,
                    (&raw mut o4).cast(),
                    size_of_val(&o4) as u32,
                )
                .is_ok()
            && o4.Native16BitShaderOpsSupported.as_bool();
        jaxe_shader::emit::set_host_native_16bit(native16);
        tracing::info!(
            native16,
            asked = jaxe_shader::emit::shader_opt() & jaxe_shader::emit::OPT_NATIVE_F16 != 0,
            "host device: native 16-bit operations; 16-bit float results rounded by the card where asked (JAXE_SHADER_OPT bit 128)"
        );
        let messages = debug
            .then(|| device.cast::<ID3D12InfoQueue>().ok())
            .flatten();
        if messages.is_some() {
            tracing::info!("D3D12 debug layer active (ID3D12InfoQueue)");
        }
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            ..Default::default()
        })?;
        let compute: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
            Type: crate::queues::compute_type(),
            ..Default::default()
        })?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let compute_fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        // The debug layer names a queue in its messages (a resource written
        // while another queue reads it), instead of an unnamed address.
        if messages.is_some() {
            // SAFETY: our own queues, just made; the strings outlive the call.
            let _ = queue.SetName(windows::core::w!("jaxe graphics queue"));
            let _ = compute.SetName(windows::core::w!("jaxe compute queue"));
        }
        let copy_fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let tiles_fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let event = CreateEventW(None, false, false, None)?;
        let rtv_size = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
        let adapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|factory| factory.EnumAdapterByLuid::<IDXGIAdapter3>(device.GetAdapterLuid()))
            .ok();
        // AMD (VendorId 0x1002): the AMD-only translation workarounds (BVH builder
        // atomic UAV fences, `jaxe_shader::emit::bvh_fences_enabled`); NVIDIA unaffected.
        let is_amd = adapter
            .as_ref()
            .and_then(|a| a.GetDesc1().ok())
            .is_some_and(|d| d.VendorId == 0x1002);
        jaxe_shader::emit::set_host_amd(is_amd);
        tracing::info!(
            radeon_guard = is_amd,
            "descriptor guard build: deferred freed views and typed heap loads"
        );
        // The RX 6000 guard below can supersede these fallback policies.
        if let Some(programs) = jaxe_shader::emit::no_live_quads_key() {
            tracing::info!(
                programs,
                "shader translation: immediate discard candidates (JAXE_NO_LIVE_QUADS, after live lane and continuation overrides)"
            );
        }
        if let Some(programs) = jaxe_shader::emit::kills_go_on_key() {
            tracing::info!(
                programs,
                "shader translation: pixel programs continuing after discard (JAXE_KILLS_GO_ON, after live lane overrides)"
            );
        }
        let unread = jaxe_shader::emit::no_live_quads_unread();
        if !unread.is_empty() {
            tracing::warn!(
                ?unread,
                "JAXE_NO_LIVE_QUADS: entries that are no 16-digit shader hash (nor all); the value is read as unset unless all is in it"
            );
        }
        // RDNA: an AMD card running waves of both 32 and 64 lanes (GCN runs 64 only). The card's own
        // float instructions give the console's results there (v_max_f32 keeps the order of -0 and
        // +0), so the shaders are translated with them.
        let rdna = (!legacy || rdna1.is_some())
            && is_amd
            && wave_widths_known
            && o1.WaveLaneCountMin == 32
            && o1.WaveLaneCountMax == 64;
        jaxe_shader::emit::set_host_rdna(rdna);
        if rdna {
            tracing::info!(
                forms = format_args!("{:#x}", jaxe_shader::emit::rdna_float()),
                "host device: AMD RDNA float forms {:#x} of 0xf (JAXE_RDNA_FLOAT; 0xd = the exact ones, the default)",
                jaxe_shader::emit::rdna_float()
            );
        }
        // AMD RDNA 2 under Windows, by what its driver lacks: byte offset views
        // (`D3D12_OPTIONS22.CreateByteOffsetViewsSupported`, see `crate::byteviews`).
        let rdna2 = is_amd && !legacy && rdna1.is_none() && {
            let mut options = [0i32; 4];
            device
                .CheckFeatureSupport(
                    D3D12_FEATURE(65),
                    options.as_mut_ptr().cast(),
                    size_of_val(&options) as u32,
                )
                .is_err()
                || options[1] == 0
        };
        jaxe_shader::emit::set_host_rdna2(rdna2);
        let desc = adapter.as_ref().and_then(|a| a.GetDesc1().ok());
        let (vendor, device_id) = desc.as_ref().map_or((0, 0), |d| (d.VendorId, d.DeviceId));
        crate::rt::adapter(vendor, device_id);
        crate::shader_replace::set_ray_binning_adapter(vendor, device_id);
        let bytes = desc.as_ref().map_or(0, |d| d.DedicatedVideoMemory as u64);
        let discrete = discrete_device(&device);
        crate::cardmem::auto::init(bytes, discrete);
        let rx_name = desc.map(|d| String::from_utf16_lossy(&d.Description)).unwrap_or_default();
        crate::cardmem::radeon::init(vendor, device_id, discrete, &rx_name);
        jaxe_shader::emit::set_rx6000_gather_opt(crate::cardmem::radeon::options().gather_opt);
        jaxe_shader::emit::set_host_rdna3(device_id, &rx_name);
        let rx6000 = crate::cardmem::rx6000::init(&rx_name, is_amd);
        jaxe_shader::emit::set_host_rx6000(
            crate::rt::navi2x(vendor, device_id)
                || (is_amd && crate::cardmem::rx6000::matches_card(&rx_name)),
        );
        tracing::info!(
            radeon = is_amd,
            "descriptor guard: per-heap synchronization and null fallback enabled"
        );
        crate::draw::vrs::init(&device, rx6000);
        // A driver that has not come back from a GPU failure of an earlier run
        // gives a device that is removed, or that takes seconds to make and is
        // removed at the first submission ([`start_note`]).
        let made = DeviceMade {
            ms: making.elapsed().as_millis() as u64,
            removed: device.GetDeviceRemovedReason().is_err(),
        };
        // (not said twice of a device that was removed from the first)
        if DEVICE_MADE.set(made).is_ok() && (made.removed || made.ms >= SLOW_MAKING_MS) {
            tracing::warn!(
                ms = made.ms,
                removed = made.removed,
                "host device: removed already, or slow to make: the graphics driver may not have come back from an \
                 earlier GPU failure (restart the PC if the run ends at once)"
            );
        }
        if is_amd {
            crate::lighting::startup(rdna2);
            tracing::info!(
                bvh_fences = jaxe_shader::emit::bvh_fences_enabled(),
                rdna2,
                heap_first_lane = jaxe_shader::emit::heap_first_lane(),
                rx6000_live_lanes = jaxe_shader::emit::rx6000_live_lanes(),
                pixel_guard = jaxe_shader::emit::guard_pixel_lanes(),
                heap_nonuniform = ?jaxe_shader::emit::heap_nonuniform_programs()
                    .iter()
                    .map(|h| format!("{h:016x}"))
                    .collect::<Vec<_>>(),
                "host device: AMD GPU detected (AMD workarounds active; NVIDIA unaffected); RDNA 2 (no byte offset views): heap indices read as one value for the wave (JAXE_HEAP_FIRST_LANE)"
            );
        }
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
        let immediate_writes = if device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS3,
                (&raw mut options).cast(),
                size_of_val(&options) as u32,
            )
            .is_ok()
        {
            options.WriteBufferImmediateSupportFlags
        } else {
            D3D12_COMMAND_LIST_SUPPORT_FLAGS(0)
        };
        tracing::info!(
            dynamic_depth_bias,
            write_buffer_immediate = immediate_writes.0,
            "host device: D3D12 device made"
        );
        let direct_uploads = is_amd && std::env::var("JAXE_DIRECT_UPLOADS").as_deref() == Ok("1");
        let copy_queue = if direct_uploads {
            tracing::info!(
                "AMD uploads: shared graphics timeline, compute ordered by submission fences"
            );
            queue.clone()
        } else {
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COPY,
                ..Default::default()
            })?
        };
        Ok(Host {
            dynamic_depth_bias,
            immediate_writes,
            device,
            queues: [queue, compute],
            fences: [fence, compute_fence],
            submitted: Mutex::new([0; 2]),
            signalled: [const { std::sync::atomic::AtomicU64::new(0) }; 2],
            waited: Mutex::new([0; 2]),
            ordered: [const { std::sync::atomic::AtomicU64::new(0) }; 2],
            sends_made: std::sync::atomic::AtomicBool::new(false),
            sends_at: std::sync::atomic::AtomicU64::new(0),
            direct_uploads,
            copy_queue,
            copy_fence,
            copy_sent: std::sync::atomic::AtomicU64::new(0),
            copy_waited: Mutex::new([0; 2]),
            tiles_fence,
            tiles_sent: std::sync::atomic::AtomicU64::new(0),
            tiles_waited: std::sync::atomic::AtomicU64::new(0),
            event,
            rtv_size,
            messages,
            first_validation_error: Mutex::default(),
            presenter: Mutex::new(None),
            adapter,
        })
    }
}

const SOFTWARE_ONLY: &str = "no compatible hardware adapter selected; D3D12 returned a software adapter. Check that the GPU and its display driver are enabled";

/// DXGI's primary Basic Render Driver can have outputs and no SOFTWARE flag.
/// https://learn.microsoft.com/windows/win32/direct3ddxgi/d3d10-graphics-programming-guide-dxgi
fn software_adapter(desc: &DXGI_ADAPTER_DESC1) -> bool {
    desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
        || (desc.VendorId, desc.DeviceId) == (0x1414, 0x008c)
        || desc
            .Description
            .iter()
            .copied()
            .take_while(|&ch| ch != 0)
            .eq("Microsoft Basic Render Driver".encode_utf16())
}

/// Check the actual device when Windows chose the adapter, the requested
/// descriptor was unavailable or the returned device has a different LUID.
fn check_hardware_device(
    device: &ID3D12Device,
    requested: Option<&DXGI_ADAPTER_DESC1>,
) -> windows::core::Result<()> {
    // SAFETY: the live device owns this adapter identifier.
    let luid = unsafe { device.GetAdapterLuid() };
    if requested.is_some_and(|d| {
        d.AdapterLuid.LowPart == luid.LowPart && d.AdapterLuid.HighPart == luid.HighPart
    }) {
        return Ok(());
    }
    // SAFETY: read-only lookup of the adapter behind this device.
    let actual = unsafe {
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
            .EnumAdapterByLuid::<IDXGIAdapter1>(luid)?
            .GetDesc1()?
    };
    tracing::info!(
        vendor = format_args!("{:#06x}", actual.VendorId),
        device = format_args!("{:#06x}", actual.DeviceId),
        flags = actual.Flags,
        "host device: resolved D3D12 adapter"
    );
    if software_adapter(&actual) {
        return Err(windows::core::Error::new(DXGI_ERROR_UNSUPPORTED, SOFTWARE_ONLY));
    }
    Ok(())
}

#[test]
fn basic_render_driver_without_software_flag_is_skipped_before_hardware() {
    fn adapter(name: &str, vendor: u32, device: u32, flags: u32) -> DXGI_ADAPTER_DESC1 {
        let mut desc = DXGI_ADAPTER_DESC1 {
            VendorId: vendor,
            DeviceId: device,
            Flags: flags,
            ..Default::default()
        };
        for (out, ch) in desc.Description.iter_mut().zip(name.encode_utf16()) {
            *out = ch;
        }
        desc
    }
    let basic = adapter("Microsoft Basic Render Driver", 0x1414, 0x8c, 0);
    let flagged = adapter("Software", 0, 0, DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32);
    let radeon = adapter("AMD Radeon RX 6700 XT", 0x1002, 0x73df, 0);
    let adapters = [flagged, basic, radeon];
    assert_eq!(adapters.iter().position(|d| !software_adapter(d)), Some(2));
    assert!(adapters[..2].iter().all(software_adapter));
    assert!(software_adapter(&adapter("Microsoft Basic Render Driver", 0, 0, 0)));
    assert!(software_adapter(&adapter("Localized name", 0x1414, 0x8c, 0)));
    assert!(!software_adapter(&adapter("Integrated graphics", 0x8086, 0x8c, 0)));
    assert!(!software_adapter(&adapter("Other adapter", 0x1414, 0x1234, 0)));
}

#[test]
#[ignore = "requires Windows WARP and D3D12 hardware, no rendering"]
fn fallback_checks_the_device_luid_and_rejects_warp() -> windows::core::Result<()> {
    // SAFETY: create both devices without queues, resource allocations or submissions.
    let (hardware, warp) = unsafe {
        let (hardware, _) = create_host_device()?;
        let adapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
            .EnumWarpAdapter::<IDXGIAdapter1>()?;
        let mut warp: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut warp)?;
        (hardware, warp.unwrap())
    };
    check_hardware_device(&hardware, None)?;
    let err = check_hardware_device(&warp, None).unwrap_err();
    assert_eq!(err.code(), DXGI_ERROR_UNSUPPORTED);
    assert!(err.message().contains(SOFTWARE_ONLY));
    Ok(())
}

/// Selects the first high-performance hardware D3D12 adapter that supports
/// enhanced barriers (`#852`), so hybrid-GPU laptops do not stall on an iGPU
/// that lacks `D3D12_OPTIONS12.EnhancedBarriersSupported`. Falls back to the
/// default adapter if `IDXGIFactory6` enumeration yields none.
pub(crate) unsafe fn create_host_device() -> windows::core::Result<(ID3D12Device, bool)> {
    unsafe { select_host_device() }.map(|(device, bias, _, _)| (device, bias))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Route {
    Native(bool),
    Fallback,
    Reject,
}

#[cfg(any(test, feature = "bench"))]
fn force_polaris_drive(force: Option<&str>, drive: Option<&str>, auto: Option<&str>) -> bool {
    force == Some("1") && drive == Some("1") && !matches!(auto, Some("0" | "off"))
}

#[test]
fn polaris_smoke_requires_an_explicit_drive_and_respects_opt_out() {
    assert!(force_polaris_drive(Some("1"), Some("1"), Some("1")));
    assert!(!force_polaris_drive(None, Some("1"), Some("1")));
    assert!(!force_polaris_drive(Some("1"), None, Some("1")));
    assert!(!force_polaris_drive(Some("1"), Some("1"), Some("0")));
    assert!(!force_polaris_drive(Some("1"), Some("1"), Some("off")));
}

mod rdna1;

fn adapter_route(
    vendor: u32,
    name: &str,
    result: &windows::core::Result<bool>,
    allow: bool,
) -> Route {
    renderer_route(result, allow && polaris(vendor, name))
}

fn renderer_route(result: &windows::core::Result<bool>, fallback: bool) -> Route {
    match result {
        Ok(bias) => Route::Native(*bias),
        Err(e)
            if fallback && e.code() == DXGI_ERROR_UNSUPPORTED
                && e.message() == MISSING_BARRIERS =>
        {
            Route::Fallback
        }
        Err(_) => Route::Reject,
    }
}

fn legacy_list_available(device: &ID3D12Device) -> bool {
    crate::allocators::closed_list(crate::allocators::DIRECT, device)
        .and_then(|list| list.cast::<ID3D12GraphicsCommandList7>())
        .is_ok()
}

#[test]
fn rx5000_uses_legacy_only_for_explicitly_missing_barriers() {
    let absent = check_barrier_support(Ok(false)).map(|_| false);
    let failed = Err(windows::core::Error::new(DXGI_ERROR_UNSUPPORTED, "probe failed"));
    assert_eq!(renderer_route(&absent, true), Route::Fallback);
    assert_eq!(renderer_route(&absent, false), Route::Reject);
    assert_eq!(renderer_route(&failed, true), Route::Reject);
    assert_eq!(renderer_route(&Ok(false), true), Route::Native(false));
    assert_eq!(renderer_route(&Ok(true), true), Route::Native(true));
}

#[test]
fn polaris_requires_explicit_feature_absence_and_never_preempts_native() {
    let absent = check_barrier_support(Ok(false)).map(|_| false);
    let failed = Err(windows::core::Error::new(
        DXGI_ERROR_UNSUPPORTED,
        "query failed",
    ));
    let old = "AMD Radeon RX 580 2048SP";
    assert_eq!(adapter_route(0x1002, old, &absent, true), Route::Fallback);
    assert_eq!(adapter_route(0x1002, old, &absent, false), Route::Reject);
    assert_eq!(adapter_route(0x1002, old, &failed, true), Route::Reject);
    for card in ["RX 6700 XT", "RX 7900 XT", "RX 9070 XT"] {
        assert_eq!(adapter_route(0x1002, card, &absent, true), Route::Reject);
        assert_eq!(
            adapter_route(0x1002, card, &Ok(true), true),
            Route::Native(true)
        );
    }
}

fn polaris(vendor: u32, name: &str) -> bool {
    if vendor != 0x1002 {
        return false;
    }
    let name = name.to_ascii_uppercase();
    let Some((_, model)) = name.split_once("RX") else {
        return false;
    };
    let model = model.split_ascii_whitespace().next().unwrap_or("");
    // The RX 550 driver also advertises "Radeon RX550/550 Series".
    // Keep unrelated slash-delimited strings out of the legacy route.
    if model == "550/550" {
        return true;
    }
    let digits = model.strip_suffix(['X', 'D', 'M']).unwrap_or(model);
    matches!(digits.as_bytes(), [b'4' | b'5', b'5'..=b'9', b'0'])
}

#[test]
fn polaris_combined_rx550_name_respects_barrier_support_and_opt_out() {
    let absent = check_barrier_support(Ok(false)).map(|_| false);
    let name = "Radeon RX550/550 Series";
    assert_eq!(adapter_route(0x1002, name, &absent, true), Route::Fallback);
    assert_eq!(adapter_route(0x1002, name, &absent, false), Route::Reject);
    assert_eq!(adapter_route(0x10de, name, &absent, true), Route::Reject);
    assert_eq!(adapter_route(0x1002, name, &Ok(true), true), Route::Native(true));
    for other in ["RX550/5500", "RX550/560", "RX5500/5500", "RX550/550/550"] {
        assert_eq!(adapter_route(0x1002, other, &absent, true), Route::Reject);
    }
}

#[test]
fn polaris_auto_excludes_newer_and_non_amd_cards() {
    for name in ["RX 480", "AMD Radeon RX 580 2048SP", "RX590 GME", "RX 560X"] {
        assert!(polaris(0x1002, name));
        assert!(!polaris(0x10de, name));
    }
    for name in [
        "RX 5500 XT",
        "RX 5700",
        "RX 6800",
        "RX 7900 XT",
        "RX 9070 XT",
        "Vega 56",
    ] {
        assert!(!polaris(0x1002, name));
    }
}

// Probe and Play share preference order. Only Play publishes the chosen backend.
unsafe fn select_host_device() -> windows::core::Result<(ID3D12Device, bool, bool, Option<rdna1::Profile>)> {
    let mut fallback = None;
    let allow_legacy = !matches!(
        std::env::var("JAXE_POLARIS_AUTO").as_deref(),
        Ok("0" | "off")
    );
    let mut last_err: Option<windows::core::Error> = None;
    if let Ok(factory) =
        unsafe { CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) }
    {
        let mut idx = 0u32;
        while let Ok(adapter) = unsafe {
            factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                idx,
                DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            )
        } {
            idx += 1;
            let desc = unsafe { adapter.GetDesc1() }.ok();
            if let Some(d) = desc.as_ref() {
                let software = software_adapter(d);
                tracing::info!(
                    idx,
                    vendor = format_args!("{:#06x}", d.VendorId),
                    device = format_args!("{:#06x}", d.DeviceId),
                    flags = d.Flags,
                    software,
                    "host device: enumerated adapter"
                );
                if software {
                    // If the default-device call also fails, retain the
                    // hardware error when there was a physical candidate.
                    last_err.get_or_insert_with(|| {
                        windows::core::Error::new(DXGI_ERROR_UNSUPPORTED, SOFTWARE_ONLY)
                    });
                    continue;
                }
            }
            let name = desc
                .as_ref()
                .map(|d| {
                    let end = d
                        .Description
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(d.Description.len());
                    String::from_utf16_lossy(&d.Description[..end])
                })
                .unwrap_or_else(|| format!("adapter #{idx}"));
            let vendor = desc.as_ref().map_or(0, |d| d.VendorId);
            let vram_mb = desc.as_ref().map_or(0, |d| d.DedicatedVideoMemory >> 20);
            let mut candidate: Option<ID3D12Device> = None;
            let created =
                unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut candidate) }
                    .and_then(|()| candidate.ok_or_else(windows::core::Error::empty))
                    .and_then(|dev| {
                        check_hardware_device(&dev, desc.as_ref())?;
                        Ok(dev)
                    });
            match created {
                Ok(dev) => {
                    let result = enhanced_barriers(&dev);
                    let profile = desc.as_ref().and_then(|d| rdna1::probe(&dev, d, &name));
                    let route = if profile.is_some() {
                        renderer_route(&result, true)
                    } else {
                        adapter_route(vendor, &name, &result, allow_legacy)
                    };
                    if let Route::Native(bias) = route {
                        tracing::info!(adapter = %name, vendor = format_args!("{vendor:#06x}"),
                            vram_mb, "host device: selected high-performance adapter");
                        return Ok((dev, bias, false, profile));
                    }
                    if route == Route::Fallback
                        && fallback.is_none()
                        && desc.as_ref().is_some_and(|d| {
                            let luid = unsafe { dev.GetAdapterLuid() };
                            d.AdapterLuid.LowPart == luid.LowPart
                                && d.AdapterLuid.HighPart == luid.HighPart
                        })
                        && legacy_list_available(&dev)
                    {
                        tracing::info!(adapter = %name, "host device: holding legacy fallback");
                        fallback = Some((dev, profile));
                        continue;
                    }
                    let e = result.unwrap_err();
                    tracing::info!(adapter = %name, vendor = format_args!("{vendor:#06x}"),
                        vram_mb, error = %e, "host device: skipping adapter without enhanced barriers");
                    last_err = Some(e);
                }
                Err(e) => {
                    tracing::info!(
                        adapter = %name,
                        vendor = format_args!("{vendor:#06x}"),
                        vram_mb,
                        error = %e,
                        "host device: skipping adapter (device creation or validation failed)"
                    );
                    last_err = Some(e);
                }
            }
        }
    }
    if let Some((device, profile)) = fallback {
        return Ok((device, false, true, profile));
    }
    let mut device: Option<ID3D12Device> = None;
    unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }
        .map_err(|e| last_err.clone().unwrap_or(e))?;
    let device =
        device.ok_or_else(|| last_err.clone().unwrap_or_else(windows::core::Error::empty))?;
    check_hardware_device(&device, None)?;
    // The fallback is real hardware. Its feature check is more specific
    // than a previous adapter's failure (possibly even a software device).
    let result = enhanced_barriers(&device);
    let mut profile = None;
    // Factory6 enumeration may be unavailable on older Windows builds.
    let desc = unsafe {
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter1>(device.GetAdapterLuid()))
            .and_then(|a| a.GetDesc1())
    };
    if let Ok(desc) = desc {
        let name = String::from_utf16_lossy(&desc.Description);
        let name = name.trim_end_matches(char::from(0));
        profile = rdna1::probe(&device, &desc, name);
        if renderer_route(&result, profile.is_some() || (allow_legacy && polaris(desc.VendorId, name))) == Route::Fallback
            && legacy_list_available(&device)
        {
            return Ok((device, false, true, profile));
        }
    }
    Ok((device, result?, false, profile))
}

const MISSING_BARRIERS: &str =
    "the host device has no D3D12 enhanced barriers (D3D12_OPTIONS12.EnhancedBarriersSupported), which the layer requires";

fn check_barrier_support(query: windows::core::Result<bool>) -> windows::core::Result<()> {
    if query? {
        Ok(())
    } else {
        Err(windows::core::Error::new(
            DXGI_ERROR_UNSUPPORTED,
            MISSING_BARRIERS,
        ))
    }
}

#[test]
fn play_keeps_the_device_failure_seen_by_an_optional_upscaler() {
    let slot = OnceLock::new();
    assert!(initialize_host(&slot, || check_barrier_support(Ok(false))).ok().is_none());
    let play = initialize_host(&slot, || panic!("retried device creation"));
    assert_eq!(play, Err("Jaxe requires D3D12 enhanced barriers (0x887A0004)."));
}

#[test]
fn failed_query_and_software_device_keep_distinct_diagnoses() {
    for (reason, expected) in [
        ("query failed", "Jaxe could not initialize Direct3D 12 (0x887A0004)."),
        (SOFTWARE_ONLY, SOFTWARE_ONLY),
    ] {
        let err = windows::core::Error::new(DXGI_ERROR_UNSUPPORTED, reason);
        let slot = OnceLock::new();
        let play = initialize_host(&slot, || check_barrier_support(Err(err)));
        assert_eq!(play, Err(expected));
    }
}

#[test]
fn rejected_first_adapter_does_not_poison_a_supported_second_adapter() {
    let slot = OnceLock::new();
    let result = initialize_host(&slot, || {
        check_barrier_support(Ok(false)).or_else(|_| check_barrier_support(Ok(true)))
    });
    assert!(result.is_ok());
    assert!(initialize_host(&slot, || panic!("created a second device")).is_ok());
}

/// What the host device must have for the layer's barriers: D3D12 enhanced
/// barriers (`D3D12_OPTIONS12.EnhancedBarriersSupported`), and its lists as
/// `ID3D12GraphicsCommandList7`, whose `Barrier` records them. The title's
/// barrier groups and the layer's own waits go to the host as enhanced
/// barriers (`crate::barriers`), and a title texture's host texture is
/// made in the layout the title names, which `ID3D12Device10` takes. The
/// error names the missing one; a device without it is no host device.
fn enhanced_barriers(device: &ID3D12Device) -> windows::core::Result<bool> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
    // SAFETY: writes `options` of the given size.
    let query = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS12,
            (&raw mut options).cast(),
            size_of_val(&options) as u32,
        )
    };
    check_barrier_support(query.map(|()| options.EnhancedBarriersSupported.as_bool()))?;
    device.cast::<ID3D12Device10>().map_err(|e| {
        windows::core::Error::new(
            e.code(),
            "the host device is no ID3D12Device10 (D3D12 enhanced barriers: a texture made in a layout), which the \
             layer requires",
        )
    })?;
    let list = crate::allocators::closed_list(crate::allocators::DIRECT, device)?;
    list.cast::<ID3D12GraphicsCommandList7>()
        .map(drop)
        .map_err(|e| {
            windows::core::Error::new(
                e.code(),
                "the host device's command lists are no ID3D12GraphicsCommandList7 (D3D12 enhanced barriers), \
                 which the layer requires",
            )
        })?;
    let mut bias = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
    // SAFETY: the feature query writes the supplied structure of its exact size.
    let supported = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS16,
            (&raw mut bias).cast(),
            size_of_val(&bias) as u32,
        )
    };
    Ok(supported.is_ok()
        && bias.DynamicDepthBiasSupported.as_bool()
        && list.cast::<ID3D12GraphicsCommandList9>().is_ok())
}

/// Places of a list's `held_lately`.
const HELD_LATELY: usize = 8;

/// A host command list, recorded from allocators of the threads that open
/// it (`crate::allocators`).
pub(crate) struct HostList {
    legacy_buffers: Mutex<crate::barriers::legacy::Buffers>,
    pub(crate) stages: crate::barriers::Stages,
    pub(crate) cable_batch: crate::barriers::CableBatch,
    pub(crate) local_shadow: crate::local_shadow::OnList,
    pub(crate) list: ID3D12GraphicsCommandList,
    /// Its allocator kind (`crate::allocators`): a compute list where host
    /// queue COMPUTE is a compute queue and the list is for it; its
    /// prelude and list behind are of the same kind.
    pub(crate) kind: usize,
    /// The same list as `ID3D12GraphicsCommandList7`, for its `Barrier`
    /// (`crate::barriers`): cast once when the list is made.
    pub(crate) list7: ID3D12GraphicsCommandList7,
    /// The same list as `ID3D12GraphicsCommandList9`, for `RSSetDepthBias` on shared shadow PSOs.
    pub(crate) list9: Option<ID3D12GraphicsCommandList9>,
    /// Work for submission time, in recorded order.
    deferred: Mutex<Deferred>,
    /// Copies the list holds (`Deferred::copies_held`), each at the place
    /// its address falls on, 0 for none: [`HostList::hold_copy`] of one of
    /// them returns with no lock. Written with `deferred` locked, and
    /// emptied with it ([`HostList::clear`]), so a copy found here is held.
    held_lately: [std::sync::atomic::AtomicUsize; HELD_LATELY],
    /// Upload memory for data the list's draws make (expanded vertices),
    /// reused after a reset.
    scratch: Mutex<Scratch>,
    /// The title textures the list names, by host copy: by a use of a
    /// command of the title's ([`HostList::uses`]) or by a barrier of the
    /// title's ([`HostList::stated`]). The list moves none of them itself
    /// (`crate::barriers`): what it reads and writes is for the order
    /// between the host queues ([`Touch`]). Holding the copies keeps every
    /// texture the list names alive until it is reset, even if the title
    /// releases the resource first.
    named: Mutex<FastMap<usize, Named>>,
    /// The layouts the list's title barriers leave their textures in, in
    /// recorded order: host copy, subresource range, host layout. Applied
    /// to the textures when the list is submitted
    /// ([`HostList::layouts_submitted`]).
    entries: Mutex<Vec<(std::sync::Arc<crate::resource::HostTexture>, [u32; 6], u32)>>,
    /// The textures of the layer's own that the list has out of their
    /// resting state now, each with the state it is in
    /// ([`HostList::own_use`]): back there before the list closes.
    away: Mutex<Vec<(std::sync::Arc<crate::resource::HostTexture>, u32)>>,
    /// The twins of depth textures the list's commands name
    /// ([`HostList::holds_twin`]), by twin.
    twins: Mutex<FastMap<usize, std::sync::Arc<crate::resource::Twin>>>,
    /// The pass that draws a depth plane's twin into the plane was
    /// recorded and left the list with its own heap, graphics root
    /// signature, pipeline, target, viewport, scissor and topology
    /// ([`HostList::pass_state_left`]).
    pass_state: std::sync::atomic::AtomicBool,
    /// How often the last use of a texture the list names changed
    /// ([`HostList::uses_key`]), and how often to one that writes it
    /// ([`HostList::texture_writes`]).
    uses_changed: std::sync::atomic::AtomicU64,
    texture_writes: std::sync::atomic::AtomicU64,
    /// The list that runs just before this one with the fills done on the
    /// card ([`fill_late`]), made when the list first has such fills:
    /// most lists never have one.
    prelude: OnceLock<Option<ID3D12GraphicsCommandList>>,
    /// For `crate::copyback`: the list that runs behind the submission
    /// this list ends, copying the textures read through readback buffers
    /// that it wrote, made when it is first needed.
    behind: OnceLock<Option<ID3D12GraphicsCommandList>>,
    /// The leases of the allocators the list, its prelude and its list
    /// behind were last recorded from ([`LEASE_LIST`], [`LEASE_PRELUDE`],
    /// [`LEASE_BEHIND`]), held until that recording is done with: the list
    /// is opened again, given back ([`HostList::release`]) or dropped. The
    /// list's is `None` once given back: it holds nothing to run then.
    leases: Mutex<[Option<crate::allocators::Lease>; 3]>,
    /// The pipelines the list binds, for reports of slow submissions.
    pipelines: Mutex<FastSet<String>>,
    /// The work its indirect executions may still do (`indirect`): a
    /// shader-writable word, zeroed when the list is submitted, and after
    /// it what the clamp notes about mesh records. In memory the CPU maps.
    budget: OnceLock<Option<(ID3D12Resource, usize)>>,
    /// The same words in the card's own memory ([`card_budget`]), which the
    /// clamp uses instead when there is one: zeroed in the list before its
    /// first clamp, its notes copied to `budget` when the list closes.
    card_budget: OnceLock<Option<ID3D12Resource>>,
    /// Device-local scratch buffer for clamped indirect arguments (`indirect`),
    /// grown to the largest indirect execution recorded on the list.
    indirect_args: Mutex<Option<(ID3D12Resource, u64)>>,
    /// A device-local buffer constant buffer views of the list read, filled by copies on the card ([`HostList::card_constants`]):
    /// the buffer, the bytes used, and whether it is in the constant buffer
    /// state (it decays to the common state when a submission has run).
    card_constants: Mutex<Option<(ID3D12Resource, u64, bool)>>,
    /// What those copies read: the host copy (its pointer) and the title
    /// addresses (from, to), for the order between the host queues
    /// ([`Touch`]).
    card_reads: Mutex<Vec<(usize, usize, usize)>>,
    /// What the title's list holds that this host list does not show, as
    /// [`Repeat`] bits; set when a submission takes it ([`HostList::mark`]).
    repeat: std::sync::atomic::AtomicU8,
    /// The hudless copy this list recorded (`crate::hudless`), taken at its submission.
    hudless: std::sync::atomic::AtomicU64,
    /// With [`fill_late`]: fills of this submission done on the card, in its
    /// prelude: the scratch chunk and the offset in it, the host copy and
    /// the offset in its buffer, the bytes.
    card_fills: Mutex<
        Vec<(
            ID3D12Resource,
            u64,
            std::sync::Arc<crate::shadow::Shadow>,
            u64,
            u64,
        )>,
    >,
    /// With [`copy_late`]: the ranges of host copies this submission's
    /// card copies write (copy, address, bytes), declared as shaders'
    /// writes are (`Step::GpuWrite`) so that the flight's landing puts
    /// them into title memory. Set anew at each submission of the list.
    card_declared: Mutex<Vec<(std::sync::Arc<crate::shadow::Shadow>, usize, usize)>>,
    /// With [`refresh_late`]: the ranges of host copies this submission's
    /// card copies write from another copy (copy, address, bytes, the
    /// other copy), kept closed until the flight lands ([`Closed`]). Set
    /// anew at each submission of the list.
    card_closed: Mutex<
        Vec<(
            std::sync::Arc<crate::shadow::Shadow>,
            usize,
            usize,
            std::sync::Arc<crate::shadow::Shadow>,
        )>,
    >,
    /// The list's number ([`fresh_id`]), taken anew at every reset: two
    /// equal ones are the same list with no reset between.
    id: std::sync::atomic::AtomicU64,
    /// Moved wherever `Deferred::refreshed` is emptied while the list
    /// records: with [`HostList::id`], [`HostList::refresh_key`].
    refresh_epoch: std::sync::atomic::AtomicU64,
    /// Counts the list in [`ALIVE`] while it lives.
    _alive: Counted,
    /// The title's occlusion queries recorded into it (`crate::query`).
    queries: crate::query::OnList,
    /// Its timestamps of the card's clock, for the profiler's zones
    /// (`crate::cardzones`).
    pub(crate) zones: crate::cardzones::OnList,
    /// The texts of the markers `note_op` and `note_program` set, in order
    /// (for device-removed data without marker texts), with the host GPU
    /// range a copy reads.
    notes: Mutex<Vec<Note>>,
    dirty: std::sync::atomic::AtomicU16,
    /// Recording state for empty title lists and barrier-only folding.
    /// GPU_EMPTY alone never authorizes skipping a list.
    gpu_work: std::sync::atomic::AtomicU8,
    /// Title barrier batches captured while `gpu_work` is still below
    /// `GPU_COMMANDS` and the selected folding mode can use them.
    barrier_batches: Mutex<Vec<crate::barriers::Batch>>,
    /// True while `close_title` deferred the native `Close()` so `submit`
    /// can append folded barriers or preludes before closing.
    pending_close: std::sync::atomic::AtomicBool,
    /// With `JAXE_GPU_TIMING`: a GPU timestamp before each noted command
    /// and at the end, and where they are read back.
    #[cfg(feature = "diagnostics")]
    stamps: OnceLock<Option<(ID3D12QueryHeap, ID3D12Resource)>>,
    /// What `crate::barriers` keeps of the list's draws and barrier calls
    /// (`crate::barriers::Marks`).
    #[cfg(feature = "diagnostics")]
    barrier_marks: Mutex<crate::barriers::Marks>,
}

/// An allocator and a closed list of their own (the card copies' lists,
/// [`Host::own_pair`]).
type Prelude = (ID3D12CommandAllocator, ID3D12GraphicsCommandList);

/// The places in [`HostList::leases`].
const LEASE_LIST: usize = 0;
const LEASE_PRELUDE: usize = 1;
const LEASE_BEHIND: usize = 2;

const GPU_EMPTY: u8 = 0;
/// Only close_title can promote an untouched recording to this state.
const GPU_TITLE_EMPTY: u8 = 1;
const GPU_BARRIERS: u8 = 2;
const GPU_COMMANDS: u8 = 3;

/// An open native list holds its allocator exclusively. Cap how many title
/// lists stay parked between worker close and submission.
const MOST_PENDING_CLOSES: usize = 64;
static PENDING_CLOSES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Timestamps per list (diagnostics); commands past them are not timed.
#[cfg(feature = "diagnostics")]
pub(crate) const STAMPS: u32 = 4096;

/// A marker's text and the host range its command reads.
type Note = (String, Option<(u64, u64)>);

// A reset or upload thread can report removal with runs = []. Keep the
// existing marker texts independently of the flight lock and list reuse.
struct SubmittedNotes {
    raw: usize,
    id: u64,
    submission: u64,
    notes: Vec<Note>,
    bytes: usize,
}

#[derive(Default)]
struct RecentNotes {
    lists: std::collections::VecDeque<SubmittedNotes>,
    bytes: usize,
}
static RECENT_NOTES: Mutex<RecentNotes> = Mutex::new(RecentNotes {
    lists: std::collections::VecDeque::new(),
    bytes: 0,
});

fn remember_markers(list: &HostList, submission: u64) {
    let notes = list.notes.lock().unwrap_or_else(|e| e.into_inner());
    if notes.is_empty() {
        return;
    }
    let id = list.id();
    name(&list.list, || format!("jaxe-list-{id}"));
    let bytes = notes
        .iter()
        .map(|n| n.0.len() + size_of::<Note>())
        .sum::<usize>();
    let saved = SubmittedNotes {
        raw: list.list.as_raw() as usize,
        id,
        submission,
        notes: notes.clone(),
        bytes,
    };
    drop(notes);
    let mut recent = RECENT_NOTES.lock().unwrap_or_else(|e| e.into_inner());
    recent.bytes += bytes;
    recent.lists.push_back(saved);
    while recent.lists.len() > 4096 || recent.bytes > 32 * 1024 * 1024 {
        let Some(old) = recent.lists.pop_front() else {
            break;
        };
        recent.bytes -= old.bytes;
    }
}

impl RecentNotes {
    fn lookup(&self, raw: Option<usize>, id: Option<u64>) -> Option<&SubmittedNotes> {
        // A named generation wins over the address of a recycled COM object.
        self.lists.iter().rev().find(|r| match id {
            Some(id) => r.id == id,
            None => Some(r.raw) == raw,
        })
    }
}

fn dred_markers(
    history: &[D3D12_AUTO_BREADCRUMB_OP],
    notes: &[Note],
    fault: Option<u64>,
) -> Vec<(u32, String)> {
    let positions = history
        .iter()
        .enumerate()
        .filter(|(_, op)| **op == D3D12_AUTO_BREADCRUMB_OP_SETMARKER);
    if positions.clone().count() != notes.len() {
        return Vec::new();
    }
    positions
        .zip(notes)
        .map(|((at, _), (note, range))| {
            let place = fault.zip(*range).map(|(va, r)| fault_in(va, r));
            (at as u32, format!("{note}{}", place.unwrap_or_default()))
        })
        .collect()
}

/// What a title list submitted holds beside its host list
/// (`crate::list`'s `taking`).
#[derive(Clone, Copy, Default)]
pub(crate) struct Repeat {
    /// The title recorded a wait for earlier work (pipeline sync 0x420)
    /// into it: the title's setup lists, run before a list that reuses a
    /// transient page another queue, or this one earlier in the frame,
    /// released. Its submission goes behind everything submitted before it
    /// on both host queues.
    pub(crate) syncs: bool,
    /// It is submitted again with no reset since its last submission: its
    /// host list is one given back, which is not run, and the wait is
    /// recorded anew.
    pub(crate) again: bool,
    /// And its first submission did work besides its syncs, which is not
    /// run again.
    pub(crate) worked: bool,
}

/// What a list does with a title texture ([`HostList::named`]).
struct Named {
    /// Held until the list is reset.
    _copy: std::sync::Arc<crate::resource::HostTexture>,
    /// The list's last use of it ([`HostList::uses`]): the legacy state
    /// of a use that writes it, [`TEXTURE_READ`] for any that reads it, 0
    /// with none yet; and the states of the uses since that last changed,
    /// together.
    last: u32,
    seen: u32,
    /// A command of the list writes it, or a barrier of the title's in the
    /// list takes it to a layout the title writes it in.
    write: bool,
}

impl Named {
    fn of(copy: &std::sync::Arc<crate::resource::HostTexture>) -> Named {
        Named {
            _copy: copy.clone(),
            last: 0,
            seen: 0,
            write: false,
        }
    }
}

/// The host states in which a texture is written (target, unordered
/// access, depth write, stream out, copy and resolve destination, video
/// writes, ray-tracing structure): a list whose uses of a texture have
/// none of them only reads it.
const WRITE_STATES: u32 =
    0x4 | 0x8 | 0x10 | 0x100 | 0x400 | 0x1000 | 0x2_0000 | 0x8_0000 | 0x40_0000 | 0x80_0000;

/// The pass that draws the twin of a depth plane into the plane: one
/// triangle over each mip of each slice, its pixel shader writing the
/// twin's texel as the depth, with the depth test "always" and no stencil
/// (the stencil plane is copied through a buffer and not touched here).
///
/// A 16-bit twin holds whole steps of 1/65535, and the depth written is
/// the step times the float nearest 1/65535 (0x37800080). That is how
/// The title's tiled lighting computes the depth of the
/// rectangles it then draws with the test "equal", one class of materials
/// a draw (all six of its vertex shaders multiply the class number by that
/// constant), so the pass and the draw give the host the same float, and
/// the host turns the same float into the same 24 bits. The step divided
/// by 65535 is another float for 512 of the 65,536 steps (none under 257),
/// and lands in another 24-bit step for 127 of them (none under 385).
pub(crate) const PLANE_CORNERS: &str = r#"
float4 corner(uint i : SV_VertexID) : SV_Position {
    return float4(float(i & 1) * 4.0 - 1.0, float(i >> 1) * 4.0 - 1.0, 0.0, 1.0);
}
"#;
pub(crate) const PLANE_STEPS: &str = r#"
Texture2DArray<uint> twin : register(t0);
float plane(float4 p : SV_Position) : SV_Depth {
    return float(twin.Load(int4(int2(p.xy), 0, 0))) * asfloat(0x37800080);
}
"#;
pub(crate) const PLANE_FLOATS: &str = r#"
Texture2DArray<float> twin : register(t0);
float plane(float4 p : SV_Position) : SV_Depth {
    return twin.Load(int4(int2(p.xy), 0, 0));
}
"#;

/// Views of twins the pass reads, in a heap of ours used as a ring.
/// shortcut: a view must last until its list has run; with a pass for
/// each command that writes a twin of a depth plane (a handful a frame)
/// the ring is far from coming round.
const PLANE_VIEWS: u32 = 256;

/// What the pass draws with: the heap of its views of twins, and per kind
/// of twin (16-bit steps or floats) and depth format the root signature
/// and pipeline, made when first needed (`None`: the host refused).
struct PlanePass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    made: Mutex<Vec<(bool, i32, Option<PlanePipeline>)>>,
}

/// The pass's root signature and pipeline for one kind of twin and one
/// depth format.
type PlanePipeline = (ID3D12RootSignature, ID3D12PipelineState);

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for PlanePass {}
// SAFETY: as above.
unsafe impl Sync for PlanePass {}

fn plane_pass() -> Option<&'static PlanePass> {
    static PASS: OnceLock<Option<PlanePass>> = OnceLock::new();
    PASS.get_or_init(|| {
        let host = host()?;
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        // SAFETY: plain heap creation and queries.
        unsafe {
            let views: ID3D12DescriptorHeap = host
                .device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: PLANE_VIEWS,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .ok()?;
            Some(PlanePass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: host.device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                made: Mutex::default(),
            })
        }
    })
    .as_ref()
}

/// Compiles function `entry` of `source` for `target` with the system's
/// compiler, as the indirect-argument clamp is (`crate::indirect`).
pub(crate) fn compile(
    source: &str,
    entry: windows::core::PCSTR,
    target: windows::core::PCSTR,
) -> windows::core::Result<Vec<u8>> {
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::Win32::Graphics::Direct3D::ID3DBlob;
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; out pointers ours.
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            windows::core::s!("jaxe"),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = compiled {
        if let Some(errors) = errors {
            // SAFETY: the blob's own bytes.
            let text = unsafe {
                std::slice::from_raw_parts(
                    errors.GetBufferPointer().cast::<u8>(),
                    errors.GetBufferSize(),
                )
            };
            tracing::warn!(
                "shaders of ours: one did not compile: {}",
                String::from_utf8_lossy(text)
            );
        }
        return Err(e);
    }
    let code = code.ok_or_else(windows::core::Error::empty)?;
    // SAFETY: the blob's own bytes.
    let bytes = unsafe {
        std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize())
    };
    Ok(bytes.to_vec())
}

impl PlanePass {
    /// The root signature and pipeline for a twin of 16-bit steps (`steps`)
    /// or of floats and the depth format `format`.
    fn pipeline(&self, steps: bool, format: DXGI_FORMAT) -> Option<PlanePipeline> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, pipeline)) = made.iter().find(|m| (m.0, m.1) == (steps, format.0)) {
            return pipeline.clone();
        }
        let pipeline = match Self::make(steps, format) {
            Ok(pipeline) => Some(pipeline),
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    steps,
                    format = format.0,
                    "depth planes: no pipeline to draw one from its twin; such planes stay as they are"
                );
                None
            }
        };
        made.push((steps, format.0, pipeline.clone()));
        pipeline
    }

    fn make(steps: bool, format: DXGI_FORMAT) -> windows::core::Result<PlanePipeline> {
        use windows::core::s;
        let device = &host().ok_or_else(windows::core::Error::empty)?.device;
        let vs = compile(PLANE_CORNERS, s!("corner"), s!("vs_5_1"))?;
        let source = if steps { PLANE_STEPS } else { PLANE_FLOATS };
        let ps = compile(source, s!("plane"), s!("ps_5_1"))?;
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE {
            pShaderBytecode: bytes.as_ptr().cast(),
            BytecodeLength: bytes.len(),
        };
        // SAFETY: `range` lives through serialization inside
        // `root_signature_from_params`; the PSO points at live data.
        unsafe {
            let range = D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                NumDescriptors: 1,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
            };
            let param = D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: 1,
                        pDescriptorRanges: &range,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            };
            let root = root_signature_from_params(device, &[param])?;
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: code(&vs[..]),
                PS: code(&ps[..]),
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                // Every texel is written; stencil stays off.
                DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
                    DepthEnable: true.into(),
                    DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                    DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS,
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                DSVFormat: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            };
            let pipeline: ID3D12PipelineState = device.CreateGraphicsPipelineState(&desc)?;
            Ok((root, pipeline))
        }
    }
}

/// Records into `list` the pass that draws `plane`, the twin of the depth
/// plane of `depth`, into that plane: `depth` in the depth-write state,
/// `plane` readable by pixel shaders. The pass sets the list's descriptor
/// heap, graphics root signature, pipeline, depth target, viewport,
/// scissor and topology and puts none of them back: the list records
/// nothing of the title's after it, or has the title's state set again
/// (`HostList::pass_state_left`).
fn record_plane_pass(
    list: &ID3D12GraphicsCommandList,
    depth: &ID3D12Resource,
    plane: &ID3D12Resource,
) {
    let (Some(host), Some(pass)) = (host(), plane_pass()) else {
        return;
    };
    // SAFETY: live resources.
    let (of, twin) = unsafe { (depth.GetDesc(), plane.GetDesc()) };
    // An R16 typeless twin (53) holds steps, read as R16_UINT (57); an R32
    // typeless one floats, read as R32_FLOAT (41). The depth view names
    // the depth-stencil format of the texture's family (44: 45, 19: 20).
    let steps = twin.Format.0 == 53;
    let format = DXGI_FORMAT(match of.Format.0 {
        44 => 45,
        19 => 20,
        typed => typed,
    });
    let Some((root, pipeline)) = pass.pipeline(steps, format) else {
        return;
    };
    let slices = u32::from(of.DepthOrArraySize);
    let mips = u32::from(of.MipLevels);
    if slices == 0 || mips == 0 {
        return;
    }
    // Bind invariant descriptor heap, root signature, PSO and topology once
    // before the (slice, mip) loop instead of re-binding on every subresource.
    // SAFETY: an open list; the pass's heap, root signature and pipeline live
    // for the process.
    unsafe {
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&root);
        list.SetPipelineState(&pipeline);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(
            4,
        ));
    }
    for slice in 0..slices {
        for mip in 0..mips {
            let slot = pass.next.fetch_add(1, Ordering::Relaxed) % PLANE_VIEWS;
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT(if steps { 57 } else { 41 }),
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                        MostDetailedMip: mip,
                        MipLevels: 1,
                        FirstArraySlice: slice,
                        ArraySize: 1,
                        ..Default::default()
                    },
                },
            };
            let target = D3D12_DEPTH_STENCIL_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_DSV {
                        MipSlice: mip,
                        FirstArraySlice: slice,
                        ArraySize: 1,
                    },
                },
                ..Default::default()
            };
            let target = host.dsv(depth, Some(&target));
            let (width, height) = ((of.Width >> mip).max(1) as u32, (of.Height >> mip).max(1));
            let cpu = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: pass.cpu + (slot * pass.step) as usize,
            };
            let gpu = D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: pass.gpu + u64::from(slot * pass.step),
            };
            // SAFETY: an open list; a slot of our heap; live resources and
            // objects (the pass's own live as long as the process).
            unsafe {
                host.device
                    .CreateShaderResourceView(plane, Some(&view), cpu);
                crate::shows::wrote(cpu, Some(plane), "as a pass's view of a plane");
                list.SetGraphicsRootDescriptorTable(0, gpu);
                list.OMSetRenderTargets(0, None, false, Some(&target));
                list.RSSetViewports(&[D3D12_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: width as f32,
                    Height: height as f32,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                }]);
                list.RSSetScissorRects(&[RECT {
                    left: 0,
                    top: 0,
                    right: width as i32,
                    bottom: height as i32,
                }]);
                list.DrawInstanced(3, 1, 0, 0);
            }
            crate::resource::PLANES[0].fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// The subresources of a depth plane of `mips` by `slices` that a twin
/// copy of `sub` (a barrier's range, as the title gave it) names: an
/// index, every one for `u32::MAX`, or each mip and slice of a range. A
/// range's count may be `u32::MAX` (all that remain), so its end is
/// clamped to the shape, not added past it, as in `HostTexture::stated`;
/// an index or range outside the shape names none.
fn twin_copy_indices(sub: [u32; 6], mips: u32, slices: u32) -> Vec<u32> {
    let Some(count) = mips.checked_mul(slices) else {
        return Vec::new();
    };
    if sub[1] == 0 {
        return match sub[0] {
            u32::MAX => (0..count).collect(),
            index if index < count => vec![index],
            _ => Vec::new(),
        };
    }
    let mip_end = sub[0].saturating_add(sub[1]).min(mips);
    let slice_end = sub[2].saturating_add(sub[3]).min(slices);
    (sub[2]..slice_end)
        .flat_map(|slice| (sub[0]..mip_end).map(move |mip| mip + slice * mips))
        .collect()
}

/// Records into `list` the copy of the subresources `sub` (a barrier's
/// range) of depth texture `depth` into its colour twin (`colour`) or of
/// the twin's into the depth texture, each side where a copy may read or
/// write it: textures of one size in one format family, which the host
/// copies as they are; or, for the twin of a stencil plane, that plane
/// alone and whole, through the twin's buffer.
fn record_twin_copy(
    list: &ID3D12GraphicsCommandList,
    depth: &crate::resource::HostTexture,
    twin: &crate::resource::Twin,
    sub: [u32; 6],
    colour: bool,
) {
    let whole = sub == crate::barriers::WHOLE;
    let [mips, slices, _] = depth.shape();
    let depth = &depth.texture;
    let (from, to) = if colour {
        (depth, &twin.colour.texture)
    } else {
        (&twin.colour.texture, depth)
    };
    crate::resource::TWINS[2 + usize::from(colour)].fetch_add(1, Ordering::Relaxed);
    // shortcut: the depth plane's twin is not given the plane (that is a
    // pass the other way: the plane read by a shader, the twin as its
    // target). The twin then lacks what draws and clears wrote to the
    // plane since shaders last wrote the twin. In the title
    // nothing writes that plane but the twin's pass (its 192 draws against
    // it only test), so the twin lacks nothing. Counted.
    if colour && twin.plane.is_some() {
        crate::resource::PLANES[1].fetch_add(1, Ordering::Relaxed);
    }
    let subresource = |texture: &ID3D12Resource, index: u32| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    };
    let Some(through) = &twin.through else {
        // SAFETY: an open list and two live textures of one shape.
        unsafe {
            if whole {
                list.CopyResource(to, from);
            } else {
                for index in twin_copy_indices(sub, mips, slices) {
                    list.CopyTextureRegion(
                        &subresource(to, index),
                        0,
                        0,
                        0,
                        &subresource(from, index),
                        None,
                    );
                }
            }
        }
        return;
    };
    // A stencil plane and its twin: each mip and slice of the plane goes
    // into the buffer, laid out as the host lays the plane out for copies,
    // and from the buffer into the other texture, whole subresources both
    // times. In the depth texture the stencil plane's subresources follow
    // the depth plane's; the twin has the one plane.
    let rows = &twin.through_rows;
    let planes = rows.len() as u32;
    if planes == 0 {
        return;
    }
    let (first_from, first_to) = if colour { (planes, 0) } else { (0, planes) };
    let placed = |row: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: as above.
        pResource: unsafe { std::mem::transmute_copy(through) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: *row,
        },
    };
    let (common, source, dest) = (
        D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    // SAFETY: an open list and live resources; the buffer was made as big
    // as these footprints, and rests in the common state between copies.
    unsafe {
        list.ResourceBarrier(&[transition(through, common, dest)]);
        for (i, row) in rows.iter().enumerate() {
            let index = first_from + i as u32;
            list.CopyTextureRegion(&placed(row), 0, 0, 0, &subresource(from, index), None);
        }
        list.ResourceBarrier(&[transition(through, dest, source)]);
        for (i, row) in rows.iter().enumerate() {
            let index = first_to + i as u32;
            list.CopyTextureRegion(&subresource(to, index), 0, 0, 0, &placed(row), None);
        }
        list.ResourceBarrier(&[transition(through, source, common)]);
    }
}

#[cfg(test)]
mod twin_copy_indices_tests {
    use super::twin_copy_indices;

    /// What the copy named before the range was clamped, for a range whose
    /// sums do not overflow.
    fn unclamped(sub: [u32; 6], mips: u32, slices: u32) -> Vec<u32> {
        let mut indices = Vec::new();
        for slice in sub[2]..(sub[2] + sub[3]).min(slices) {
            for mip in sub[0]..(sub[0] + sub[1]).min(mips) {
                indices.push(mip + slice * mips);
            }
        }
        indices
    }

    #[test]
    fn a_range_inside_the_shape_names_what_it_named_before() {
        for sub in [
            [0, 1, 0, 1, 0, 1],
            [1, 2, 0, 3, 0, 1],
            [0, 4, 2, 1, 0, 1],
            [2, 5, 1, 9, 0, 1],
        ] {
            assert_eq!(
                twin_copy_indices(sub, 4, 3),
                unclamped(sub, 4, 3),
                "{sub:?}"
            );
        }
        assert_eq!(twin_copy_indices([1, 2, 1, 2, 0, 1], 4, 3), [5, 6, 9, 10]);
    }

    #[test]
    fn all_that_remain_after_a_first_mip_or_slice_is_clamped_to_the_shape() {
        assert_eq!(
            twin_copy_indices([1, u32::MAX, 0, 1, 0, 1], 4, 3),
            [1, 2, 3]
        );
        assert_eq!(twin_copy_indices([0, 1, 1, u32::MAX, 0, 1], 4, 3), [4, 8]);
        assert_eq!(
            twin_copy_indices([3, u32::MAX, 2, u32::MAX, 0, 1], 4, 3),
            [11]
        );
    }

    #[test]
    fn an_index_names_itself_inside_the_shape_and_none_outside_it() {
        assert_eq!(twin_copy_indices([11, 0, 0, 0, 0, 0], 4, 3), [11]);
        assert!(twin_copy_indices([12, 0, 0, 0, 0, 0], 4, 3).is_empty());
        assert_eq!(
            twin_copy_indices([u32::MAX, 0, 0, 0, 0, 0], 2, 2),
            [0, 1, 2, 3]
        );
    }

    #[test]
    fn a_range_starting_past_the_shape_or_of_no_slices_names_none() {
        assert!(twin_copy_indices([4, 1, 0, 1, 0, 1], 4, 3).is_empty());
        assert!(twin_copy_indices([0, 1, 3, 1, 0, 1], 4, 3).is_empty());
        assert!(twin_copy_indices([0, 1, 0, 0, 0, 1], 4, 3).is_empty());
        assert!(twin_copy_indices([0, 1, 0, 1, 0, 1], u32::MAX, u32::MAX).is_empty());
    }
}

/// Whether device-removed data is on (`JAXE_D3D12_DRED`, in every
/// build): the runtime keeps each list's commands by kind and how far the
/// card came in it, and names what a faulting address lies in. A diagnostics
/// build notes every command for it ([`HostList::note_op`]); a build
/// without, the program of each of the title's draws and dispatches
/// ([`HostList::note_program`]), so the report of either names the programs
/// the card stood in.
pub(crate) fn dred_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("JAXE_D3D12_DRED").is_some())
}

/// Indirect mesh dispatches since the last frame line: the largest group
/// count a record asked for, and the groups asked in all (from the lists'
/// budget buffers, a run late).
static MESH_GROUPS: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Active mesh records, invalid dimensions and budget drops, first for
/// all guarded records, then for each shader pair tracked in execute_indirect.
/// Read with the other budget words one list use late, without a GPU wait.
static MESH_GUARD: [std::sync::atomic::AtomicU64; MESH_GUARD_WORDS] =
    [const { std::sync::atomic::AtomicU64::new(0) }; MESH_GUARD_WORDS];
const BASE_BUDGET_WORDS: usize = 10;
const MESH_GUARD_WORDS: usize = 6 + 3 * crate::mesh_report::PROBES.len();

fn budget_words() -> usize {
    if crate::indirect::mesh_guard_enabled() {
        BASE_BUDGET_WORDS + MESH_GUARD_WORDS
    } else {
        BASE_BUDGET_WORDS
    }
}

/// The indirect budget the lists spent since the last frame line (a run
/// late, as [`MESH_GROUPS`]): the most one list's run spent, and the runs
/// that spent all of it (their later records ran empty).
static BUDGET_SPENT: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// What the clamp noted about the records it bounded (budget words 5 and
/// 6, taken as [`MESH_GROUPS`] is): those whose counts it changed, and
/// all.
static CLAMP_NOTES: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Whether each list of a submission runs and is timed on its own, slow
/// ones logged with their commands (`JAXE_GPU_TIMING`, diagnostics
/// builds; the commands are noted with `JAXE_D3D12_DRED` on).
#[cfg(feature = "diagnostics")]
fn timing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("JAXE_GPU_TIMING").is_some())
}

/// [`timing`] for the other modules.
#[cfg(feature = "diagnostics")]
pub(crate) fn timing_run() -> bool {
    timing()
}

/// The heap a host resource was made in, as the device says
/// (diagnostics): its type, and for a custom heap its memory pool (L0 the
/// PC's memory, L1 the card's) and CPU page property.
#[cfg(feature = "diagnostics")]
pub(crate) fn heap_kind(resource: &ID3D12Resource) -> String {
    let mut heap = D3D12_HEAP_PROPERTIES::default();
    // SAFETY: a plain query of a live resource.
    if unsafe { resource.GetHeapProperties(Some(&mut heap), None) }.is_err() {
        return "heap unknown (reserved?)".into();
    }
    match heap.Type.0 {
        1 => "default".into(),
        2 => "upload (PC memory)".into(),
        3 => "readback (PC memory)".into(),
        5 => "gpu-upload (card memory)".into(),
        4 => format!(
            "custom {} cpu-page {}",
            match heap.MemoryPoolPreference.0 {
                1 => "L0 (PC memory)",
                2 => "L1 (card memory)",
                _ => "pool unknown",
            },
            match heap.CPUPageProperty.0 {
                1 => "not-available",
                2 => "write-combine",
                3 => "write-back",
                _ => "unknown",
            }
        ),
        t => format!("type {t}"),
    }
}

/// Whether host objects are named: with device-removed data on, whose
/// report names the allocations a page fault hit; with NVIDIA's Aftermath
/// on (`crate::aftermath`, a build with the `aftermath` feature), whose dump names the resource a faulting
/// address lay in, alive or destroyed; or with `JAXE_NAME_OBJECTS` set
/// (in every build), for a report taken outside the program: the same dump
/// through Nsight's crash-dump monitor (under vkd3d-proton the names reach
/// the driver only with `debug_utils` in `VKD3D_CONFIG`).
/// `crate::aftermath::wanted`, in a build with the `aftermath` feature.
fn aftermath_wanted() -> bool {
    #[cfg(feature = "aftermath")]
    return crate::aftermath::wanted();
    #[cfg(not(feature = "aftermath"))]
    false
}

pub(crate) fn names_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        dred_on() || aftermath_wanted() || std::env::var_os("JAXE_NAME_OBJECTS").is_some()
    })
}

/// Names a host object for such a report ([`names_on`]).
pub(crate) fn name(object: &impl Interface, text: impl FnOnce() -> String) {
    if names_on()
        && let Ok(object) = object.cast::<ID3D12Object>()
    {
        // SAFETY: a plain call on a live object.
        let _ = unsafe { object.SetName(&windows::core::HSTRING::from(text())) };
    }
}

/// One in [`ALIVE`]`[0]` while it lives (a host list), and one in
/// [`LISTS`]`[3]` until it is first reset.
struct Counted {
    /// Not reset since it was made.
    fresh: std::sync::atomic::AtomicBool,
}

impl Counted {
    fn new() -> Counted {
        ALIVE[0].fetch_add(1, Ordering::Relaxed);
        LISTS[3].fetch_add(1, Ordering::Relaxed);
        Counted {
            fresh: std::sync::atomic::AtomicBool::new(true),
        }
    }

    /// The list is reset: it is in use.
    fn used(&self) {
        if self.fresh.swap(false, Ordering::Relaxed) {
            LISTS[3].fetch_sub(1, Ordering::Relaxed);
        }
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        ALIVE[0].fetch_sub(1, Ordering::Relaxed);
        self.used();
    }
}

/// A chunk of upload memory for lists' scratch data: the buffer, its
/// mapping and its host GPU address.
struct Chunk {
    buffer: ID3D12Resource,
    data: usize,
    gpu: u64,
    /// In a GPU upload heap ([`SCRATCH_ON_CARD`]): the card may copy into it
    /// ([`fill_late`]); an upload heap's buffer may only be read.
    card: bool,
}

// SAFETY: a D3D12 resource (free-threaded) and its persistent mapping,
// written only by the list that holds the chunk.
unsafe impl Send for Chunk {}

/// Upload chunks handed out front to back: the chunks (each with its
/// bytes), the one in use and the bytes used in it.
#[derive(Default)]
struct Scratch {
    chunks: Vec<(Chunk, u64)>,
    current: usize,
    used: u64,
}

// SAFETY: the chunk pointers are persistent mappings of upload buffers.
unsafe impl Send for Scratch {}

impl Drop for Scratch {
    fn drop(&mut self) {
        give_chunks(std::mem::take(&mut self.chunks));
    }
}

const SCRATCH_CHUNK: u64 = 4 << 20;
/// A list's first chunk: most
/// lists put a few constants or a rectangle's corners there, and every
/// list that did took 4 MiB of the PC's memory for it.
const SCRATCH_FIRST: u64 = 256 << 10;
/// The most bytes of chunks kept while no list holds them.
const SPARE_MOST: u64 = 128 << 20;

// Lists share their scratch chunks: a list takes a chunk when it first
// needs one, a small one first, and gives all of them back when it is
// reset or dropped, for the next list ([`SPARE`]). A list that kept every
// chunk it ever took (4 MiB each) for as long as it lived, used or not,
// and the host lists of held submissions, which live for one submission,
// each making theirs anew: some 57 upload buffers of 4 MiB made, zeroed
// and freed per frame of gameplay.

/// The lists' scratch memory (what draws read of constant buffer views
/// filled at submission, root views not on a 256-byte line, made
/// rectangles, replay tables) is in the card's memory, mapped for the CPU
/// to write, where the host has such heaps.
///
/// Upload memory is where vkd3d-proton chooses: in the card's memory
/// through the large BAR, within a budget of a sixteenth of the card, as
/// long as nothing was ever made in a GPU upload heap; from the first such
/// buffer on (the walks' page directory, `crate::memory`, or windows with
/// [`crate::shadow`]'s mapped windows) every upload buffer made is in the
/// PC's memory ("UPLOAD_HEAP memory will not use ReBar memory because the
/// game has allocated memory from the GPU_UPLOAD_HEAP in the past",
/// `libs/vkd3d/memory.c`), and every draw's constants are read over the
/// bus. A buffer asked for in a GPU upload heap is in the card's memory
/// whatever was made before. The CPU only writes scratch memory (fills at
/// submission, tables when recording); nothing reads it back.
///
/// Scratch chunks made in the card's memory, and their bytes.
pub(crate) static SCRATCH_ON_CARD: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// A buffer of `size` bytes for scratch memory: in the card's memory
/// ([`SCRATCH_ON_CARD`]) if the host can, else upload memory.
#[track_caller]
fn scratch_buffer(host: &Host, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
    if let Some(made) = host.card_mapped_buffer(Pool::Bind, size) {
        crate::made::at("card-mapped buffer", size);
        SCRATCH_ON_CARD[0].fetch_add(1, Ordering::Relaxed);
        SCRATCH_ON_CARD[1].fetch_add(size, Ordering::Relaxed);
        return Some(made);
    }
    host.upload_buffer(Pool::Bind, size)
}

/// Things of some sizes that nothing holds now, kept for whoever next asks
/// for one of the same size.
struct Spare<T> {
    cold: usize,
    kept: Vec<(T, u64)>,
    bytes: u64,
}

impl<T> Spare<T> {
    const fn new() -> Self {
        Spare {
            cold: 0,
            kept: Vec::new(),
            bytes: 0,
        }
    }

    /// A kept thing of `size` bytes, the one given last.
    fn take(&mut self, size: u64) -> Option<T> {
        let at = self.kept.iter().rposition(|(_, s)| *s == size)?;
        self.bytes -= size;
        if at < self.cold {
            self.cold -= 1;
        }
        Some(self.kept.remove(at).0)
    }

    // Only the prefix untouched since the previous sweep can be idle.
    // A take removes its entry and a return always appends a fresh one.
    fn trim(&mut self, level: u8) -> Vec<(T, u64)> {
        let warm = match level {
            0 | 1 => SPARE_MOST,
            2 => 32 << 20,
            3 => 16 << 20,
            _ => 0,
        };
        // An oversized first chunk can be too large to drop while smaller
        // cold chunks still fit the reclaimable surplus.
        let mut remaining = self.bytes;
        let freed = self.kept.extract_if(..self.cold, |(_, size)| {
            if remaining.saturating_sub(*size) < warm {
                return false;
            }
            remaining -= *size;
            true
        }).collect();
        self.bytes = remaining;
        self.cold = self.kept.len();
        freed
    }

    /// Keeps `thing` (`size` bytes) unless that takes the kept bytes past
    /// `most`: then it comes back.
    fn give(&mut self, thing: T, size: u64, most: u64) -> Option<T> {
        if self.bytes + size > most {
            return Some(thing);
        }
        self.bytes += size;
        self.kept.push((thing, size));
        None
    }
}

/// Scratch chunks no list holds.
static SPARE: Mutex<Spare<Chunk>> = Mutex::new(Spare::new());

fn trim_idle_scratch(level: u8) {
    if !crate::cardmem::auto::enabled() {
        return;
    }
    let freed = SPARE.lock().unwrap_or_else(|e| e.into_inner()).trim(level);
    for (_, size) in &freed {
        for i in [1, 3] {
            ALIVE[i].fetch_sub(1, Ordering::Relaxed);
            ALIVE[i + 1].fetch_sub(*size, Ordering::Relaxed);
        }
        crate::cardmem::auto::released(*size);
    }
    drop(freed);
}

#[test]
fn scratch_trim_skips_an_oversized_cold_chunk() {
    let mut pool = Spare::new();
    pool.give(0, 32 << 20, SPARE_MOST);
    pool.give(1, 4 << 20, SPARE_MOST);
    assert!(pool.trim(2).is_empty());
    assert_eq!(pool.trim(2), vec![(1, 4 << 20)]);
    assert_eq!(pool.take(32 << 20), Some(0));
    assert_eq!(pool.bytes, 0);
}

#[test]
fn scratch_reuse_protects_active_chunks() {
    let mut pool = Spare::new();
    for i in 0..3 {
        pool.give(i, 16 << 20, SPARE_MOST);
    }
    assert!(pool.trim(4).is_empty());
    assert_eq!(pool.take(16 << 20), Some(2));
    pool.give(2, 16 << 20, SPARE_MOST);
    assert_eq!(pool.trim(2), vec![(0, 16 << 20)]);
    assert_eq!(pool.bytes, 32 << 20);
    assert_eq!(pool.trim(4).len(), 2);
    assert_eq!(pool.bytes, 0);
}

/// A scratch chunk of `size` bytes: one kept ([`SPARE`]) or a new one.
fn take_chunk(host: &Host, size: u64) -> Option<Chunk> {
    if let Some(chunk) = SPARE.lock().unwrap_or_else(|e| e.into_inner()).take(size) {
        ALIVE[3].fetch_sub(1, Ordering::Relaxed);
        ALIVE[4].fetch_sub(size, Ordering::Relaxed);
        ALIVE[5].fetch_add(1, Ordering::Relaxed);
        return Some(chunk);
    }
    if size == SCRATCH_CHUNK {
        refill::scratch();
    }
    make_chunk(host, size)
}

fn make_chunk(host: &Host, size: u64) -> Option<Chunk> {
    let (buffer, data) = scratch_buffer(host, size)?;
    name(&buffer, || "list scratch".into());
    // SAFETY: a live buffer.
    let gpu = unsafe { buffer.GetGPUVirtualAddress() };
    // SAFETY: as above; a plain query.
    let card = unsafe {
        let mut heap = D3D12_HEAP_PROPERTIES::default();
        buffer.GetHeapProperties(Some(&mut heap), None).is_ok() && heap.Type.0 == 5 // GPU_UPLOAD
    };
    ALIVE[1].fetch_add(1, Ordering::Relaxed);
    ALIVE[2].fetch_add(size, Ordering::Relaxed);
    Some(Chunk {
        buffer,
        data: data as usize,
        gpu,
        card,
    })
}

/// A list is done with `chunks` (it was reset after its submissions ran,
/// or dropped): kept for the next list, or freed past [`SPARE_MOST`] and
/// without the pool.
#[derive(Default)]
pub(crate) struct ScratchChunks(Vec<(Chunk, u64)>);

impl ScratchChunks {
    #[inline]
    pub(crate) const fn new() -> Self {
        Self(Vec::new())
    }

    pub(crate) fn append(&mut self, other: &mut Self) {
        self.0.append(&mut other.0);
    }
}

pub(crate) fn give_chunks_batched(chunks: ScratchChunks) {
    give_chunks(chunks.0);
}

fn give_chunks(chunks: Vec<(Chunk, u64)>) {
    if chunks.is_empty() {
        return;
    }
    let mut freed = Vec::new();
    {
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        for (chunk, size) in chunks {
            match spare.give(chunk, size, SPARE_MOST) {
                None => {
                    ALIVE[3].fetch_add(1, Ordering::Relaxed);
                    ALIVE[4].fetch_add(size, Ordering::Relaxed);
                }
                Some(chunk) => {
                    ALIVE[1].fetch_sub(1, Ordering::Relaxed);
                    ALIVE[2].fetch_sub(size, Ordering::Relaxed);
                    freed.push(chunk);
                }
            }
        }
    }
    // Freed outside the lock.
    drop(freed);
}

/// What the host keeps for copies in the card's own memory
/// ([`crate::shadow::cards`]): three lists of ours and the compare.
struct CardWork {
    /// Before a submission's lists: what changed on the copies' CPU side
    /// goes to their card side. Those not in use: a plan takes one and
    /// gives it back when its submission has run (`Host::card_done`), so
    /// that submissions sent ahead ([`late`]) each have their own.
    sync: Vec<Prelude>,
    /// After them, in the same submission: the compare of the declared
    /// ranges with their bytes from before. As `sync`.
    check: Vec<Prelude>,
    /// After it ran: the pieces that differ come down.
    fetch: Prelude,
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    /// One dword per piece compared, set where the piece differs: PC
    /// memory, mapped (buffer, mapping, bytes).
    differs: (ID3D12Resource, usize, u64),
    /// Where the pieces that differ are fetched to: PC memory, mapped.
    fetched: Option<(ID3D12Resource, usize, u64)>,
    /// The dwords of `differs` taken by plans whose results were not read
    /// yet.
    taken: u32,
    /// Plans made and not done with (`Host::card_done`).
    out: u32,
    /// The fetch inside flights ([`inflight_fetch`]), if it is on and was
    /// made.
    inflight: Option<CardInflight>,
}

/// What the fetch inside flights needs ([`inflight_fetch`], [`CARD_FETCH`]).
struct CardInflight {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    /// PC memory, mapped (buffer, mapping, bytes): dword 0 the counter of
    /// tickets, then one dword per dword of `CardWork::differs`, the entry
    /// of that piece.
    table: (ID3D12Resource, usize, u64),
    /// PC memory, mapped (buffer, mapping, slots of [`INFLIGHT_SLOT`]
    /// bytes): where the pieces come down.
    fetched: (ID3D12Resource, usize, u32),
    /// Every ticket below it belongs to a landed flight: its slot may be
    /// written over. Raised by the thread that lands flights; read when a
    /// compare's list is recorded (an older value only gives fewer slots).
    landed: u32,
    /// What fetches the old way brought (copy, offsets, and the highest
    /// send whose lists were surely on the queue ahead of the fetch: its
    /// order of the queue less one). A flight sent at or before that ran
    /// ahead of the fetch, so the CPU's side holds those bytes as the card
    /// had them after the flight, or newer: the flight's own slot is older
    /// there and is not merged there. Dropped once every flight sent up to
    /// it has landed.
    brought: Vec<(std::sync::Arc<crate::shadow::Shadow>, usize, usize, u64)>,
}

// SAFETY: D3D12 objects (free-threaded) and persistent mappings, used only
// under the submission lock.
unsafe impl Send for CardWork {}

static CARD_WORK: Mutex<Option<CardWork>> = Mutex::new(None);

pub(crate) fn root_param_constants(
    shader_register: u32,
    num_32bit_values: u32,
) -> D3D12_ROOT_PARAMETER {
    D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            Constants: D3D12_ROOT_CONSTANTS {
                ShaderRegister: shader_register,
                RegisterSpace: 0,
                Num32BitValues: num_32bit_values,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

pub(crate) fn root_param_descriptor(
    parameter_type: D3D12_ROOT_PARAMETER_TYPE,
    shader_register: u32,
) -> D3D12_ROOT_PARAMETER {
    D3D12_ROOT_PARAMETER {
        ParameterType: parameter_type,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR {
                ShaderRegister: shader_register,
                RegisterSpace: 0,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

/// Serializes and creates a root signature from `params` without relying on
/// HLSL `[RootSignature(...)]`, which Wine's `vkd3d-shader` drops.
pub(crate) fn root_signature_from_params(
    device: &ID3D12Device,
    params: &[D3D12_ROOT_PARAMETER],
) -> windows::core::Result<ID3D12RootSignature> {
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        NumStaticSamplers: 0,
        pStaticSamplers: std::ptr::null(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
    };
    // SAFETY: `desc` points at the live `params` slice and the serialized
    // blob bytes are consumed completely before `blob` is dropped.
    unsafe {
        let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        device.CreateRootSignature(0, bytes)
    }
}

pub(crate) fn card_compare_root_signature(
    device: &ID3D12Device,
) -> windows::core::Result<ID3D12RootSignature> {
    root_signature_from_params(
        device,
        &[
            root_param_constants(0, 6),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
        ],
    )
}

/// [`CARD_FETCH`]'s root signature: 8 constants, the copy, the tickets'
/// table, the slots and the compare's results.
pub(crate) fn card_fetch_root_signature(
    device: &ID3D12Device,
) -> windows::core::Result<ID3D12RootSignature> {
    root_signature_from_params(
        device,
        &[
            root_param_constants(0, 8),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 2),
        ],
    )
}

/// The compare of a declared range of a copy in the card's memory with
/// its bytes from before, a group of 64 threads per 64 KiB piece (cut at
/// multiples of 64 KiB of title memory, as `Shadow::card_piece` cuts
/// them): `differs` gets a dword per piece, 1 where a byte differs. The
/// constants: the first piece, where the copy starts in its piece 0, the
/// copy's buffer in bytes (a multiple of 64 KiB), the pieces, the first
/// piece's dword in `differs` in bytes, and 0 (the hashes are stored) or
/// else compared with those stored (2: and then stored). `hashes` holds
/// 16 bytes per piece: the hash of its bytes when they were last sent up
/// (or hashed whole, the first time). The offsets are widened to 16 bytes;
/// buffers are multiples of 64 KiB, and a piece flagged for a byte just
/// outside the range costs a fetch that finds nothing.
///
/// The threads take the piece's 16-byte steps in turn, 64 each, and their
/// hashes are summed. One thread per piece made 4,096 loads one after the
/// other, so a pass took milliseconds however few its pieces, and a wide
/// one left the card's load units waiting. A change in the steps of one
/// thread always changes that thread's hash; the last mixing keeps changes
/// in several threads from cancelling out in the sum.
/// Written with structured buffers of dwords, the root signature
/// [`card_compare_root_signature`]'s, a group's hashes summed by its first
/// thread from shared memory, no atomics there: the author's
/// `ByteAddressBuffer`/`Load4` form and embedded root signature are not
/// taken by Wine's own compiler (vkd3d-shader, `D3DCOMPILER_DLL=`); under Wine
/// Microsoft's is loaded. Whether Wine's takes the shared memory and
/// the group barrier is not checked. A compile failure turns copies in the
/// card's memory off (`make_card_work`).
/// shortcut: the final mixing is not one-to-one, so a change in one thread's
/// steps changes its hash before that mixing, not certainly after it.

pub(crate) const CARD_COMPARE_WIDE: &str = r#"
cbuffer Span : register(b0) {
    uint first;
    uint skew;
    uint size;
    uint pieces;
    uint out_at;
    uint compare;
};
StructuredBuffer<uint> now : register(t0);
RWStructuredBuffer<uint> hashes : register(u0);
RWStructuredBuffer<uint> differs : register(u1);
groupshared uint4 part[64];
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint t : SV_GroupIndex) {
    uint piece = first + group.x;
    uint lo = piece * 65536u;
    lo = lo > skew ? lo - skew : 0u;
    uint hi = min((piece + 1u) * 65536u - skew, size);
    lo = lo & ~15u;
    hi = (hi + 15u) & ~15u;
    uint4 h = uint4(0x9E3779B9u, 0x85EBCA6Bu, 0xC2B2AE35u, 0x27D4EB2Fu) ^ ((t + 1u) * 0x9E3779B1u);
    [loop]
    for (uint at = lo + t * 16u; at < hi; at += 1024u) {
        uint w = at / 4u;
        uint4 v = uint4(now[w], now[w + 1u], now[w + 2u], now[w + 3u]);
        h = (h ^ v) * uint4(0x01000193u, 0x9E3779B1u, 0x85EBCA77u, 0xC2B2AE3Du);
        h = h.yzwx ^ (h >> 15);
    }
    // Two rounds in which every word goes into every other.
    h = (h ^ (h >> 16)) * 0x85EBCA6Bu;
    h += h.yzwx;
    h = (h ^ (h >> 13)) * 0xC2B2AE35u;
    h += h.zwxy;
    h ^= h >> 16;
    part[t] = h;
    GroupMemoryBarrierWithGroupSync();
    if (t != 0u || group.x >= pieces) return;
    uint4 all = uint4(0u, 0u, 0u, 0u);
    [loop]
    for (uint i = 0u; i < 64u; i++) {
        all += part[i];
    }
    uint hw = piece * 4u;
    if (compare != 0u) {
        uint4 old = uint4(hashes[hw], hashes[hw + 1u], hashes[hw + 2u], hashes[hw + 3u]);
        differs[(out_at / 4u) + group.x] = any(all != old) ? 1u : 0u;
        if (compare == 2u) {
            hashes[hw] = all.x;
            hashes[hw + 1u] = all.y;
            hashes[hw + 2u] = all.z;
            hashes[hw + 3u] = all.w;
        }
    } else {
        hashes[hw] = all.x;
        hashes[hw + 1u] = all.y;
        hashes[hw + 2u] = all.z;
        hashes[hw + 3u] = all.w;
    }
}
"#;

/// Whether the pieces a flight's compare flags come down to the PC inside
/// the flight itself: with [`late`].
///
/// With the relay the thread that lands flights fetched the flagged pieces
/// with a list of its own on the host's queue, the one the submitting
/// thread keeps filling: the fetch ran behind every flight sent meanwhile.
/// Measured on an RTX 3070 Laptop: 140.9 ms a frame of that thread waiting
/// for fetches, for 63 pieces (3.2 MB) in about five fetches, some 28 ms a
/// fetch spent queued behind newer flights; and the submitting thread
/// waited 81.7 ms a frame in "title memory read" settles for that thread.
///
/// So the compare's list does the fetch: right behind the
/// compare, [`CARD_FETCH`] copies each piece it flagged into a slot of a
/// buffer in the PC's memory ([`CardInflight`]), so when the flight's fence
/// is reached its bytes are there, and the landing merges them
/// (`Shadow::card_merge_relay`) with no list, signal or wait of its own.
/// The merge's "fetched after" is the flight's own send number
/// (`CardPlan::sent_as`): see [`Host::relay_card_back`] for why that is
/// exact and when a landing falls back to the old fetch.
///
/// One run (RTX 5090, fetching inside flights): 1,446 pieces (89 MB) a frame merged with no
/// fetch of their own, none fetched the old way, none overflowing the
/// slots; the relay's waits for fetches went from 78.8 ms a frame (in an earlier run) to
/// 0, the settles for title memory read from 77 to 44 ms a frame, the frame
/// from 255-310 ms to 210-232 ms, the picture right. What it costs where
/// nothing is flagged: one dispatch of one group per compared piece, behind
/// the compare in the same list, that writes the piece's table entry.
fn inflight_fetch() -> bool {
    late()
}

/// The bytes of the PC's memory pieces fetched inside flights go to
/// ([`inflight_fetch`]): 64 MiB, 1,024 slots ([`inflight_slots`]). A
/// flight whose flagged pieces find no free slot lands the old way.
const INFLIGHT_FETCH_BYTES: u64 = 64 << 20;

/// A slot of [`CARD_FETCH`]: a 64 KiB piece as the compare cuts it, widened
/// to 16 bytes at both ends (one more 16-byte step where the copy does not
/// start at a multiple of 16 in its piece).
pub(crate) const INFLIGHT_SLOT: u64 = (64 << 10) + 16;

/// The slots for `bytes` asked of [`INFLIGHT_FETCH_BYTES`]: one per 64 KiB,
/// rounded down to a power of two (at least 1, at most 2^15: the shader's
/// byte offsets into the slots are 32-bit), so that
/// `ticket % slots` runs on without a jump when the 32-bit ticket wraps
/// (2^32 is a multiple of it; with 1,023 slots it would jump by 4 and two
/// tickets in the air could share a slot). The buffer is `slots` times
/// [`INFLIGHT_SLOT`], a little over `bytes`.
pub(crate) fn inflight_slots(bytes: u64) -> u32 {
    let wanted = (bytes >> 16).clamp(1, 1 << 15);
    1u32 << (63 - wanted.leading_zeros())
}

/// [`CARD_FETCH`]'s table entry for a piece the compare did not flag.
pub(crate) const INFLIGHT_NONE: u32 = 0xffff_ffff;

/// Where piece `i` of `span` starts in its [`CARD_FETCH`] slot, as an
/// offset of the copy: the compare's lower bound of the piece, widened down
/// to 16 bytes ([`CARD_COMPARE_WIDE`], before clamping to the declared range).
/// What `Shadow::card_piece` gives for the piece lies at or above it, and
/// within [`INFLIGHT_SLOT`] of it.
pub(crate) fn inflight_piece_from(span: &crate::shadow::CardSpan, i: u32) -> usize {
    let lo = (span.first + i) as usize * 65536;
    let lo = lo.saturating_sub(span.skew as usize);
    lo & !15
}

/// Whether the ticket `k` of [`CARD_FETCH`]'s counter gets a slot, with
/// every ticket below `floor` landed and `slots` slots: the slot is
/// `k % slots`. The tickets of flights still in the air are at or above
/// `floor` (they are taken in the order the compares run, which is the
/// line's: two compares on different host queues are ordered by a wait,
/// [`meet`]; and flights land in the line's order), so two that get a
/// slot are fewer than `slots` apart and never share one. The arithmetic
/// of the shader.
pub(crate) fn inflight_gets_slot(k: u32, floor: u32, slots: u32) -> bool {
    k.wrapping_sub(floor) < slots
}

/// The fetch inside a flight ([`inflight_fetch`]), run in the compare's list
/// right behind the compare of a declared range (a UAV barrier between):
/// one group per piece (looping where a range has more than 65,535); where
/// `differs` flags the piece, its first thread takes a ticket of the
/// counter (`table`'s dword 0) and, if [`inflight_gets_slot`], the group
/// copies the piece, cut and widened as the compare hashes it, into slot
/// `ticket % slots` of `fetched`. Every piece's entry in `table` (dword 1 +
/// its dword in `differs`) is written: the ticket, also one that got no
/// slot (the landing repeats the test with the plan's `landed`), or
/// [`INFLIGHT_NONE`].
/// Written as [`CARD_COMPARE_WIDE`] is (structured buffers of dwords, the root
/// signature [`card_fetch_root_signature`]'s), not as the author's
/// `ByteAddressBuffer` form with an embedded root signature, which Wine's
/// own compiler does not take.
pub(crate) const CARD_FETCH: &str = r#"
#define SLOT 65552u
#define NONE 0xffffffffu
cbuffer Span : register(b0) {
    uint first;    // the first piece
    uint skew;     // where the copy starts in its piece 0
    uint size;     // the copy's buffer, in bytes (a multiple of 64 KiB)
    uint pieces;
    uint out_at;   // the first piece's dword in `differs`, in bytes
    uint landed;   // every ticket below it is landed
    uint slots;    // slots of `fetched`
    uint groups;   // groups dispatched
};
StructuredBuffer<uint> now : register(t0);
RWStructuredBuffer<uint> differs : register(u0);
RWStructuredBuffer<uint> table : register(u1);
RWStructuredBuffer<uint> fetched : register(u2);
groupshared uint ticket;
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint t : SV_GroupIndex) {
    [loop]
    for (uint i = group.x; i < pieces; i += groups) {
        if (t == 0u) {
            uint entry = NONE;
            if (differs[(out_at / 4u) + i] != 0u) {
                uint k;
                InterlockedAdd(table[0], 1u, k);
                entry = k;
            }
            table[1u + (out_at / 4u) + i] = entry;
            ticket = entry;
        }
        GroupMemoryBarrierWithGroupSync();
        uint k = ticket;
        GroupMemoryBarrierWithGroupSync();
        if (k != NONE && (k - landed) < slots) {
            uint piece = first + i;
            uint lo = piece * 65536u;
            lo = lo > skew ? lo - skew : 0u;
            uint hi = min((piece + 1u) * 65536u - skew, size);
            lo = lo & ~15u;
            hi = (hi + 15u) & ~15u;
            uint into = (k % slots) * (SLOT / 4u);
            [loop]
            for (uint at = lo + t * 16u; at < hi; at += 1024u) {
                uint w = at / 4u;
                uint d = into + (at - lo) / 4u;
                fetched[d] = now[w];
                fetched[d + 1u] = now[w + 1u];
                fetched[d + 2u] = now[w + 2u];
                fetched[d + 3u] = now[w + 3u];
            }
        }
    }
}
"#;

/// Since the last frame-rate line, of our own passes over copies in the
/// card's memory: hash passes after ranges were sent up, the pieces they
/// hashed, and compare passes after the lists.
static CARD_PASSES: [std::sync::atomic::AtomicU64; 3] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// One declared range of a copy in the card's memory, in a submission.
struct CardRange {
    shadow: std::sync::Arc<crate::shadow::Shadow>,
    /// As declared (title addresses), for the statistics.
    declared: (usize, usize),
    span: crate::shadow::CardSpan,
    /// Its first piece's dword in the compare's results.
    at: u32,
    /// Whether the card compares it; else every piece is fetched.
    compared: bool,
}

/// What a submission does for copies in the card's memory.
struct CardPlan {
    ranges: Vec<CardRange>,
    /// The compare, run after the submission's lists.
    check: Option<ID3D12CommandList>,
    /// The copies whose card side was brought up to date, alive until the
    /// submission has run.
    _synced: Vec<std::sync::Arc<crate::shadow::Shadow>>,
    /// The lists of ours the plan recorded (whether the compare, the
    /// list), given back by `Host::card_done`.
    lists: Vec<(bool, Prelude)>,
    /// With [`late`], the number of this plan's send of changed ranges
    /// (`QUEUE_ORDER`); else 0.
    sent_as: u64,
    /// Whether the compare's list fetches the flagged pieces itself
    /// ([`inflight_fetch`]): every compared range has its [`CARD_FETCH`].
    inflight: bool,
    /// The `CardInflight::landed` its [`CARD_FETCH`] was told: which of its
    /// tickets got a slot ([`inflight_gets_slot`]).
    inflight_landed: u32,
}

/// What made a copy or fill step (`Step::Copy`, `Step::Fill`), for the
/// steps' counts (`crate::safecopy::steps_line`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StepFrom {
    /// The title's buffer-region copy (`list.rs`, `copy_buffer_region`).
    CopyRegion,
    /// The title's copy of a whole buffer (`list.rs`, `copy_resource`).
    CopyResource,
    /// A constant buffer view in a descriptor table (`draw.rs`).
    FillTable,
    /// A root constant buffer view not on 256 bytes (`draw.rs`,
    /// `root_view`).
    FillRoot,
    /// A block the list handed out to the title (`draw.rs`,
    /// `upload_view`).
    FillUpload,
    /// A texture copy's source footprint in a buffer (`list.rs`).
    FillFootprint,
}

impl StepFrom {
    #[cfg(feature = "diagnostics")]
    pub(crate) const N: usize = 6;
    #[cfg(feature = "diagnostics")]
    pub(crate) const ALL: [StepFrom; Self::N] = [
        Self::CopyRegion,
        Self::CopyResource,
        Self::FillTable,
        Self::FillRoot,
        Self::FillUpload,
        Self::FillFootprint,
    ];

    #[cfg(feature = "diagnostics")]
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::CopyRegion => "title buffer-region copies",
            Self::CopyResource => "title whole-buffer copies",
            Self::FillTable => "fills for table constant views",
            Self::FillRoot => "fills for root constant views not on 256 bytes",
            Self::FillUpload => "fills of upload blocks",
            Self::FillFootprint => "fills of texture copy footprints",
        }
    }
}

/// One piece of submission-time work, in recorded order.
enum Step {
    /// A copy into title memory (destination, source, bytes, what made
    /// it): the title's buffer copies, which later refreshes must see.
    Copy(usize, usize, usize, StepFrom),
    /// A copy of title memory into the list's own upload memory
    /// (destination, source, bytes, what made it).
    Fill(usize, usize, usize, StepFrom),
    /// Brings a range (address, bytes) of a buffer's host copy up to date:
    /// once per submission, whichever lists ask, until a `Copy` or `Run`
    /// intervenes. With who asked (diagnostics, `crate::askwhy`).
    Refresh(std::sync::Arc<crate::shadow::Shadow>, usize, usize, Ask),
    /// Work that may write title memory.
    Run(Box<dyn Fn() + Send>),
    /// Work that writes host memory only.
    Host(Box<dyn Fn() + Send>),
    /// Work that writes host memory only, reading title memory `(address, bytes)`.
    HostRead(usize, usize, Box<dyn Fn() + Send>),
    /// Shaders write a range (address, bytes) of a buffer's host copy.
    GpuWrite(std::sync::Arc<crate::shadow::Shadow>, usize, usize),
    /// Brings exactly a range (address, bytes) of a buffer's host copy up
    /// to date, copied whole from title memory with nothing asked of the
    /// guards: a root view read by the engine's size (`crate::rootsize`).
    /// The checks of submissions sent ahead ([`late`]) take it as a read of
    /// title memory, as they take a `Refresh`; it is never done on the card
    /// behind the flights ([`plan_card_order`]).
    Exact(std::sync::Arc<crate::shadow::Shadow>, usize, usize, Ask),
}

/// Host copies whose card buffer is the layer's
/// (`crate::shadow::Shadow::only_held`), held by a list as one
/// ([`HostList::hold_owned_batch`]): the heap pass's (`crate::draw`), some
/// 6,000 copies a frame that change seldom. Held one by one, each went
/// through the list's lock and map and into the submission's [`Touch`]
/// anew; a batch is built when the set changes and each list holds it
/// once.
pub(crate) struct OwnedBatch {
    shadows: Box<[std::sync::Arc<crate::shadow::Shadow>]>,
    /// The copies' pointers, sorted, each once: what a [`Touch`] keeps of
    /// the batch. In an `Arc` of their own, so that a submission's plan
    /// shares them and holds no copy past the list's reset.
    keys: std::sync::Arc<[usize]>,
    /// The bytes of the batch's spans, summed (for the pass's log).
    span_bytes: u64,
}

impl OwnedBatch {
    /// A batch of `entries`: each copy with the range `[from, to)` asked of
    /// it.
    pub(crate) fn new(
        entries: Vec<(std::sync::Arc<crate::shadow::Shadow>, u64, u64)>,
    ) -> std::sync::Arc<Self> {
        let span_bytes = entries
            .iter()
            .map(|(_, from, to)| to.saturating_sub(*from))
            .sum();
        let mut keys: Vec<usize> = entries
            .iter()
            .map(|(s, _, _)| std::sync::Arc::as_ptr(s) as usize)
            .collect();
        keys.sort_unstable();
        keys.dedup();
        std::sync::Arc::new(OwnedBatch {
            shadows: entries.into_iter().map(|(s, _, _)| s).collect(),
            keys: keys.into(),
            span_bytes,
        })
    }

    pub(crate) fn len(&self) -> usize {
        self.shadows.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.shadows.is_empty()
    }

    pub(crate) fn span_bytes(&self) -> u64 {
        self.span_bytes
    }

    pub(crate) fn keys(&self) -> &std::sync::Arc<[usize]> {
        &self.keys
    }

    pub(crate) fn contains_key(&self, key: usize) -> bool {
        self.keys.binary_search(&key).is_ok()
    }
}

/// What a list does on the CPU when it is submitted: copies between host
/// memory regions (title buffers, upload buffers and buffer copies), and
/// the upload buffers its GPU commands read, kept until the list is reset.
#[derive(Default)]
struct Deferred {
    rt_scratch: Vec<(u64, ID3D12Resource)>,
    /// Destination, source, bytes.
    copies: Vec<Step>,
    /// Indices into `copies` of `Step::GpuWrite` entries so `card_before`
    /// scans only declared shader writes without walking thousands of refreshes.
    gpu_writes: Vec<usize>,
    uploads: Vec<ID3D12Resource>,
    /// The bytes of `uploads` (counted in [`ALIVE`] while they are held).
    upload_bytes: u64,
    /// Host objects the list's commands name (pipelines, root signatures,
    /// descriptor heaps): the title may release its objects before it
    /// submits the list.
    kept: Vec<windows::core::IUnknown>,
    /// The objects of `kept`, by interface pointer: each is kept once
    /// however often the list's commands name it.
    kept_ids: FastSet<usize>,
    /// Private, zero-extended root snapshots. Return only after completion.
    padded_roots: Vec<crate::heaps::copies::Root>,
    /// Host copies whose card buffer is the layer's that the list's commands
    /// read or write, each once, by pointer ([`HostList::hold_copy`]).
    copies_held: FastMap<usize, std::sync::Arc<crate::shadow::Shadow>>,
    /// The host buffers of those the list's commands write
    /// ([`HostList::writes_copy`]).
    copies_written: FastSet<usize>,
    /// Batches of such copies the list holds, each once
    /// ([`HostList::hold_owned_batch`]); a copy already in a held batch is not
    /// added to `copies_held` later, though one held earlier may appear in both.
    held_batches: Vec<std::sync::Arc<OwnedBatch>>,
    /// What else the list's commands need alive until it has run: a DLSS
    /// feature it evaluated (`crate::dlss`).
    held: Vec<Box<dyn std::any::Any + Send>>,
    probes: Vec<crate::lighting_probe::Probe>,
    lighting_ops: Vec<String>,
    irradiance_pair: crate::lighting_probe::guard::Pair,
    /// Buffer ranges refreshed since the last title copy (host copy,
    /// address, bytes): refreshing them again would find the same bytes.
    refreshed: FastSet<(usize, usize, usize)>,
    /// Textures the list has used ([`HostList::first_use`]).
    textures: FastSet<usize>,
    /// Bottom-of-pipe writes, done once the list has run: address, what,
    /// bytes.
    writes: Vec<(usize, crate::queue::Written, usize)>,
    /// Textures read back (texture to buffer copies), done once the list
    /// has run: the host buffer the list copies the texels into, the title
    /// memory they go to, the bytes of a row, the rows, the title's row
    /// pitch.
    backs: Vec<(ID3D12Resource, usize, [usize; 3])>,
    /// For `crate::copyback`: the textures the list moved into a write
    /// state, by resource, with their host copies.
    wrote: FastMap<usize, std::sync::Arc<crate::resource::HostTexture>>,
    /// For `crate::copyback`: the copies into textures' readback buffers
    /// recorded behind the list's submission, counted once it has run.
    texture_backs: Vec<crate::copyback::Back>,
    /// For `crate::copyback`: the ranges of readback objects the list
    /// declared written, grouped by the copy for each generation.
    readbacks: Vec<crate::copyback::readbacks::Writes>,
    /// For `crate::copyback`: the copies of readback objects recorded
    /// behind the list's submission, landed once it has run.
    readback_backs: Vec<crate::copyback::readbacks::Back>,
    /// Whether the indirect-work budget is zeroed for this recording (a
    /// step on the CPU, or in the list for the card's copy).
    budget_zeroed: bool,
    /// The bytes of the indirect scratch buffer the clamps of this
    /// recording wrote, from its start ([`HostList::indirect_slot`]).
    indirect_used: u64,
    /// Buffer objects (`crate::bufobj`) the list used while a write lock
    /// on them was open, each once: their bytes go up at its submission.
    open_uses: Vec<std::sync::Arc<crate::bufobj::Object>>,
    /// Fills of table constant views done at the list's close instead of
    /// as steps (`crate::fillclose`).
    at_close: crate::fillclose::AtClose,
    /// Diagnostics: the constants the list reads in the heap view, and
    /// their bytes at its submission (`crate::constcheck`).
    #[cfg(feature = "diagnostics")]
    heap_constants: crate::constcheck::Held,
    /// Diagnostics, with the fed heap's check: the ranges of the fed heap
    /// the list's binds read, compared at its submission with what went up
    /// (`crate::heapfeed::Reads`).
    #[cfg(feature = "diagnostics")]
    fed_reads: crate::heapfeed::Reads,
    /// The list ends at a bottom-of-pipe value write that a queue may wait
    /// for (`crate::list`'s cut at such a write): its submission signals
    /// the host queue's fence right behind it ([`Host::submit`]).
    ends_at_write: bool,
}

impl Deferred {
    fn untouched(&self) -> bool {
        self.copies.is_empty()
            && self.uploads.is_empty()
            && self.kept.is_empty()
            && self.padded_roots.is_empty()
            && self.copies_held.is_empty()
            && self.held_batches.is_empty()
            && self.held.is_empty()
            && self.probes.is_empty()
            && self.textures.is_empty()
            && self.writes.is_empty()
            && self.backs.is_empty()
            && self.at_close.is_empty()
    }

    /// Stricter than the cut heuristic. Check before close-time fills or
    /// submission steps can drain the evidence of work.
    fn empty_for_submit(&self) -> bool {
        self.untouched()
            && self.gpu_writes.is_empty()
            && self.upload_bytes == 0
            && self.kept_ids.is_empty()
            && self.lighting_ops.is_empty()
            && self.refreshed.is_empty()
            && self.wrote.is_empty()
            && self.texture_backs.is_empty()
            && self.readbacks.is_empty()
            && self.readback_backs.is_empty()
            && !self.budget_zeroed
            && self.indirect_used == 0
            && self.open_uses.is_empty()
            && !self.ends_at_write
    }

    /// Holds `buffer` (`size` bytes of upload memory) until the list is
    /// reset.
    fn hold_upload(&mut self, buffer: ID3D12Resource, size: u64) {
        ALIVE[6].fetch_add(1, Ordering::Relaxed);
        ALIVE[7].fetch_add(size, Ordering::Relaxed);
        self.upload_bytes += size;
        self.uploads.push(buffer);
    }
}

impl Deferred {
    /// What dropping it and taking a new one did, keeping the containers'
    /// capacity ([`Reuse`]): the counts of [`Drop`] first, then each field
    /// in the order of its declaration, the order they were dropped in.
    fn clear(&mut self) {
        let Deferred {
            rt_scratch,
            copies,
            gpu_writes,
            uploads,
            upload_bytes,
            kept,
            kept_ids,
            padded_roots,
            copies_held,
            copies_written,
            held_batches,
            held,
            probes,
            lighting_ops,
            irradiance_pair,
            refreshed,
            textures,
            writes,
            backs,
            wrote,
            texture_backs,
            readbacks,
            readback_backs,
            budget_zeroed,
            indirect_used,
            open_uses,
            at_close,
            #[cfg(feature = "diagnostics")]
            heap_constants,
            #[cfg(feature = "diagnostics")]
            fed_reads,
            ends_at_write,
        } = self;
        ALIVE[6].fetch_sub(uploads.len() as u64, Ordering::Relaxed);
        ALIVE[7].fetch_sub(*upload_bytes, Ordering::Relaxed);
        copies.reuse();
        gpu_writes.reuse();
        uploads.reuse();
        *upload_bytes = 0;
        crate::rt::return_scratch(rt_scratch);
        kept.reuse();
        kept_ids.reuse();
        crate::heaps::copies::Root::recycle(padded_roots);
        copies_held.reuse();
        copies_written.reuse();
        held_batches.reuse();
        held.reuse();
        probes.reuse();
        lighting_ops.reuse();
        *irradiance_pair = Default::default();
        refreshed.reuse();
        textures.reuse();
        writes.reuse();
        backs.reuse();
        wrote.reuse();
        texture_backs.reuse();
        readbacks.reuse();
        readback_backs.reuse();
        *budget_zeroed = false;
        *indirect_used = 0;
        open_uses.reuse();
        at_close.reuse();
        #[cfg(feature = "diagnostics")]
        heap_constants.reuse();
        #[cfg(feature = "diagnostics")]
        fed_reads.reuse();
        *ends_at_write = false;
    }
}

/// The most bytes of capacity one container of a list's ([`Deferred`],
/// `crate::draw::State`) keeps across the list's reset; one that grew
/// past it is let go and starts empty, as every one did before. A list's
/// reset dropped every container, and each recording grew them again
/// (a run's profile: heap allocation 6% of the recording threads'
/// samples, with the vectors' and maps' growth among it). The bound keeps
/// one large recording from holding its memory for the run on a host list
/// that later records little (host lists move between the title's lists
/// through `crate::list`'s idle ones; rtoff1 had 887 alive), and bounds
/// what clearing a map costs (it walks the map's whole capacity). Not
/// measured: how large lists' containers grow.
pub(crate) const KEEP_BYTES: usize = 256 << 10;

/// The per-list maps' and sets' hasher: their keys are pointers,
/// addresses and small numbers the layer makes, each mixed once
/// (`crate::descriptor::stage::KeyHasher`) in place of SipHash.
pub(crate) type FastHash = std::hash::BuildHasherDefault<crate::descriptor::stage::KeyHasher>;
pub(crate) type FastMap<K, V> = std::collections::HashMap<K, V, FastHash>;
pub(crate) type FastSet<K> = std::collections::HashSet<K, FastHash>;

/// Emptied for the next use, with its capacity kept up to [`KEEP_BYTES`].
/// The elements are dropped in the same order either way.
pub(crate) trait Reuse {
    fn reuse(&mut self);
}

impl<T> Reuse for Vec<T> {
    fn reuse(&mut self) {
        if self.capacity().saturating_mul(std::mem::size_of::<T>()) > KEEP_BYTES {
            *self = Vec::new();
        } else {
            self.clear();
        }
    }
}

impl<K, V, S: Default> Reuse for std::collections::HashMap<K, V, S> {
    fn reuse(&mut self) {
        if self
            .capacity()
            .saturating_mul(std::mem::size_of::<(K, V)>())
            > KEEP_BYTES
        {
            *self = Self::default();
        } else {
            self.clear();
        }
    }
}

impl<K, S: Default> Reuse for std::collections::HashSet<K, S> {
    fn reuse(&mut self) {
        if self.capacity().saturating_mul(std::mem::size_of::<K>()) > KEEP_BYTES {
            *self = Self::default();
        } else {
            self.clear();
        }
    }
}

impl Drop for Deferred {
    fn drop(&mut self) {
        ALIVE[6].fetch_sub(self.uploads.len() as u64, Ordering::Relaxed);
        ALIVE[7].fetch_sub(self.upload_bytes, Ordering::Relaxed);
    }
}

/// Whether a queue's submissions go to the card without a wait for each:
/// always but in the timing run (`JAXE_GPU_TIMING`, which waits for
/// every list on its own).
///
/// Every submission was prepared, sent, waited for and copied back before
/// the next one was looked at, so the card stood idle while we prepared
/// and we stood idle while it ran: in one run a frame of 446 ms is 134 ms of
/// preparing, 194 ms of waiting and 78 ms of copying back, one after the
/// other, on the one thread that submits.
///
/// So a queue's submission is sent and joins a line of "flights"
/// ([`Flight`]); the thread goes on to the next one while the card runs.
/// A thread of its own ([`relay_worker`]) lands flights as soon as the
/// card has run them, in the order they were sent and without the
/// submission lock: it fetches and merges what their shaders wrote to
/// copies in the card's memory, compares and merges the other copies,
/// frees the flights' ranges, and then does their read-backs, their
/// bottom-of-pipe writes and the fence signals behind them, in the line's
/// order. The submitting thread meanwhile prepares and sends the next
/// submissions. Where the title, or our own preparing, can observe what
/// the flights do, [`Host::settle`] waits until that thread has landed
/// what is in the air. Those points, exactly:
///
/// 1. a synchronous submission of ours ([`Host::execute`]): a read-back or
///    map of a texture, a clear or upload run at once;
/// 2. the next submission reads title memory that a flight's shaders may
///    write: a title buffer copy, a fill of upload memory, a texture's
///    memory, any step that runs code of ours on title memory
///    ([`late_blocked`]); a read that runs no code of ours waits only
///    until the flights that declared that memory have landed, not for
///    everything in the air (the walls of the first room were found drawn
///    in every run with this and in fewer than half without it);
/// 3. the next submission refreshes a range of a host copy that a flight's
///    shaders may write, the title wrote a page of it since it was last
///    copied, and the bytes the title changed cannot be put in beside the
///    flights' writes ([`stale_under_flights`], below);
/// 4. a queue stands at a wait for a memory value that no flight's
///    bottom-of-pipe write is known to satisfy, at an address a flight may
///    write ([`late_met`]);
/// 5. the title blocks on a fence without an event;
/// 6. the flights hold [`LATE_MOST`] host lists: it waits until there are
///    fewer, not until there are none.
///
/// What the title is told (bottom-of-pipe writes, fence values) is told
/// when the card has really run the work, later than before and never
/// earlier; a fence signalled on a queue while flights are in the air is
/// set behind them. A wait for a memory value that a flight's
/// bottom-of-pipe write satisfies counts as met: the waiting part goes to
/// the card behind the fence signal right after the list that ends at the
/// write (the flight's own signal for a write no wait had named when it
/// was recorded), which is the order the wait asks for.
///
/// With every settle done on the thread that holds the submission lock
/// (wait for everything in the air, copy back with the card standing, only
/// then go on preparing) the frame stayed a relay: the card worked about
/// 242 ms of it and one thread prepared, waited and copied back for about
/// 220. What makes landing on another thread safe is in
/// `crate::shadow`'s notes on the relay (ranges counted per flight; a merge that never
/// stores into memory the card may be writing; sends to card copies
/// numbered) and here: flights land in the order of [`LINE`] by one
/// thread, so a later flight's results never reach title memory before an
/// earlier flight's; the compare on the card stores the hash it made, so
/// each flight's compare flags exactly what changed since the compare
/// before it, however late the pieces are fetched; the fetch goes to the
/// queue under [`QUEUE_ORDER`], which says which sends of title bytes the
/// card had received when it ran.
///
/// Where the title wrote a page that lies in a range a flight's shaders
/// may write, the bytes the title changed are found (the page as it is now
/// against what the copy held when the flight was prepared) and put into
/// the copy, and only those: what the flight's shaders write beside them
/// stays (`Shadow::merge_under_writes`). The flights are settled for it
/// only where that cannot be done: memory that is not write-watched, or a
/// copy in the card's memory with more changed runs than a submission
/// should send up one by one. Settling there instead settled the flights
/// five times a frame of twelve in one run, each time with the card's work
/// still to wait for: 172 ms a frame of waiting were left of 200. What
/// differs from settling first: a byte both the title and a flight's
/// shader wrote is the title's if the shader wrote it first, the shader's
/// if it wrote it afterwards; settled first it was always the shader's.
/// The title writing a byte a shader of its own is writing is a race on
/// the console too.
///
/// The present is no point where flights are settled either. The copy to
/// the back buffer is sent as a flight of its own (`Host::execute_own`, a
/// list of its own for each present in the air) and the swap chain is told
/// to present behind it; the queue's call returns, and the card finishes
/// the frame while the title records the next one. What is left out with
/// it: the look whether the presented frame is black (diagnostics; it
/// reads the frame back at once). A frame that is saved or listed is
/// presented the old way. Once every second and a half a submission
/// settles the flights all the same, for the sweep that lets idle host
/// objects go (it needs nothing in the air).
///
/// What it assumes beyond today: memory the title rewrites between two of
/// its submissions, without waiting for the first, may be seen by the
/// first's shaders (as on the console, where the card reads title memory
/// when it runs, not when the list is submitted).
pub(crate) fn late() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("JAXE_GPU_TIMING").is_none())
}

/// Told when something joins [`LINE`], for the thread that lands flights
/// ([`late`]); [`LINE_MOVED`] stays the word for the thread that looks at
/// what queues hold.
static RELAY_MOVED: std::sync::Condvar = std::sync::Condvar::new();

/// Settle waiters have different predicates and must all recheck.
static LINE_LANDED: std::sync::Condvar = std::sync::Condvar::new();
/// Only the lander needs to wake when the first batch of lists arrives.
static LISTS_READY: std::sync::Condvar = std::sync::Condvar::new();

/// With [`late`], the order of what we put on the queue: the number of
/// sends of changed ranges to copies in the card's memory so far
/// (`Host::card_before`). Held from the taking of the ranges until their
/// list is on the queue, and while a fetch of pieces goes to the queue: a
/// fetch sent with the count at N ran behind sends 1..N and ahead of every
/// later one.
static QUEUE_ORDER: Mutex<u64> = Mutex::new(0);

/// The relay's last fetch of card copies' pieces on the graphics queue
/// ([`Host::relay_card_back`]): its fence, the value signalled behind it,
/// and the value the compute queue was last told to wait for
/// ([`Host::behind_fetch`]). Set and read with [`QUEUE_ORDER`] held.
struct FetchMark {
    fence: ID3D12Fence,
    value: u64,
    told: u64,
}
// SAFETY: a D3D12 fence (free-threaded).
unsafe impl Send for FetchMark {}
static RELAY_FETCH: Mutex<Option<FetchMark>> = Mutex::new(None);

/// Since the last frame-rate line, of the thread that lands flights
/// ([`late`]): landings, flights landed, microseconds it waited for the
/// card with nothing to land, microseconds it waited for fetches of card
/// copies' pieces, microseconds of landing in all.
static RELAY_STATS: [std::sync::atomic::AtomicU64; 5] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 5];

/// Since the last frame-rate line, with [`inflight_fetch`]: pieces merged
/// from the slots their flights fetched them to, their bytes, landings that
/// went the old way because a plan's pieces overflowed the slots, and
/// landings that fetched the old way (for any reason, overflow too).
static INFLIGHT_STATS: [std::sync::atomic::AtomicU64; 4] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// After a fetch the old way taken with the queue's count at `after`, for
/// plans whose highest send is `landed`: up to which send the notes of
/// sends to card copies may go (`crate::shadow::relay_fetched`).
///
/// Without [`inflight_fetch`] every later merge is of a later fetch, whose
/// count is `after` or more: notes up to `after` are of no use, as before.
/// With it, a flight still in the air, sent before the fetch, merges its
/// own slot with "fetched after" its own send, which may be below `after`:
/// it needs the notes of the sends between, or it takes the title's bytes
/// that went up in them for its shaders' writes and puts its older card
/// bytes over them. (Flights 5, 6, 7 in the air; 5 lands the old way with
/// the count at 7; a title byte went up in send 7 into a piece 6's shaders
/// write; 6 lands from its slot, which holds that byte from before send 7.)
/// So the mark goes only to the landed plans' highest send: every flight
/// still to land was sent after it, and every later fetch the old way
/// takes a count at least that high. (`CardInflight::brought` is another
/// matter: the card's bytes the fetch put in the CPU's side, not the
/// title's.)
pub(crate) fn fallback_fetched_mark(inflight: bool, after: u64, landed: Option<u64>) -> u64 {
    match (inflight, landed) {
        (false, _) => after,
        (true, Some(landed)) => landed.min(after),
        (true, None) => 0,
    }
}

/// The landed mark of [`CARD_FETCH`]'s tickets after ticket `k` landed: one
/// past `k` if that is ahead of `landed`, in wrapping order (tickets in the
/// air are always within 2^31 of the mark), else `landed`.
pub(crate) fn inflight_raise(landed: u32, k: u32) -> u32 {
    let next = k.wrapping_add(1);
    if (next.wrapping_sub(landed) as i32) > 0 {
        next
    } else {
        landed
    }
}

/// With [`inflight_fetch`], after a landing merged (either way): the tickets
/// these plans' fetches took are landed, and their slots may be written
/// over. Plans land in the line's order and tickets are taken in the
/// order the compares run (a UAV barrier opens every compare's list, and
/// two compares on different host queues are ordered by a wait, [`meet`]),
/// which is the line's, so every ticket of a plan in the air is ahead of
/// these.
///
/// The counter is never reset and wraps after 2^32 tickets: the mark is
/// raised in wrapping order ([`inflight_raise`]), and the slots are a power
/// of two, so `k % slots` runs on across the wrap. shortcut: ticket
/// 0xffff_ffff reads as [`INFLIGHT_NONE`]; a flagged piece that draws it
/// copies nothing and its landing goes the old way, once every 2^32.
fn inflight_tickets_landed(plans: &[&CardPlan]) {
    let mut work = CARD_WORK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(work) = work.as_mut() else {
        return;
    };
    let dwords = (work.differs.2 / 4) as usize;
    let Some(inflight) = work.inflight.as_mut() else {
        return;
    };
    // SAFETY: the mapping of the tickets; these plans' fetches have run.
    let table =
        unsafe { std::slice::from_raw_parts((inflight.table.1 as *const u32).add(1), dwords) };
    for plan in plans.iter().filter(|p| p.inflight) {
        for r in plan.ranges.iter().filter(|r| r.compared) {
            for p in 0..r.span.pieces {
                if let Some(&k) = table.get((r.at + p) as usize)
                    && k != INFLIGHT_NONE
                {
                    inflight.landed = inflight_raise(inflight.landed, k);
                }
            }
        }
    }
    // Every flight still to land was sent after these: what fetches the old
    // way brought up to them concerns none of them.
    if let Some(last) = plans.iter().map(|p| p.sent_as).max() {
        inflight.brought.retain(|b| b.3 > last);
    }
}

/// Of the line's things in order (a flight: its host queue and the value
/// signalled on that queue's fence behind it; a write or a signal behind a
/// flight: `None`): how many, from the front, can be landed when the card
/// has reached `completed` on each queue's fence: everything ahead of the
/// first flight it has not run. A later flight never lands before an
/// earlier one, whichever queue each ran on, and what follows a flight (its
/// bottom-of-pipe writes, signals) never before the flight.
fn landable(line: impl Iterator<Item = Option<(usize, u64)>>, completed: [u64; 2]) -> usize {
    line.take_while(|f| f.is_none_or(|(q, f)| f <= completed[q]))
        .count()
}

/// For one plan of copies in the card's memory, with [`late`]: `flags`
/// holds, for every piece of every range of the plan, the copy, the
/// piece's number in the copy and whether the compare flagged it there (or
/// did not run). The pieces to fetch, under whichever range: all of them
/// flagged under any. Two ranges of a plan may hold parts of the same
/// 64 KiB piece; the compare hashes the whole piece for each and stores
/// the hash, so the second of them may find it stored already and not
/// flag it.
fn flagged_pieces(flags: &[(usize, u32, bool)]) -> std::collections::HashSet<(usize, u32)> {
    flags.iter().filter(|f| f.2).map(|f| (f.0, f.1)).collect()
}

/// The most host lists in the air before the submitting thread waits for
/// fewer (128 stopped the submitting thread twice a frame for 92-103 ms in
/// all while the card stood idle 64-113 ms a frame, in three runs;
/// 32 settled the flights three times a
/// frame in one run and 64 still 1.3-1.7 times in another, with 12,919 tables
/// asked and none refused; watch "tables asked, N refused"): their dynamic
/// descriptor slots, upload
/// memory and scratch chunks are held until then, and a frame's lists held
/// all at once ran the slots out before.
const LATE_MOST: usize = 256;

/// Per host copy, the ranges a submission's shaders may write, as declared
/// (address, end).
type Declared = (std::sync::Arc<crate::shadow::Shadow>, Vec<(usize, usize)>);

/// Per host copy, ranges (address, end) a submission's card copies wrote
/// from another host copy ([`refresh_late`]), and that copy: kept closed
/// to the copy's refreshes until the submission lands, with nothing put
/// back into title memory from them (the other copy's own flight puts the
/// same bytes there). Until then they count as that other copy's writes
/// in the air.
type Closed = (
    std::sync::Arc<crate::shadow::Shadow>,
    Vec<(usize, usize)>,
    std::sync::Arc<crate::shadow::Shadow>,
);

/// A submission's [`Closed`] ranges, from its lists' notes, each once.
fn closed_ranges(runs: &[&HostList]) -> Vec<Closed> {
    let mut out: Vec<Closed> = Vec::new();
    for list in runs {
        for (copy, address, len, from) in list
            .card_closed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            let range = (*address, *address + *len);
            match out.iter_mut().find(|(c, _, f)| {
                std::sync::Arc::ptr_eq(c, copy) && std::sync::Arc::ptr_eq(f, from)
            }) {
                Some((_, ranges, _)) => {
                    if !ranges.contains(&range) {
                        ranges.push(range);
                    }
                }
                None => out.push((copy.clone(), vec![range], from.clone())),
            }
        }
    }
    out
}

/// What flights' [`Closed`] ranges add to the line: (address, end) and
/// (owner, address, end), the owner the copy the bytes came from.
fn closed_in_line(closed: &[Closed]) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
    closed.iter().flat_map(|(_, ranges, from)| {
        ranges
            .iter()
            .map(move |&(a, b)| (std::sync::Arc::as_ptr(from) as usize, a, b))
    })
}

/// Adds ranges not already present, retaining a borrowed slice when no
/// new range is needed. The callback receives each duplicate in input order.
fn merge_release_ranges(
    into: &mut std::borrow::Cow<'_, [(usize, usize)]>,
    ranges: &[(usize, usize)],
    mut duplicate: impl FnMut((usize, usize)),
) {
    for &range in ranges {
        if into.contains(&range) {
            duplicate(range);
        } else {
            into.to_mut().push(range);
        }
    }
}

#[cfg(test)]
mod release_range_tests {
    use super::merge_release_ranges;
    use std::borrow::Cow;

    #[test]
    fn duplicate_ranges_keep_the_borrowed_slice() {
        let back = [(4, 8), (12, 16)];
        let closed = [(4, 8), (12, 16)];
        let mut merged = Cow::Borrowed(&back[..]);
        let mut duplicates = Vec::new();

        merge_release_ranges(&mut merged, &closed, |range| duplicates.push(range));

        assert!(matches!(merged, Cow::Borrowed(_)));
        assert_eq!(&*merged, &back);
        assert_eq!(duplicates, closed);
    }

    #[test]
    fn new_ranges_clone_only_when_the_merge_is_needed() {
        let back = [(4, 8), (12, 16)];
        let closed = [(4, 8), (20, 24)];
        let mut merged = Cow::Borrowed(&back[..]);
        let mut duplicates = Vec::new();

        merge_release_ranges(&mut merged, &closed, |range| duplicates.push(range));

        assert!(matches!(merged, Cow::Owned(_)));
        assert_eq!(&*merged, &[(4, 8), (12, 16), (20, 24)]);
        assert_eq!(duplicates, [(4, 8)]);
    }
}

/// A landed flight's declared ranges released: each declared range of a
/// copy once ([`crate::shadow::Shadow::copy_back_done`]), whether its
/// shaders write it (`back`), its card copies do ([`Closed`]), or both.
///
/// Each submission that declares a range counts once in the copy's
/// flights' counts, however it declares it (`writing` or `closing`, any
/// number of times). The landing released `back` and then each `Closed`
/// group: a range in both (a title buffer copy done on the card,
/// [`copy_late`], whose destination is also a piece of a refresh done on
/// the card, [`refresh_late`]) or in two groups was released twice, and
/// with another flight in the air holding it too, that flight's hold went
/// with it: the range open to refreshes (title bytes over what its
/// shaders write), its bytes taken again for a later snapshot, and with
/// nothing else declared the snapshot given back while that flight was
/// still to be compared with it.
///
/// The pages a flight's card copies wrote from another copy ([`Closed`])
/// keep that copy's bytes, and stay noted current, until the title writes
/// them: where the other copy's bytes were not the title's (bytes of it
/// the write watch did not flag, a merge left with title memory not
/// there), nothing takes the title's again.
///
/// With diagnostics, each range that is no longer held though a flight
/// still in the air declared it is said (`crate::shadow::RACE` 0), and
/// ranges that were released twice are counted (1) either way.
fn release(flight: &Flight) {
    // Borrow ranges in the common case; allocate only when ranges from
    // back and closed need to be merged for the same shadow.
    let mut all: Vec<(
        &std::sync::Arc<crate::shadow::Shadow>,
        std::borrow::Cow<'_, [(usize, usize)]>,
    )> = flight
        .back
        .iter()
        .map(|(shadow, ranges)| (shadow, std::borrow::Cow::Borrowed(ranges.as_slice())))
        .collect();
    for (shadow, ranges, _) in &flight.closed {
        match all
            .iter_mut()
            .find(|(s, _)| std::sync::Arc::ptr_eq(s, shadow))
        {
            Some((_, list)) => {
                let number = flight.number;
                merge_release_ranges(list, ranges, |range| {
                    crate::shadow::race(1, || {
                        format!(
                            "flight {number}: {range:x?} both written and closed, or closed twice"
                        )
                    });
                });
            }
            None => all.push((shadow, std::borrow::Cow::Borrowed(ranges.as_slice()))),
        }
    }
    for (shadow, ranges) in &all {
        shadow.copy_back_done(ranges);
    }
    #[cfg(feature = "diagnostics")]
    {
        let open: Vec<(&std::sync::Arc<crate::shadow::Shadow>, (usize, usize))> = all
            .iter()
            .flat_map(|(shadow, ranges)| ranges.iter().map(move |&range| (*shadow, range)))
            .filter(|(shadow, range)| !shadow.holds(*range))
            .collect();
        if open.is_empty() {
            return;
        }
        let line = line();
        for (shadow, range) in open {
            let held = line.line.iter().find_map(|item| match item {
                Late::Run(f)
                    if f.back
                        .iter()
                        .any(|(s, r)| std::sync::Arc::ptr_eq(s, shadow) && r.contains(&range))
                        || f.closed.iter().any(|(s, r, _)| {
                            std::sync::Arc::ptr_eq(s, shadow) && r.contains(&range)
                        }) =>
                {
                    Some(f.number)
                }
                _ => None,
            });
            if let Some(later) = held {
                let number = flight.number;
                crate::shadow::race(0, || {
                    format!(
                        "flight {number} released {range:x?}, which flight {later} in the air declared"
                    )
                });
            }
        }
    }
}

/// What [`Host::submit`] hands back for a submission it sent and did not
/// wait for.
struct Sent {
    /// Its number among the submissions started.
    number: u64,
    /// The host queue its lists went to (`crate::queues`), and the value
    /// signalled on that queue's fence behind them.
    queue: usize,
    fence: u64,
    card: Option<CardPlan>,
    back: Vec<Declared>,
    /// Ranges its card copies wrote from other copies ([`Closed`]).
    closed: Vec<Closed>,
    /// Title memory ranges written by its texture read-backs on landing.
    backs: Vec<(usize, usize)>,
    /// Its bottom-of-pipe writes: address, what, bytes, and the value of
    /// its host queue's fence signalled behind the list that holds the
    /// write (at most `fence`: a list that ends at a write a queue may wait
    /// for ends a group of the submission's lists, [`Host::submit`]).
    writes: Vec<(usize, crate::queue::Written, usize, u64)>,
    /// What its lists touch, for the other host queue's work sent while
    /// it may run.
    touch: Option<Box<Touch>>,
    /// The marks of its lists of the layer's own (`crate::cardzones`).
    layers: Vec<crate::cardzones::Layer>,
    /// How its lists were sent (`crate::cardzones::sent_at`).
    sent_at: crate::cardzones::Sending,
}

/// A submission on the card that has not been waited for ([`late`]): its
/// host lists, taken from the title's (which it may reset meanwhile), and
/// what is to be done once it has run.
struct Flight {
    number: u64,
    /// The host queue its lists run on (`crate::queues`), and the value
    /// signalled on that queue's fence behind them.
    queue: usize,
    fence: u64,
    lists: Vec<crate::list::Detached>,
    order: Vec<usize>,
    card: Option<CardPlan>,
    back: Vec<Declared>,
    closed: Vec<Closed>,
    backs: Vec<(usize, usize)>,
    /// As [`Sent`]'s.
    touch: Option<Box<Touch>>,
    /// As [`Sent`]'s, landed with its lists.
    layers: Vec<crate::cardzones::Layer>,
    /// As [`Sent`]'s.
    sent_at: crate::cardzones::Sending,
}

/// What a submission's own work beside the title's commands did, for the
/// order between the host queues: the title textures its copies of
/// textures read back (`crate::copyback::behind`) took to a copy layout
/// and back (by host copy), and the host copies its fills on the card
/// read.
#[derive(Default)]
struct PreludeNotes {
    moves: Vec<usize>,
    read: Vec<usize>,
}

/// A texture as a submission uses it ([`Touch`]).
#[derive(Clone, Copy)]
struct TexUse {
    /// A list writes it ([`Named`]'s); else the lists only read it or
    /// state its layout.
    write: bool,
    /// The layer takes it to a copy layout and back behind the lists, for
    /// the copy of a texture read back (`crate::copyback::behind`): the
    /// one layout change that is not the title's.
    bracket: bool,
}

/// What a submission's lists and the layer's work in them touch, as far as
/// the layer tracks it: the textures they name and those the layer takes
/// to a copy layout, the ranges of host copies they bring up to date
/// and those their shaders and card copies write, what the layer's copies
/// on the card read, the copies of memory the GPU owns they name, the
/// copies their compare in the card's memory reads, the copies their fills
/// on the card read. What shaders read through views they pick from a heap
/// by a computed index is not in it.
#[derive(Default)]
struct Touch {
    textures: FastMap<usize, TexUse>,
    /// By host copy (its pointer): title address ranges, sorted and joined.
    reads: FastMap<usize, Vec<(usize, usize)>>,
    writes: FastMap<usize, Vec<(usize, usize)>>,
    /// What the layer's copies on the card read ([`HostList::card_constants`],
    /// the card copies of [`refresh_late`]).
    steps: FastMap<usize, Vec<(usize, usize)>>,
    /// Copies of memory the GPU owns and buffer objects the lists name
    /// (read or written: not told apart).
    held: FastSet<usize>,
    /// More of them: the keys of the batches the lists hold
    /// ([`OwnedBatch`]), each batch once, shared with it.
    held_batches: Vec<std::sync::Arc<[usize]>>,
    /// The host buffers of those the lists write.
    held_written: FastSet<usize>,
    /// The host copies the compare in the card's memory reads.
    card: FastSet<usize>,
    /// The host copies the fills of [`fill_late`] read in the preludes.
    fills: FastSet<usize>,
    /// The value of its host queue's fence signalled last before its
    /// lists: its marks (the signals behind its groups,
    /// [`Host::send_groups`]) and its fence are above it, and no other
    /// signal of that queue lies between them ([`bracketed`]).
    from: u64,
}

impl Touch {
    /// Of the lists `runs` of a submission, with its compare `card` and
    /// what its own work did, `noted`; `from`, its host queue's fence value
    /// signalled last before its lists.
    fn of(runs: &[&HostList], card: Option<&CardPlan>, noted: &PreludeNotes, from: u64) -> Touch {
        use std::sync::Arc;
        let mut t = Touch {
            from,
            ..Touch::default()
        };
        let add = |to: &mut FastMap<usize, Vec<(usize, usize)>>,
                   shadow: usize,
                   from: usize,
                   end: usize| {
            to.entry(shadow).or_default().push((from, end));
        };
        for list in runs {
            for (&key, n) in list.named.lock().unwrap_or_else(|e| e.into_inner()).iter() {
                t.textures
                    .entry(key)
                    .or_insert(TexUse {
                        write: false,
                        bracket: false,
                    })
                    .write |= n.write;
            }
            {
                let deferred = list.deferred();
                for step in &deferred.copies {
                    match step {
                        Step::Refresh(shadow, address, len, _)
                        | Step::Exact(shadow, address, len, _) => add(
                            &mut t.reads,
                            Arc::as_ptr(shadow) as usize,
                            *address,
                            *address + *len,
                        ),
                        Step::GpuWrite(shadow, address, len) => add(
                            &mut t.writes,
                            Arc::as_ptr(shadow) as usize,
                            *address,
                            *address + *len,
                        ),
                        _ => {}
                    }
                }
                for &key in deferred.copies_held.keys() {
                    t.held.insert(key);
                }
                t.held_written.extend(&deferred.copies_written);
                for batch in &deferred.held_batches {
                    if !t
                        .held_batches
                        .iter()
                        .any(|keys| Arc::ptr_eq(keys, batch.keys()))
                    {
                        t.held_batches.push(Arc::clone(batch.keys()));
                    }
                }
            }
            for (shadow, address, len) in list
                .card_declared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
            {
                add(
                    &mut t.writes,
                    Arc::as_ptr(shadow) as usize,
                    *address,
                    *address + *len,
                );
            }
            for (shadow, address, len, from) in list
                .card_closed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
            {
                add(
                    &mut t.writes,
                    Arc::as_ptr(shadow) as usize,
                    *address,
                    *address + *len,
                );
                add(
                    &mut t.steps,
                    Arc::as_ptr(from) as usize,
                    *address,
                    *address + *len,
                );
            }
            for &(shadow, from, end) in list
                .card_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
            {
                add(&mut t.steps, shadow, from, end);
            }
        }
        // The layer's own: a texture taken to a copy layout and back.
        for &key in &noted.moves {
            t.textures
                .entry(key)
                .or_insert(TexUse {
                    write: false,
                    bracket: false,
                })
                .bracket = true;
        }
        t.fills.extend(noted.read.iter().copied());
        if let Some(plan) = card {
            t.card
                .extend(plan.ranges.iter().map(|r| Arc::as_ptr(&r.shadow) as usize));
        }
        for ranges in t
            .reads
            .values_mut()
            .chain(t.writes.values_mut())
            .chain(t.steps.values_mut())
        {
            *ranges = crate::shadow::joined(std::mem::take(ranges));
        }
        t
    }

    /// Whether the submission names host copy `shadow` at all.
    /// Every copy of memory the GPU owns or buffer object the submission
    /// holds ([`Touch::held`] and its batches); a copy may come twice.
    fn held_keys(&self) -> impl Iterator<Item = usize> + '_ {
        self.held.iter().copied().chain(
            self.held_batches
                .iter()
                .flat_map(|keys| keys.iter().copied()),
        )
    }

    /// Whether a copy this submission holds is one `other` names
    /// ([`Shared::held`]). A batch both hold names the same copies.
    fn meets_held(&self, other: &Touch) -> bool {
        let shared_batch = self.held_batches.iter().any(|a| {
            !a.is_empty()
                && other
                    .held_batches
                    .iter()
                    .any(|b| std::sync::Arc::ptr_eq(a, b))
        });
        shared_batch || self.held_keys().any(|k| other.names(k))
    }

    fn names(&self, shadow: usize) -> bool {
        self.held.contains(&shadow)
            || self
                .held_batches
                .iter()
                .any(|keys| keys.binary_search(&shadow).is_ok())
            || self.reads.contains_key(&shadow)
            || self.writes.contains_key(&shadow)
            || self.steps.contains_key(&shadow)
            || self.card.contains(&shadow)
            || self.fills.contains(&shadow)
    }
}


/// The submission the last present was sent ahead as (0: none).
static LAST_PRESENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether the card has yet to finish the frame presented last: what is
/// sent now waits behind it, however soon it is sent.
fn card_behind() -> bool {
    FINISHED.load(Ordering::Acquire) < LAST_PRESENT.load(Ordering::Relaxed)
}


/// The fence value of the newest of `flights` (oldest first) above `waited`
/// that `names` what the layer is about to send; one whose uses are not
/// known counts.
fn newest_naming(
    flights: &[(u64, Option<&Touch>)],
    waited: u64,
    names: impl Fn(&Touch) -> bool,
) -> Option<u64> {
    let mut newest = flights.iter().rev().take_while(|f| f.0 > waited);
    newest.find(|f| f.1.is_none_or(&names)).map(|f| f.0)
}

/// What a submission and a flight of the other host queue the card may
/// still run share ([`meet`]).
#[derive(Default)]
struct Shared {
    /// The submission's work goes behind the flight.
    order: bool,
    /// Of that, a texture one of the two writes by a title command, and a
    /// range of a host copy one writes and the other touches: the pairs the
    /// title's own fences are to order between its queues.
    textures: bool,
    ranges: bool,
    /// Both name a copy of memory the GPU owns or a buffer object (reads
    /// and writes not told apart).
    held: bool,
}

/// Whether submission `a` must go behind flight `b` of the other host
/// queue, by what both touch as the layer tracks it (the rule is the same
/// either way round):
/// - a texture both name, one of the two writing it, or taking it to a
///   copy layout and back for a copy back (a layout change of the layer's
///   own on one queue may not meet a use on the other). A layout change a
///   barrier of the title's states is no reason: it stands on the host
///   where it stands on the console, and the title orders it against its
///   other queue's uses by its fences as it does there;
/// - a range of a host copy one writes and the other reads or writes;
/// - a host copy one writes that the other's layer copies on the card,
///   compare in the card's memory or fills on the card read;
/// - a fill of one over a copy the other's compare reads;
/// - two compares in the card's memory, whatever copies they read: the
///   fetch behind a compare takes its tickets on the card in the order the
///   lists run, and the landings count on that being the line's order
///   ([`inflight_tickets_landed`]).
///
/// Copies of memory the GPU owns and buffer objects both name are not a
/// reason: in a list the layer neither copies into them nor moves them
/// (its sends to them go ahead of a submission's lists, ordered by
/// [`Host::graphics_send`] and the compute queue's wait for the sends), so
/// what both do there is the title's commands, ordered by its fences as on
/// the console. They are counted.
fn meet(a: &Touch, b: &Touch) -> Shared {
    let mut s = Shared::default();
    for (k, u) in &a.textures {
        let Some(v) = b.textures.get(k) else { continue };
        if u.write || v.write {
            s.order = true;
            s.textures = true;
        } else if u.bracket || v.bracket {
            s.order = true;
        }
    }
    for (x, y) in [(a, b), (b, a)] {
        for (k, w) in &x.writes {
            if y.reads.get(k).is_some_and(|r| ranges_meet(r, w))
                || y.writes.get(k).is_some_and(|r| ranges_meet(r, w))
            {
                s.order = true;
                s.ranges = true;
            }
            if y.steps.get(k).is_some_and(|r| ranges_meet(r, w))
                || y.card.contains(k)
                || y.fills.contains(k)
            {
                s.order = true;
            }
        }
        if x.fills.iter().any(|k| y.card.contains(k)) {
            s.order = true;
        }
    }
    if !a.card.is_empty() && !b.card.is_empty() {
        s.order = true;
    }
    s.held = a.meets_held(b) || b.meets_held(a);
    s
}

/// The textures of submission `t` that the layer takes to a copy layout
/// and back for a copy back and that its lists do not write, which a
/// flight of the other host queue may read through a view picked from a
/// heap (which no [`Touch`] holds): each asks the wait for every flight of
/// the other queue. A texture the submission writes by the title's
/// commands is not asked about: the title orders its writes against every
/// read on its other queues by its fences. Nor is a layout change a
/// barrier of the title's states ([`meet`]). `newest` is the newest flight
/// of the other queue the submission is not behind yet: one that names the
/// texture is behind every flight before it on its queue, and [`meet`]
/// puts the submission behind it.
fn untold(t: &Touch, newest: &Touch) -> u32 {
    t.textures
        .iter()
        .filter(|(k, u)| u.bracket && !u.write && !newest.textures.contains_key(*k))
        .count() as u32
}

/// The other way round from [`untold`]: the textures flight `f` of the
/// other host queue takes to a copy layout and back for a copy back that
/// submission `t`, sent after it, does not name, which `t`'s lists may
/// reach through a view picked from a heap: each asks the wait for all of
/// `f`. The copy back follows `f`'s last list, behind every mark of `f`'s
/// (the signals behind its groups, [`Host::send_groups`]), so a value wait
/// of the title's met at a mark of `f`'s puts `t` behind `f`'s lists up to
/// it and not behind the copy back. A texture `f` writes by the title's
/// commands is asked about only where the title's waits put `t` behind a
/// mark of `f`'s (`floor`, the fence value of `f`'s queue they put it
/// behind, [`Host::title_ordered`], above `f`'s `from`): the title orders a
/// use of it on its other queues behind the write by its fences, and a use
/// behind none of `f` would meet the write on the console. One `f` does
/// not write (a first copy into a buffer just asked for) is asked about
/// whatever the title's waits. A texture `t` names is [`meet`]'s.
fn bracketed(t: &Touch, f: &Touch, floor: u64) -> u32 {
    let into = floor > f.from;
    f.textures
        .iter()
        .filter(|(k, u)| u.bracket && (into || !u.write) && !t.textures.contains_key(*k))
        .count() as u32
}

/// [`Host::graphics_lists`] and [`Host::compute_lists`]: submission `t` to
/// host queue `queue` against `flights` of the other queue, those above
/// the title's order (oldest first; `waited`: the other queue's fence value
/// `queue` was told to wait for so far; `floor`: the one the title's waits
/// put `t` behind, [`Host::title_ordered`]). The newest flight it shares
/// something with ([`meet`]; 0: none), and where [`untold`] found textures
/// the newest flight does not name or [`bracketed`] textures of a flight
/// `queue` is not behind yet, the newest such flight with what each found.
/// The pairs the title's waits leave unordered are counted.
fn across(
    queue: usize,
    t: &Touch,
    flights: &[(u64, Option<&Touch>)],
    waited: u64,
    floor: u64,
) -> (u64, Option<(u64, [u32; 2])>) {
    let mut shared = 0;
    let mut pairs = [0u64; 3];
    let (mut latest, mut found) = (0, [0u32; 2]);
    for &(fence, other) in flights {
        let Some(other) = other else {
            shared = fence;
            continue;
        };
        let s = meet(t, other);
        if s.order {
            shared = fence;
        }
        for (n, on) in pairs.iter_mut().zip([s.textures, s.ranges, s.held]) {
            *n += u64::from(on);
        }
        if fence > waited {
            let n = bracketed(t, other, floor);
            if n > 0 {
                latest = fence;
                found[1] += n;
            }
        }
    }
    crate::queues::unordered(queue, pairs);
    if let Some(&(fence, Some(newest))) = flights.last()
        && fence > waited
    {
        let n = untold(t, newest);
        if n > 0 {
            latest = fence;
            found[0] = n;
        }
    }
    (shared, (latest > 0).then_some((latest, found)))
}

// Combine only the case that could have issued two waits. Otherwise
// order() already discards the weaker dependency without a fence query.
fn combined_dependency(shared: u64, untold: u64) -> bool {
    shared > 0 && untold > shared
}

#[test]
fn compute_dependency_never_loses_the_stronger_wait() {
    for shared in 0..8 {
        for untold in 0..8 {
            if combined_dependency(shared, untold) {
                assert_eq!(untold, shared.max(untold));
                assert!(shared > 0 && untold > shared);
            } else {
                assert!(shared == 0 || untold <= shared);
            }
        }
    }
}

/// Whether `ranges` (sorted and joined, of one host copy) meet any of
/// `other`'s.
fn ranges_meet(ranges: &[(usize, usize)], other: &[(usize, usize)]) -> bool {
    other.iter().any(|&(from, to)| touches(ranges, from, to))
}

/// One thing in the line of what waits for the card, in order. (A few
/// dozen in the line at most: the flights' size is not worth a box.)
#[allow(clippy::large_enum_variant)]
enum Late {
    Run(Flight),
    /// A bottom-of-pipe write of the flight before it: address, what,
    /// bytes, and the value of the flight's host queue fence from which the
    /// card has run everything before the write ([`Sent`]'s `writes`).
    Write(usize, crate::queue::Written, usize, u64),
    /// A fence (its address) signalled behind the flights before it.
    Signal(crate::fence::FenceRef, u64),
}

#[cfg_attr(test, derive(Default))]
struct Line {
    line: Vec<Late>,
    /// The title memory the flights' shaders and read-backs may write
    /// (address, end), in order and joined.
    written: Vec<(usize, usize)>,
    /// `written` by owner (`Shadow` pointer, or `0` for read-backs), joined
    /// per owner so an aliased `Shadow` refresh sees writes of other copies.
    by_copy: Vec<(usize, usize, usize)>,
    /// Host lists in the flights.
    lists: usize,
    /// A settle has taken the line and is not done: a signal still goes
    /// behind it.
    settling: bool,
    /// Only meaningful while settling. The flights are no longer in
    /// `line` when the relay checks device status before landing them.
    landing_targets: [Option<u64>; 2],
    landing_completed: [u64; 2],
    /// Something was settled away from a queue's own calls: the helper
    /// thread looks at what queues hold.
    poke: bool,
    /// Host lists of landed flights, with when they landed: reset and given
    /// back by the lander ([`lander`]), on no thread a settle or the frame
    /// waits for. Only the relay adds to it, once the card has run them.
    landed: Vec<(std::time::Instant, Vec<crate::list::Detached>, Vec<usize>)>,
    /// With [`late`]: the bottom-of-pipe writes of the flights being
    /// landed (taken out of `line`, not done yet), for [`late_met`].
    in_hand: Vec<(usize, crate::queue::Written, usize)>,
}

// Bottom-of-pipe writes still in flight or being landed (labels, fence
// values: `Late::Write`) do not hold back a submission whose CPU-side
// reads touch them: 18-34 such writes are in the air each frame, and if
// one sits inside a range refreshed every submission (the frame heap,
// say) nearly every submission would wait; where they lie has not been
// looked at in a run.

// SAFETY: D3D12 objects (free-threaded) and host lists nothing records
// into; touched under the lock.
unsafe impl Send for Line {}

static LINE: Mutex<Line> = Mutex::new(Line {
    line: Vec::new(),
    written: Vec::new(),
    by_copy: Vec::new(),
    lists: 0,
    settling: false,
    landing_targets: [None; 2],
    landing_completed: [0; 2],
    poke: false,
    landed: Vec::new(),
    in_hand: Vec::new(),
});
/// Only late_helper waits here. Its sole predicate is Line::poke.
static LINE_MOVED: std::sync::Condvar = std::sync::Condvar::new();

fn line() -> std::sync::MutexGuard<'static, Line> {
    LINE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Why flights were settled ([`LATE_STATS`]' places from 2 on).
const WHY_SYNC: usize = 2;
const WHY_VALUE: usize = 4;
const WHY_STALE: usize = 5;
const WHY_READ: usize = 6;
const WHY_RUN: usize = 7;
const WHY_MOST: usize = 8;
const WHY_FENCE: usize = 10;

/// Since the last frame-rate line: submissions sent without a wait;
/// settles; settles by reason ([`WHY_SYNC`]..; 3, 9 and 11 unused);
/// microseconds settles waited for the card; value waits met by a flight's
/// bottom-of-pipe write; fence signals set behind flights.
/// Then: the settles for title memory read, by what read it (a buffer
/// copy, a fill of upload memory, another host copy).
static LATE_STATS: [std::sync::atomic::AtomicU64; 18] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 18];

/// Since the last frame-rate line: the microseconds settles waited for the
/// card, by why they settled (the `WHY_` places).
static LATE_WAITED: [std::sync::atomic::AtomicU64; 11] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 11];

/// Diagnostics, since the last frame-rate line: the settles for title
/// memory read with the relay: settles, flights in the air
/// when each began, flights still in the air when each ended, microseconds
/// waited, microseconds of the relay's waits for fetches of card copies'
/// pieces that ended meanwhile, settles that left nothing in the air (the
/// card had nothing of ours queued when the submission went on preparing).
/// Then the settles made for the sweep ([`SWEEP_SETTLE_MS`]) and their
/// microseconds. Then, of the settling submissions' steps, those before
/// the first that the flights block (which could be done while waiting),
/// and all of them.
#[cfg(feature = "diagnostics")]
static READ_SETTLES: [std::sync::atomic::AtomicU64; 10] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 10];

/// Diagnostics, since the last frame-rate line: the first step of a
/// settling submission that the flights block, by kind: a fill of upload
/// memory whose bytes only one host copy's shaders may write (so a copy on
/// the card, behind the flights, would read them as the fill does after
/// the settle), another fill, a title buffer copy, a read of ours, a
/// refresh of a copy over bytes another copy's shaders write, a step of
/// ours that may write title memory; then the bytes that step reads, and
/// the bytes of the declared shader writes it meets.
#[cfg(feature = "diagnostics")]
static READ_FIRST: [std::sync::atomic::AtomicU64; 8] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 8];

/// Diagnostics: [`READ_FIRST`] for `step`, the first that the flights
/// block.
#[cfg(feature = "diagnostics")]
fn read_first(step: &Step, written: &[(usize, usize)], by_copy: &[(usize, usize, usize)]) {
    let (kind, from, len) = match step {
        &Step::Fill(_, src, len, _) => {
            let only = crate::shadow::find(src as u64, len as u64).is_some_and(|c| {
                let owner = std::sync::Arc::as_ptr(&c) as usize;
                by_copy
                    .iter()
                    .filter(|&&(_, a, b)| a < src + len && src < b)
                    .all(|&(o, _, _)| o == owner)
            });
            (if only { 0 } else { 1 }, src, len)
        }
        &Step::Copy(_, src, len, _) => (2, src, len),
        &Step::HostRead(src, len, _) => (3, src, len),
        &Step::Refresh(_, at, len, _) => (4, at, len),
        &Step::Exact(_, at, len, _) => (4, at, len),
        _ => (5, 0, 0),
    };
    READ_FIRST[kind].fetch_add(1, Ordering::Relaxed);
    READ_FIRST[6].fetch_add(len as u64, Ordering::Relaxed);
    let met: usize = written
        .iter()
        .filter(|r| r.0 < from + len && from < r.1)
        .map(|r| r.1 - r.0)
        .sum();
    READ_FIRST[7].fetch_add(met as u64, Ordering::Relaxed);
}

/// Diagnostics: a settle for title memory read under way ([`READ_SETTLES`]).
#[cfg(feature = "diagnostics")]
struct ReadSettle {
    started: std::time::Instant,
    fetching: u64,
}

#[cfg(feature = "diagnostics")]
impl ReadSettle {
    fn flying() -> u64 {
        line()
            .line
            .iter()
            .filter(|l| matches!(l, Late::Run(_)))
            .count() as u64
    }

    fn begin(runs: &[&HostList]) -> Self {
        READ_SETTLES[1].fetch_add(Self::flying(), Ordering::Relaxed);
        let (written, by_copy) = {
            let line = line();
            (line.written.clone(), line.by_copy.clone())
        };
        let (mut before, mut total) = (None, 0u64);
        for list in runs {
            for step in &list.deferred().copies {
                if before.is_none()
                    && blocked_by_steps(&written, &by_copy, std::iter::once(step)).is_some()
                {
                    before = Some(total);
                    read_first(step, &written, &by_copy);
                }
                total += 1;
            }
        }
        READ_SETTLES[8].fetch_add(before.unwrap_or(total), Ordering::Relaxed);
        READ_SETTLES[9].fetch_add(total, Ordering::Relaxed);
        ReadSettle {
            started: std::time::Instant::now(),
            fetching: RELAY_STATS[3].load(Ordering::Relaxed),
        }
    }

    fn end(self) {
        let left = Self::flying();
        READ_SETTLES[0].fetch_add(1, Ordering::Relaxed);
        READ_SETTLES[2].fetch_add(left, Ordering::Relaxed);
        READ_SETTLES[3].fetch_add(self.started.elapsed().as_micros() as u64, Ordering::Relaxed);
        READ_SETTLES[4].fetch_add(
            RELAY_STATS[3]
                .load(Ordering::Relaxed)
                .saturating_sub(self.fetching),
            Ordering::Relaxed,
        );
        READ_SETTLES[5].fetch_add(u64::from(left == 0), Ordering::Relaxed);
    }
}

/// With the present sent ahead ([`late`]): milliseconds between the settles
/// made so that the sweep finds nothing in the air. Keep 5 s only under low
/// physical RAM (< 4 GiB free); on plenty of RAM, settle far less often so
/// periodic full GPU drains do not cause frame-time spikes.
fn sweep_settle_ms() -> u64 {
    ram_idle_ms(available_physical_ram(), [60_000, 15_000, 5_000])
}

/// What the flights in the air may write ([`Line`]'s `written` and
/// `by_copy`) as they were last changed, written under the line's lock
/// ([`in_air_changed`]): the recording threads ask at every constant view,
/// and do not wait for the line or for each other.
#[allow(clippy::type_complexity)]
static IN_AIR: std::sync::RwLock<(Vec<(usize, usize)>, Vec<(usize, usize, usize)>)> =
    std::sync::RwLock::new((Vec::new(), Vec::new()));
static IN_AIR_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static IN_AIR_EMPTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// The line's `written` and `by_copy` are these now.
fn in_air_changed(written: &[(usize, usize)], by_copy: &[(usize, usize, usize)]) {
    let mut now = IN_AIR.write().unwrap_or_else(|e| e.into_inner());
    now.0.clear();
    now.0.extend_from_slice(written);
    now.1.clear();
    now.1.extend_from_slice(by_copy);
    IN_AIR_EMPTY.store(written.is_empty(), std::sync::atomic::Ordering::Release);
    IN_AIR_GEN.fetch_add(1, std::sync::atomic::Ordering::Release);
}

/// Whether title memory `[from, to)` lies in what flights in the air may
/// write (with [`late`]).
pub(crate) fn flights_write(from: usize, to: usize) -> bool {
    if IN_AIR_EMPTY.load(std::sync::atomic::Ordering::Acquire) {
        return false;
    }
    thread_local! {
        static TL: std::cell::RefCell<(u64, Vec<(usize, usize)>)> = const { std::cell::RefCell::new((0, Vec::new())) };
    }
    TL.with_borrow_mut(|tl| {
        let g = IN_AIR_GEN.load(std::sync::atomic::Ordering::Acquire);
        if tl.0 != g {
            let air = IN_AIR.read().unwrap_or_else(|e| e.into_inner());
            tl.1.clear();
            tl.1.extend_from_slice(&air.0);
            tl.0 = IN_AIR_GEN.load(std::sync::atomic::Ordering::Acquire);
        }
        touches(&tl.1, from, to)
    })
}

/// Whether what flights in the air may write of title memory `[from, to)`
/// is all written through the host copy `copy` (its shaders write that
/// copy's buffer; a texture read-back, or another copy over the same bytes,
/// lands in title memory only, so `copy`'s card side would not hold it).
pub(crate) fn flights_write_only(copy: &crate::shadow::Shadow, from: usize, to: usize) -> bool {
    let owner = copy as *const crate::shadow::Shadow as usize;
    let now = IN_AIR.read().unwrap_or_else(|e| e.into_inner());
    now.1
        .iter()
        .filter(|&&(_, a, b)| a < to && from < b)
        .all(|&(o, _, _)| o == owner)
}

/// Whether a fill of upload memory (`Step::Fill`: a table's or a root
/// constant buffer view in the list's scratch memory) that reads bytes a
/// flight's shaders write is done on the card instead of settling the
/// submission (with the relay's exact mode).
///
/// When the submission is planned ([`plan_card_order`]): if only one host
/// copy's shaders write those bytes, no bottom-of-pipe write lands in them,
/// the list's scratch is in a GPU upload heap, and no list of the
/// submission before this one declares a write of those bytes, then at its
/// turn the copy's range is refreshed (around what the shaders write) and
/// the card copies the bytes from the copy's buffer into the scratch in the
/// list's prelude, behind the flights (on the same host queue by its
/// order, on the other by a wait, [`meet`]), as
/// [`HostList::card_constants`] does for what it sees at recording. A fill where that cannot be done
/// (or whose copy the title wrote under the flights' writes, found after
/// the submission's write-watch asking: [`recheck_plan`]) is done on the
/// CPU at its turn as before, the flights it meets waited for just before
/// its list's steps: the lists before it are prepared meanwhile, and by
/// then those flights have often landed. (The first form of the switch
/// waited at the fill itself, with its list's steps held, which a landing
/// that needs the same list's steps could not get past.)
///
/// Two runs: 2.0 and 1.0 settles for title memory read a frame began at
/// such a fill. A third (with the first form of the switch, which waited at
/// the fill itself where it could not copy on the card): the fill settles
/// were gone, and the fills' line counted none met at their turn: the
/// only way that line counts nothing is that by then the flights they met
/// at the start of the submission had landed, so the fills were done on
/// the CPU, after the landing, with the right bytes.
/// The line now also counts the fills that met flights' writes when their
/// submission began.
pub(crate) fn fill_late() -> bool {
    late()
}

/// Since the last frame-rate line, with [`fill_late`]: fills done on the
/// card, waits before a list for its fills' flights and their time
/// (microseconds), fills that met a flight's writes when their submission
/// began; the bytes the card copied, and the preludes that did.
static FILL_LATE: [std::sync::atomic::AtomicU64; 6] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 6];

/// Since the last frame-rate line: tables' constant views in the fed
/// graphics heap read where they are, in the heap view
/// (`crate::draw`'s `table_constants`).
pub(crate) static CONSTANTS_IN_PLACE: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
/// Constant views whose bytes are in a buffer on the card
/// (`crate::draw` `table_constants`, `root_view`). Tables' views of what
/// flights write: bound where they are, copied for not lying on 256 bytes,
/// copied for the view's room; the same three of memory the GPU owns; root
/// views of memory the GPU owns not on 256 bytes, copied; of the tables'
/// views not on 256 bytes, those whose title address is on 256 bytes and
/// those inside a piece (`crate::pieces`); of the latter, those filled on
/// the CPU from the piece's system copy (`crate::draw` `piece_constants`;
/// not copied, so in neither count of copies), and those still copied on
/// the card: of a piece a program was declared to write, with no scratch
/// memory.
pub(crate) static CARD_CONSTANTS: [std::sync::atomic::AtomicU64; 12] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 12];

/// Whether a title buffer copy (`Step::Copy`) whose source bytes a
/// flight's shaders write is done on the card in queue order instead of
/// settling the submission (with the relay's exact mode).
///
/// At submission, if the flights' writes the copy's source meets are all
/// one host copy's (the source's own), the destination is a host copy too,
/// no flight writes the destination, and no other step of the submission
/// reads or writes the destination's bytes in title memory (or through
/// another copy): the source copy's range is brought up to date (around
/// what the flights' shaders write, as any refresh), the destination
/// copy's range too, and that range is declared written by this
/// submission, as a shader's write is. In the list's prelude the card then
/// copies the bytes from the source copy into the destination copy, behind
/// the flights (on the same host queue by its order, on the other by a
/// wait, [`meet`]). Title memory at the destination is not
/// written now: the flight's landing puts the bytes there, as for any
/// shader write, before anything that tells the title its work is done.
///
/// What could read the destination's stale title bytes meanwhile: our
/// refreshes of that copy (they leave declared ranges alone), of other
/// copies over those bytes and other steps reading them (they meet this
/// flight's declared write and wait for it, as for any shader write); the
/// title's CPU (the copy is GPU work: only after the fence, which waits for
/// the landing). Anything else keeps the old way: the submission settles
/// before its steps.
///
/// One run: 1.0 settle a frame began at such a copy (0.34 MB read on
/// average), each draining all flights in the air.
pub(crate) fn copy_late() -> bool {
    late()
}

/// Whether a refresh of a host copy over bytes another copy's shaders
/// write in a flight (`Step::Refresh`, the settle "a refresh of a copy over
/// bytes another copy's shaders write") is done without settling
/// (with the relay's exact mode).
///
/// The bytes the other copy's shaders write are closed to this copy's
/// refreshes ([`Closed`]: declared as this submission's, with nothing put
/// back from them when it lands), the refresh is done around them, and
/// ahead of the submission's lists the card copies them from that copy into
/// this one, behind the flights (on the same host queue by its order, on
/// the other by a wait, [`meet`]): on the card this copy
/// holds what the flight wrote, as it would after a settle. Where each such
/// byte is written by one other copy's flights and by none of this copy's
/// (in the air or in this submission), in any host copy but one in title
/// memory itself: one in the card's memory (its CPU side keeps what it had
/// there) or a window the card reads where the CPU writes it (in the PC's
/// memory, or mapped from the card's: in one run every such refresh was of a
/// 4 MiB window over 8-64-byte writes of other copies).
///
/// Exact: the copy's bytes there are the writing flight's, as after the
/// settle. Until this submission lands they stay closed, so no refresh puts
/// title memory's older bytes over them while its lists may read them, and
/// later submissions find them as the other copy's writes in the air (a
/// refresh of this copy over them is planned the same way again, or
/// settles; title memory read there waits for this flight). Nothing is put
/// back into title memory from them: the other copy's own flight landed
/// first and put the same bytes there, and a write of the title's CPU
/// there after that flight's fence is not overwritten. When this flight
/// lands the bytes open, title memory having changed there since the copy
/// took it, and the next refresh takes them.
///
/// Not chosen: refreshing around those bytes with no card copy, letting the
/// landing bring them. This submission's lists would read the copy's old
/// bytes there, not the flight's: inexact wherever they read them.
///
/// One run: 0.8 settle a frame began at such a refresh; another: 1.2, none taken
/// to the card while only copies in the card's memory were.
pub(crate) fn refresh_late() -> bool {
    late()
}

/// A copy between host copies on the card, ahead of a submission's lists:
/// from `src`'s buffer at `from` into `dst`'s at `to`, `len` bytes. Ahead
/// of all the lists, as the title buffer copies done on the CPU and the
/// refreshes are (their bytes go up before the lists).
struct CardCopy {
    src: std::sync::Arc<crate::shadow::Shadow>,
    from: u64,
    dst: std::sync::Arc<crate::shadow::Shadow>,
    to: u64,
    len: u64,
}

/// What a submission does on the card for a step instead of settling
/// ([`copy_late`], [`refresh_late`]), by the step's address.
enum Planned {
    /// A title buffer copy: from this copy into that one; its source
    /// (address, bytes); and other copies that hold destination bytes the
    /// submission refreshes, with the destination bytes each holds
    /// (address, end), copied into from the source too.
    Copy(
        std::sync::Arc<crate::shadow::Shadow>,
        std::sync::Arc<crate::shadow::Shadow>,
        usize,
        usize,
        Vec<(std::sync::Arc<crate::shadow::Shadow>, usize, usize)>,
    ),
    /// A refresh: these ranges (address, end) from these copies after it.
    Refresh(Vec<(std::sync::Arc<crate::shadow::Shadow>, usize, usize)>),
    /// A fill of upload memory ([`fill_late`]): from this copy (at this
    /// offset) into this scratch chunk (at that offset); its list in the
    /// submission and the title bytes it reads (from, to).
    Fill(
        std::sync::Arc<crate::shadow::Shadow>,
        ID3D12Resource,
        u64,
        u64,
        usize,
        usize,
        usize,
    ),
    /// A fill of upload memory ([`fill_late`]) that is done on the CPU as
    /// before, once the flights that write `[from, to)` have landed: they
    /// are waited for before the steps of its list (the list's index in
    /// the submission, from, to), not before the submission's.
    Wait(usize, usize, usize),
}

thread_local! {
    /// The card copies of the submission the thread prepares, sent in a
    /// list of their own right behind the send-up of host copies' changes
    /// and ahead of the submission's lists ([`Host::card_before`]).
    static CARD_COPIES: std::cell::RefCell<Vec<CardCopy>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The submitting thread's plan for the submission it prepares.
    static PLANNED: std::cell::RefCell<FastMap<usize, Planned>> =
        std::cell::RefCell::new(FastMap::default());
    /// Reused per-submission scratch buffers for `plan_card_order` and `late_blocked`.
    static LINE_SNAP: std::cell::RefCell<(
        Vec<(usize, usize)>,
        Vec<(usize, usize, usize)>,
        FastMap<usize, std::sync::Arc<crate::shadow::Shadow>>,
    )> = std::cell::RefCell::new((Vec::new(), Vec::new(), FastMap::default()));
    static CARD_ORDER_SCRATCH: std::cell::RefCell<(
        Vec<PlanItem>,
        SubmissionWrites,
        Vec<usize>,
        Vec<usize>,
    )> = std::cell::RefCell::new((Vec::new(), SubmissionWrites::default(), Vec::new(), Vec::new()));
    /// Reused per-submission span map/vec for `watch::ask_once` in `Host::submit`.
    static ASK_SCRATCH: std::cell::RefCell<(FastMap<usize, (usize, usize)>, Vec<(usize, usize)>)> =
        std::cell::RefCell::new((FastMap::default(), Vec::new()));
}

/// Index only the writes of the submission being planned; a map of
/// per-resource vectors grows with every resource a thread has seen and is
/// walked even on a quiet frame.
#[derive(Default)]
struct SubmissionWrites {
    ranges: Vec<PendingWrite>,
    heads: FastMap<usize, usize>,
    indexed: usize,
}

struct PendingWrite {
    owner: usize,
    list: usize,
    from: usize,
    to: usize,
    previous: Option<usize>,
}

impl SubmissionWrites {
    fn clear(&mut self) {
        self.ranges.clear();
        self.heads.clear();
        self.indexed = 0;
    }

    fn record(&mut self, owner: usize, list: usize, from: usize, to: usize) {
        self.ranges.push(PendingWrite { owner, list, from, to, previous: None });
    }

    /// Build chains on demand. Many submissions never need to test an
    /// earlier write. No owner key survives the next clear.
    fn overlaps(&mut self, owner: usize, before: usize, from: usize, to: usize) -> bool {
        while self.indexed < self.ranges.len() {
            let i = self.indexed;
            let w = &mut self.ranges[i];
            w.previous = self.heads.insert(w.owner, i);
            self.indexed += 1;
        }
        let mut next = self.heads.get(&owner).copied();
        while let Some(i) = next {
            let w = &self.ranges[i];
            if w.list < before && w.from < to && from < w.to {
                return true;
            }
            next = w.previous;
        }
        false
    }
}

#[cfg(test)]
#[test]
fn submission_writes_match_ordered_scan_after_owner_reuse() {
    let mut index = SubmissionWrites::default();
    for round in 0..8 {
        index.clear();
        assert!(index.heads.is_empty());
        assert!(!index.overlaps(round, usize::MAX, 0, 1000));
        let mut all = Vec::new();
        for list in 0..24 {
            let owner = (list * 7 + round) % 5;
            let at = (list * 37 + round) % 80;
            all.push((owner, list, at, at + 7));
            index.record(owner, list, at, at + 7);
            for key in 0..6 {
                for before in [0, list, list + 1, usize::MAX] {
                    for start in [at, at + 7, 0, 16, 43, 79] {
                        let found = all.iter().any(|&(o, l, a, b)| {
                            key == o && l < before && a < start + 5 && start < b
                        });
                        assert_eq!(index.overlaps(key, before, start, start + 5), found);
                    }
                }
            }
        }
        assert!(index.heads.len() <= 5);
    }
}

struct PlanItem {
    list: usize,
    at: usize,
    kind: u8,
    from: usize,
    to: usize,
    src: usize,
    shadow: Option<std::sync::Arc<crate::shadow::Shadow>>,
}

/// Whether the submission's plan takes `step` to the card.
fn planned(step: &Step) -> bool {
    PLANNED.with(|p| {
        let p = p.borrow();
        !p.is_empty() && p.contains_key(&(step as *const Step as usize))
    })
}

/// Since the last frame-rate line: title buffer copies done on the card
/// ([`copy_late`]), and their bytes; such copies left to the settle;
/// refreshes followed by card copies ([`refresh_late`]), and the bytes;
/// such refreshes left to the settle; steps taken off the plan after the
/// asking ([`recheck_plan`]), and the waits that made (microseconds); card
/// copies of a title buffer copy's bytes into other copies over its
/// destination; refreshes so followed of copies not in the card's memory.
static CARD_ORDER: [std::sync::atomic::AtomicU64; 10] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 10];

/// Since the last frame-rate line, [`recheck_plan`]: steps taken off the
/// plan by kind (a title buffer copy, a refresh, a fill) and why their
/// source counted as written under the flights' writes (`Shadow::stale_why`:
/// the memory not write-watched, the asking not covering it, a page of it
/// written since the copy took it), at `kind * 3 + why`.
static RECHECK: [std::sync::atomic::AtomicU64; 9] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 9];

/// Before a submission sent ahead is checked against the flights: which of
/// its steps the card can do in queue order instead ([`copy_late`],
/// [`refresh_late`]); and, with [`fill_late`], counts its fills that meet
/// a flight's writes now.
fn plan_card_order(runs: &[&HostList]) {
    let _zone = jaxe_tracy::zone!("plan_card_order");
    use std::sync::Arc;
    PLANNED.with(|p| p.borrow_mut().clear());
    CARD_COPIES.with(|c| c.borrow_mut().clear());
    if !(copy_late() || refresh_late() || fill_late()) {
        return;
    }
    // The card copies go in a list of the card's own work.
    let card = CARD_WORK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some();
    LINE_SNAP.with(|snap| {
        let mut snap = snap.borrow_mut();
        let (written, by_copy, owners) = &mut *snap;
        written.clear();
        by_copy.clear();
        owners.clear();
        {
            let line = line();
            if line.written.is_empty() {
                return;
            }
            for item in &line.line {
                if let Late::Run(flight) = item {
                    // (Closed ranges count as the copy's they came from.)
                    for shadow in flight.back.iter().map(|(s, _)| s).chain(flight.closed.iter().map(|(_, _, from)| from)) {
                        let key = Arc::as_ptr(shadow) as usize;
                        owners.entry(key).or_insert_with(|| shadow.clone());
                    }
                }
            }
            written.extend_from_slice(&line.written);
            by_copy.extend_from_slice(&line.by_copy);
        }
        CARD_ORDER_SCRATCH.with(|scratch| {
            let mut scratch = scratch.borrow_mut();
            let (items, gpu_writes, reads, writes) = &mut *scratch;
            items.clear();
            gpu_writes.clear();
            reads.clear();
            writes.clear();
            let any_written = |from: usize, to: usize| touches(written, from, to);
            for (i, list) in runs.iter().enumerate() {
                for step in &list.deferred().copies {
                    let at = step as *const Step as usize;
                    let item = |kind, from, len, src, shadow| PlanItem { list: i, at, kind, from, to: from + len, src, shadow };
                    items.push(match step {
                        &Step::Copy(dst, src, len, _) => item(0, dst, len, src, None),
                        &Step::Fill(dst, src, len, _) => item(1, src, len, dst, None),
                        Step::Refresh(shadow, address, len, _) => item(2, *address, *len, 0, Some(shadow.clone())),
                        Step::Exact(shadow, address, len, _) => item(3, *address, *len, 0, Some(shadow.clone())),
                        &Step::HostRead(src, len, _) => item(3, src, len, 0, None),
                        Step::GpuWrite(shadow, address, len) => {
                            // The list holds this shadow throughout planning. Only
                            // its identity and byte range participate in conflicts.
                            gpu_writes.record(Arc::as_ptr(shadow) as usize, i, *address, *address + *len);
                            item(4, *address, *len, 0, None)
                        }
                        Step::Run(_) => item(5, 0, 0, 0, None),
                        Step::Host(_) => continue,
                    });
                }
            }
            if items.iter().any(|t| t.kind == 5) {
                items.clear();
                return;
            }
            if fill_late() {
                let met = items.iter().filter(|t| t.kind == 1 && any_written(t.from, t.to)).count();
                FILL_LATE[3].fetch_add(met as u64, Ordering::Relaxed);
            }
            let one_owner = |from: usize, to: usize| -> Option<usize> {
                let mut iter = by_copy.iter().filter(|&&(_, a, b)| a < to && from < b).map(|&(o, _, _)| o);
                let first = iter.next()?;
                iter.all(|o| o == first).then_some(first)
            };
            let usable = |c: &crate::shadow::Shadow, from: usize, len: usize| {
                !c.writes_stay() && c.offset_in(from as u64).is_some() && c.left(from as u64) >= len as u64
            };
            let key = |c: &Arc<crate::shadow::Shadow>| Arc::as_ptr(c) as usize;
            fn take(reads: &mut Vec<usize>, writes: &mut Vec<usize>, from: &[usize], to: usize) -> bool {
                if from.iter().any(|f| writes.contains(f) || *f == to) || reads.contains(&to) {
                    return false;
                }
                reads.extend(from.iter().copied());
                writes.push(to);
                true
            }
            PLANNED.with(|plan_cell| {
                let mut plan = plan_cell.borrow_mut();
                plan.clear();
                for (n, t) in items.iter().enumerate() {
                    match t.kind {
                        1 if fill_late() => {
                            let (src, len, dst) = (t.from, t.to - t.from, t.src);
                            if !any_written(src, src + len) {
                                continue;
                            }
                            if let Some(owner) = one_owner(src, src + len)
                                && let Some(shadow) = crate::shadow::find(src as u64, len as u64)
                                && key(&shadow) == owner
                                && usable(&shadow, src, len)
                                && let Some(from) = shadow.offset_in(src as u64)
                                && let Some((chunk, at)) = runs[t.list].fill_chunk(dst, len)
                                && !gpu_writes.overlaps(owner, t.list, src, src + len)
                            {
                                plan.insert(t.at, Planned::Fill(shadow, chunk, at, from, t.list, src, src + len));
                            } else {
                                plan.insert(t.at, Planned::Wait(t.list, src, src + len));
                            }
                        }
                        0 if copy_late() && card => {
                            let (dst, src, len) = (t.from, t.src, t.to - t.from);
                            if !any_written(src, src + len) && !any_written(dst, dst + len) {
                                continue;
                            }
                            let why: Result<Planned, &str> = (|| {
                                if touches(written, dst, dst + len) {
                                    return Err("flights write its destination");
                                }
                                let source = crate::shadow::find(src as u64, len as u64).ok_or("no host copy of its source")?;
                                let dest = crate::shadow::find(dst as u64, len as u64).ok_or("no host copy of its destination")?;
                                if !usable(&source, src, len) || !usable(&dest, dst, len) || key(&source) == key(&dest) {
                                    return Err("the fed heap's copy, too short, or the same copy");
                                }
                                if by_copy.iter().any(|&(o, a, b)| a < src + len && src < b && o != key(&source)) {
                                    return Err("another copy's shaders write its source");
                                }
                                let mut extra: Vec<(Arc<crate::shadow::Shadow>, usize, usize)> = Vec::new();
                                for (m, u) in items.iter().enumerate() {
                                    if m == n {
                                        continue;
                                    }
                                    if m > n && u.kind == 0 && u.src < dst + len && dst < u.src + (u.to - u.from) {
                                        return Err("another title buffer copy after it reads its destination");
                                    }
                                    if !(u.from < dst + len && dst < u.to) {
                                        continue;
                                    }
                                    match (u.kind, &u.shadow) {
                                        (2 | 4, Some(c)) if key(c) == key(&dest) => {}
                                        (1, _) if m < n && !(fill_late() && any_written(u.from, u.to)) => {}
                                        (2 | 3, _) if m < n => {}
                                        (2, Some(c)) => {
                                            if key(c) == key(&source) {
                                                return Err("its source's copy holds its destination's bytes");
                                            }
                                            if extra.iter().any(|e| key(&e.0) == key(c)) {
                                                continue;
                                            }
                                            let (start, n) = c.span();
                                            let (a, b) = (dst.max(start as usize), (dst + len).min((start + n) as usize));
                                            if a >= b || !usable(c, a, b - a) {
                                                return Err("another copy over its destination is the fed heap's, or too short");
                                            }
                                            extra.push((c.clone(), a, b));
                                        }
                                        (4, _) => return Err("another copy's shaders write its destination in this submission"),
                                        (0, _) => return Err("another title buffer copy writes its destination"),
                                        (1, _) => return Err("a fill after it reads its destination"),
                                        (3, _) => return Err("a texture, a read on the CPU or an exact refresh after it reads its destination"),
                                        _ => return Err("another step of the submission touches its destination"),
                                    }
                                }
                                let tos: Vec<usize> = std::iter::once(key(&dest)).chain(extra.iter().map(|e| key(&e.0))).collect();
                                if tos.iter().any(|&to| to == key(&source) || reads.contains(&to)) || writes.contains(&key(&source)) {
                                    return Err("its copies meet another card copy of the list");
                                }
                                for &to in &tos {
                                    take(reads, writes, &[key(&source)], to);
                                }
                                Ok(Planned::Copy(source, dest, src, len, extra))
                            })();
                            #[cfg(feature = "diagnostics")]
                            say_blocked_copy(runs[t.list], dst, src, len, by_copy, why.as_ref().err().copied());
                            match why {
                                Ok(p) => {
                                    plan.insert(t.at, p);
                                }
                                Err(_) => {
                                    CARD_ORDER[2].fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                        2 if refresh_late() && card => {
                            let Some(copy) = &t.shadow else { continue };
                            let (from, to) = (t.from, t.to);
                            let mine = key(copy);
                            if !touches_other(written, by_copy, mine, from, to) {
                                continue;
                            }
                            let why: Result<Planned, &str> = (|| {
                                let mut pieces = Vec::new();
                                let mut sources = Vec::new();
                                for &(o, a, b) in by_copy.iter().filter(|&&(o, a, b)| o != mine && a < to && from < b) {
                                    let (a, b) = (a.max(from), b.min(to));
                                    if o == 0 {
                                        return Err("a read-back writes those bytes");
                                    }
                                    if by_copy.iter().any(|&(p, c, d)| p != o && c < b && a < d) {
                                        return Err("two copies' shaders write the same bytes");
                                    }
                                    let source = owners.get(&o).cloned().ok_or("the writing flight is being landed")?;
                                    if !usable(&source, a, b - a) || !usable(copy, a, b - a) {
                                        return Err("the fed heap's copy, or too short");
                                    }
                                    if gpu_writes.overlaps(mine, usize::MAX, a, b) {
                                        return Err("its own shaders write those bytes in this submission");
                                    }
                                    sources.push(o);
                                    pieces.push((source, a, b));
                                }
                                if !take(reads, writes, &sources, mine) {
                                    return Err("its copies meet another card copy of the list");
                                }
                                Ok(Planned::Refresh(pieces))
                            })();
                            #[cfg(feature = "diagnostics")]
                            say_blocked_refresh(copy, from, to, by_copy, why.as_ref().err().copied());
                            match why {
                                Ok(p) => {
                                    plan.insert(t.at, p);
                                }
                                Err(_) => {
                                    CARD_ORDER[5].fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            });
            items.clear();
        });
        owners.clear();
    });
}

/// After the submission's write-watch asking: takes off the plan
/// ([`plan_card_order`]) each step whose source copy the title wrote under
/// the flights' declared writes since the copy took it
/// (`Shadow::stale_why`): on the card that copy holds older bytes
/// there than title memory where the flights' shaders write nothing, and
/// the card would copy those. A fill so taken off is done on the CPU once
/// its flights have landed (`Planned::Wait`); whether a copy or a refresh
/// was taken off (the submission may then be blocked).
fn recheck_plan() -> bool {
    // Whether the source piece `[a, a + n)` of `w` still holds bytes the
    // title changed after the copy took them (`kind`: 0 a copy, 1 a
    // refresh, 2 a fill; counted in `RECHECK`).
    let stale = |w: &crate::shadow::Shadow, a: usize, n: usize, kind: usize| -> bool {
        let Some(why) = w.stale_why(a, n) else {
            return false;
        };
        RECHECK[kind * 3 + why].fetch_add(1, Ordering::Relaxed);
        true
    };
    PLANNED.with(|p| {
        let mut p = p.borrow_mut();
        let before = p.len();
        let mut waits = Vec::new();
        p.retain(|at, planned| match planned {
            Planned::Copy(source, _, src, len, _) => !stale(source, *src, *len, 0),
            &mut Planned::Fill(ref shadow, _, _, _, list, from, to) => {
                if stale(shadow, from, to - from, 2) {
                    // On the CPU after all, once its flights have landed.
                    waits.push((*at, Planned::Wait(list, from, to)));
                    return false;
                }
                true
            }
            // Each piece looked at (and counted), not only up to the first
            // stale one.
            Planned::Refresh(pieces) => !pieces
                .iter()
                .fold(false, |any, (w, a, b)| stale(w, *a, b - a, 1) || any),
            Planned::Wait(..) => true,
        });
        let dropped = before - p.len();
        CARD_ORDER[6].fetch_add(dropped as u64, Ordering::Relaxed);
        p.extend(waits);
        before > p.len()
    })
}

/// Diagnostics: a title buffer copy whose bytes flights write, said for
/// the first 24 (destination, source, bytes): the copies on both sides,
/// whose writes it meets, the pipelines its list binds, and why it is not
/// done on the card if it is not.
#[cfg(feature = "diagnostics")]
fn say_blocked_copy(
    list: &HostList,
    dst: usize,
    src: usize,
    len: usize,
    by_copy: &[(usize, usize, usize)],
    why: Option<&str>,
) {
    static SAID: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(Vec::new());
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if said.len() >= 24 || said.contains(&(dst, src, len)) {
            return;
        }
        said.push((dst, src, len));
    }
    let span = |at: usize| {
        crate::shadow::find(at as u64, len as u64).map(|c| {
            let (a, n) = c.span();
            format!(
                "{a:#x}+{n:#x}{}",
                if c.carded() { " on the card" } else { "" }
            )
        })
    };
    let met: Vec<String> = by_copy
        .iter()
        .filter(|&&(_, a, b)| a < src + len && src < b || a < dst + len && dst < b)
        .map(|&(o, a, b)| format!("{a:#x}..{b:#x} by {o:#x}"))
        .collect();
    let pipelines: Vec<String> = list
        .pipelines
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .take(4)
        .cloned()
        .collect();
    tracing::debug!(
        dst = format_args!("{dst:#x}"),
        src = format_args!("{src:#x}"),
        len,
        source = ?span(src),
        destination = ?span(dst),
        met = ?met,
        pipelines = ?pipelines,
        on_card = why.is_none(),
        why_not = why.unwrap_or(""),
        "settles: a title buffer copy reads or writes bytes flights' shaders write (the first 24)"
    );
}

/// Diagnostics: as [`say_blocked_copy`], for a refresh over bytes another
/// copy's shaders write (the first 24 copies and ranges).
#[cfg(feature = "diagnostics")]
fn say_blocked_refresh(
    copy: &crate::shadow::Shadow,
    from: usize,
    to: usize,
    by_copy: &[(usize, usize, usize)],
    why: Option<&str>,
) {
    static SAID: Mutex<Vec<(u64, usize, usize)>> = Mutex::new(Vec::new());
    let (start, n) = copy.span();
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if said.len() >= 24 || said.contains(&(start, from, to)) {
            return;
        }
        said.push((start, from, to));
    }
    let met: Vec<String> = by_copy
        .iter()
        .filter(|&&(_, a, b)| a < to && from < b)
        .map(|&(o, a, b)| format!("{a:#x}..{b:#x} by {o:#x}"))
        .collect();
    tracing::debug!(
        copy = format_args!("{start:#x}+{n:#x}{}", if copy.carded() { " on the card" } else { "" }),
        id = format_args!("{:#x}", copy as *const _ as usize),
        range = format_args!("{from:#x}..{to:#x}"),
        met = ?met,
        on_card = why.is_none(),
        why_not = why.unwrap_or(""),
        "settles: a refresh meets bytes another copy's shaders write (the first 24)"
    );
}

/// Whether `[from, to)` touches one of `ranges` (in order, joined).
fn touches(ranges: &[(usize, usize)], from: usize, to: usize) -> bool {
    if from >= to {
        return false;
    }
    let at = ranges.partition_point(|r| r.1 <= from);
    ranges.get(at).is_some_and(|r| r.0 < to)
}

/// Whether `[from, to)` of `copy` overlaps an in-flight write belonging to
/// another host copy or to a read-back (`owner == 0`).
fn touches_other(
    written: &[(usize, usize)],
    by_copy: &[(usize, usize, usize)],
    copy: usize,
    from: usize,
    to: usize,
) -> bool {
    touches(written, from, to)
        && by_copy
            .iter()
            .any(|&(owner, a, b)| owner != copy && a < to && b > from)
}

/// `ranges` with `more`, in order, joined where they overlap or touch.
fn join_ranges(ranges: &mut Vec<(usize, usize)>, more: impl IntoIterator<Item = (usize, usize)>) {
    ranges.extend(more.into_iter().filter(|r| r.0 < r.1));
    ranges.sort_unstable();
    // dedup_by passes the later element first. Extend the surviving
    // interval in place, preserving capacity across submissions.
    ranges.dedup_by(|next, prev| {
        if next.0 > prev.1 {
            return false;
        }
        prev.1 = prev.1.max(next.1);
        true
    });
}

/// `(owner, from, to)` ranges joined per `owner` where they overlap or touch.
fn join_copy_ranges(
    ranges: &mut Vec<(usize, usize, usize)>,
    more: impl IntoIterator<Item = (usize, usize, usize)>,
) {
    ranges.extend(more.into_iter().filter(|r| r.1 < r.2));
    ranges.sort_unstable();
    ranges.dedup_by(|next, prev| {
        if next.0 != prev.0 || next.1 > prev.2 {
            return false;
        }
        prev.2 = prev.2.max(next.2);
        true
    });
}

/// Whether anything is in the air.
fn flying() -> bool {
    if !late() {
        return false;
    }
    let line = line();
    // (With the relay: also while flights are being landed.)
    line.settling || line.line.iter().any(|l| matches!(l, Late::Run(_)))
}

/// With flights in the air ([`late`]): why `runs` cannot be prepared
/// before they are settled, if so. Preparing reads title memory on the
/// CPU (the title's buffer copies, fills of upload memory, textures, or
/// another host copy over the same bytes) and runs steps of ours that may
/// read or write it anywhere; what the flights write is not there yet.
fn late_blocked(runs: &[&HostList]) -> Option<usize> {
    let _zone = jaxe_tracy::zone!("late_blocked");
    LINE_SNAP.with(|snap| {
        let mut snap = snap.borrow_mut();
        let (written, by_copy, _) = &mut *snap;
        written.clear();
        by_copy.clear();
        {
            let line = line();
            if line.written.is_empty() {
                return None;
            }
            written.extend_from_slice(&line.written);
            by_copy.extend_from_slice(&line.by_copy);
        }
        blocked_by(written, by_copy, runs, true)
    })
}

/// [`blocked_by`] over one slice of steps against `written` (joined) and
/// `by_copy` (per owner): `(reason,
/// read_stat)`, with `WHY_RUN` taking precedence over an earlier `WHY_READ`.
/// Merges #191 (aliased refreshes, read-backs, late writes) and #207
/// (`Step::HostRead`, run-first ordering).
fn blocked_by_steps<'a>(
    written: &[(usize, usize)],
    by_copy: &[(usize, usize, usize)],
    steps: impl IntoIterator<Item = &'a Step>,
) -> Option<(usize, Option<usize>)> {
    if written.is_empty() {
        return None;
    }
    let any_written = |from: usize, to: usize| touches(written, from, to);
    let mut read_stat: Option<Option<usize>> = None;
    for step in steps {
        match step {
            &Step::Copy(dst, src, len, _) => {
                // Done on the card in queue order ([`copy_late`]).
                if planned(step) {
                    continue;
                }
                if read_stat.is_none()
                    && (any_written(src, src + len) || any_written(dst, dst + len))
                {
                    read_stat = Some(Some(15));
                }
            }
            &Step::Fill(_, src, len, _) => {
                // Done on the card in the list's prelude ([`fill_late`]).
                if read_stat.is_none() && !planned(step) && any_written(src, src + len) {
                    read_stat = Some(Some(16));
                }
            }
            &Step::HostRead(src, len, _) => {
                if read_stat.is_none() && any_written(src, src + len) {
                    read_stat = Some(Some(16));
                }
            }
            Step::Refresh(shadow, address, len, _) => {
                if read_stat.is_none() && !planned(step) {
                    let (from, to) = (*address, *address + *len);
                    let copy = std::sync::Arc::as_ptr(shadow) as usize;
                    if touches_other(written, by_copy, copy, from, to) {
                        read_stat = Some(Some(17));
                    }
                }
            }
            // A refresh of exactly a range reads title memory as a refresh does.
            Step::Exact(shadow, address, len, _) => {
                if read_stat.is_none() {
                    let (from, to) = (*address, *address + *len);
                    let copy = std::sync::Arc::as_ptr(shadow) as usize;
                    if touches_other(written, by_copy, copy, from, to) {
                        read_stat = Some(Some(17));
                    }
                }
            }
            Step::Run(_) => return Some((WHY_RUN, None)),
            Step::GpuWrite(..) | Step::Host(_) => {}
        }
    }
    read_stat.map(|stat| (WHY_READ, stat))
}

/// [`late_blocked`] against `written` (joined) and `by_copy` (per owner);
/// `count` whether the kind of read is
/// counted for the frame line.
fn blocked_by(
    written: &[(usize, usize)],
    by_copy: &[(usize, usize, usize)],
    runs: &[&HostList],
    count: bool,
) -> Option<usize> {
    if written.is_empty() {
        return None;
    }
    let mut read_stat: Option<Option<usize>> = None;
    for list in runs {
        let deferred = list.deferred();
        if let Some((why, stat)) = blocked_by_steps(written, by_copy, &deferred.copies) {
            if why == WHY_RUN {
                return Some(WHY_RUN);
            }
            if read_stat.is_none() {
                read_stat = Some(stat);
            }
        }
    }
    if let Some(stat) = read_stat {
        if count && let Some(slot) = stat {
            LATE_STATS[slot].fetch_add(1, Ordering::Relaxed);
        }
        return Some(WHY_READ);
    }
    None
}

/// With flights in the air, after the submission's write-watch asking:
/// whether `runs` refresh a range of a host copy that a flight's shaders
/// may write and that the title wrote since it was last copied. The
/// refresh leaves ranges shaders are writing alone (`Shadow::update`), so
/// the title's bytes there would reach the card a submission late.
fn stale_under_flights(runs: &[&HostList]) -> bool {
    thread_local! {
        static STALE_SPANS: std::cell::RefCell<Vec<(std::sync::Arc<crate::shadow::Shadow>, usize, usize)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    STALE_SPANS.with(|cell| {
        let mut spans = cell.borrow_mut();
        spans.clear();
        for list in runs {
            for step in &list.deferred().copies {
                // A range brought up to date exactly by the engine's size
                // (`Step::Exact`) leaves what shaders may be writing alone just
                // as a plain refresh does.
                let refreshed = match step {
                    Step::Refresh(shadow, address, len, _) => Some((shadow, address, len)),
                    Step::Exact(shadow, address, len, _) => Some((shadow, address, len)),
                    _ => None,
                };
                if let Some((shadow, address, len)) = refreshed
                    && shadow.writes_pending()
                {
                    match spans
                        .iter_mut()
                        .find(|s| std::sync::Arc::ptr_eq(&s.0, shadow))
                    {
                        Some(s) => (s.1, s.2) = (s.1.min(*address), s.2.max(*address + *len)),
                        None => spans.push((shadow.clone(), *address, *address + *len)),
                    }
                }
            }
        }
        if spans.is_empty() {
            return false;
        }
        // The title's bytes are put in beside the flights' writes; a settle is
        // still due where that could not be done. At most this many changed
        // runs go up to copies in the card's memory, each a copy of its own
        // there.
        let mut runs_left = 512;
        let stale = spans.iter().any(|(shadow, from, to)| {
            shadow.merge_under_writes(*from, *to - *from, &mut runs_left)
        });
        spans.clear();
        stale
    })
}

/// A fence signal on a queue ([`late`]): goes behind the flights in the
/// air, if there are any, and is set when they are settled. Whether it
/// did; if not the caller sets the fence now.
pub(crate) fn late_signal(fence: crate::object::This, value: u64) -> bool {
    if !late() {
        return false;
    }
    let mut line = line();
    if line.line.is_empty() && !line.settling {
        return false;
    }
    line.line
        .push(Late::Signal(crate::fence::FenceRef::retain(fence), value));
    LATE_STATS[14].fetch_add(1, Ordering::Relaxed);
    drop(line);
    // The relay processes signals. The queue helper has no work yet.
    RELAY_MOVED.notify_one();
    true
}

/// A queue stands at `wait`, which memory does not meet now ([`late`]):
/// whether it is met once the flights in the air have run. A flight's
/// bottom-of-pipe write of a value that meets it says yes without a wait
/// for the card: the part behind the wait goes to the card behind the
/// write's mark (the fence signal behind the list that holds the write,
/// [`Sent`]'s `writes`), which is the order the wait asks for; on the
/// flight's own host queue that is the queue's order, on the other a wait
/// for that value of the flight's queue's fence. If the flights may write
/// the value in a way not known here (shaders, a timestamp, another
/// width), they are settled and memory is asked again. If it is met: per
/// host queue (`crate::queues`) the fence value it waits behind (0: none).
pub(crate) fn late_met(wait: &crate::list::ValueWait) -> Option<[u64; 2]> {
    let (address, bytes) = wait.place();
    {
        let line = line();
        if line.line.is_empty() && line.in_hand.is_empty() {
            return None;
        }
        let mut unsure = touches(&line.written, address, address + bytes);
        // (With the relay: first the writes of flights being landed, which
        // the card has run.)
        // A write of a flight in the air counts from its own mark: the value
        // of the flight's host queue fence signalled behind the list that
        // holds it, which is the flight's own fence unless that list ends
        // at the write.
        let mut flight = None;
        let writes = line
            .in_hand
            .iter()
            .map(|(at, what, n)| (None, at, what, n))
            .chain(line.line.iter().filter_map(|item| match item {
                Late::Run(f) => {
                    flight = Some((f.queue, f.fence));
                    None
                }
                Late::Write(at, what, n, mark) => {
                    Some((flight.map(|(q, f)| (q, f, *mark)), at, what, n))
                }
                Late::Signal(..) => None,
            }));
        for (by, at, what, n) in writes {
            if *at >= address + bytes || address >= *at + *n {
                continue;
            }
            match what {
                crate::queue::Written::Value(v) if *at == address && *n >= bytes => {
                    if wait.holds_for(*v) {
                        LATE_STATS[13].fetch_add(1, Ordering::Relaxed);
                        let mut after = [0; 2];
                        if let Some((queue, fence, mark)) = by {
                            after[queue] = if mark == 0 { fence } else { mark.min(fence) };
                            crate::queues::met_at(mark != 0 && mark < fence);
                        }
                        return Some(after);
                    }
                }
                _ => unsure = true,
            }
        }
        if !unsure {
            return None;
        }
    }
    settle_now(WHY_VALUE);
    wait.met().then_some([0; 2])
}

/// Settles the flights in the air, if any ([`Host::settle`]), for reason
/// `why` (one of the `WHY_` places). Not from inside a submission.
pub(crate) fn settle_now(why: usize) {
    if !late() {
        return;
    }
    let Some(host) = host() else {
        return;
    };
    let locking = crate::submitzones::within(crate::submitzones::Kind::Lock);
    let mut submitted = host.submitted.lock().unwrap_or_else(|e| e.into_inner());
    drop(locking);
    host.settle(&mut submitted, why);
}

/// [`settle_now`] for a fence the title blocks on.
pub(crate) fn settle_for_fence() {
    settle_now(WHY_FENCE);
}

/// Since the last frame-rate line, with [`late`]: the most host lists
/// waiting in [`Line::landed`] at once, and the longest time in
/// microseconds from a flight's landing to the reset of its lists.
static LAND_STATS: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// The lander ([`late`]): resets the host lists of landed flights and keeps
/// them for reuse, as a queue does for the lists it ran
/// (`crate::list::recycle`: descriptor slots, scratch chunks, allocator
/// leases, each behind a lock of its own). A thread of its own, so that a
/// wait elsewhere (the helper's for the card or for a queue's release)
/// never leaves landed lists piling up with what they hold. It waits only
/// on the line's lock and [`LISTS_READY`], and takes the whole list at
/// once; it is the only thread that takes from it, so nothing is given
/// back twice. No one waits for the list to drain: the count of lists in
/// the air ([`LATE_MOST`]) leaves landed lists out. It never ends; the
/// process ends it.
fn lander() {
    frame_thread();
    crate::perf_flags::helper_priority();
    loop {
        let landed = {
            let mut line = line();
            while line.landed.is_empty() {
                let _noted = crate::stall::doing(crate::stall::Doing::Idle, 0);
                line = LISTS_READY.wait(line).unwrap_or_else(|e| e.into_inner());
            }
            std::mem::take(&mut line.landed)
        };
        let _zones = crate::submitzones::enter(crate::submitzones::Place::Land);
        if landed.len() == 1 {
            let Some((at, lists, order)) = landed.into_iter().next() else {
                unreachable!()
            };
            crate::list::recycle(lists, &order);
            LAND_STATS[1].fetch_max(at.elapsed().as_micros() as u64, Ordering::Relaxed);
        } else {
            let mut max_at = None::<std::time::Instant>;
            let mut batches = Vec::with_capacity(landed.len());
            for (at, lists, order) in landed {
                max_at = Some(match max_at {
                    Some(prev) if prev < at => prev,
                    _ => at,
                });
                batches.push((lists, order));
            }
            crate::list::recycle_many(batches);
            if let Some(at) = max_at {
                LAND_STATS[1].fetch_max(at.elapsed().as_micros() as u64, Ordering::Relaxed);
            }
        }
    }
}

/// The thread that looks at what queues hold once something was landed
/// away from a queue's own calls ([`late`]; it takes locks a waiter may
/// hold). It never ends; the process ends it.
fn late_helper() {
    frame_thread();
    crate::perf_flags::helper_priority();
    loop {
        {
            let mut line = line();
            while !line.poke {
                let _noted = crate::stall::doing(crate::stall::Doing::Idle, 0);
                line = LINE_MOVED.wait(line).unwrap_or_else(|e| e.into_inner());
            }
            line.poke = false;
        }
        let _zone = jaxe_tracy::zone!("queues looked at after a landing");
        crate::queue::release_held(false, crate::queue::Releaser::Helper);
    }
}

/// Starts the threads of [`late`], once: the one that looks at what
/// queues hold, the lander, and the one that lands flights.
fn late_threads() {
    static HELPER: std::sync::Once = std::sync::Once::new();
    HELPER.call_once(|| {
        if let Err(e) = std::thread::Builder::new().name("jaxe-late-wait".into()).spawn(late_helper) {
            tracing::warn!(error = %e, "submissions: no thread to look at what queues hold once flights land");
        }
        // Without it landed lists would never come back for reuse.
        if let Err(e) = std::thread::Builder::new().name("jaxe-land".into()).spawn(lander) {
            fail(format_args!("no thread to reset the lists of landed submissions: {e}"));
        }
        tracing::debug!("submissions: sent to the card without a wait for each, landed by a thread of their own");
        // Without it nothing would ever land.
        if let Err(e) = std::thread::Builder::new().name("jaxe-relay".into()).spawn(relay_worker) {
            fail(format_args!("no thread to land submissions sent ahead: {e}"));
        }
    });
}

/// With [`late`]: waits until `done` says so of the line, looked at each
/// time flights have landed. Counted as a settle for `why`, and its time
/// as waiting for the card. The caller may hold the submission lock: the
/// thread that lands flights never takes it.
fn relay_wait(why: usize, done: impl Fn(&Line) -> bool) {
    let mut line = line();
    if done(&line) {
        return;
    }
    LATE_STATS[1].fetch_add(1, Ordering::Relaxed);
    LATE_STATS[why].fetch_add(1, Ordering::Relaxed);
    if line
        .line
        .iter()
        .any(|item| matches!(item, Late::Run(f) if f.queue == crate::queues::COMPUTE))
    {
        crate::queues::settled();
    }
    let was_working = working(false);
    let zone = crate::submitzones::within(crate::submitzones::Kind::Landings);
    let waiting = std::time::Instant::now();
    let noted = crate::stall::doing(crate::stall::Doing::LineWait, why as u64);
    while !done(&line) {
        line = LINE_LANDED.wait(line).unwrap_or_else(|e| e.into_inner());
    }
    drop(noted);
    drop(line);
    drop(zone);
    stood(waiting);
    working(was_working);
    let us = waiting.elapsed().as_micros() as u64;
    LATE_STATS[12].fetch_add(us, Ordering::Relaxed);
    LATE_WAITED[why.min(10)].fetch_add(us, Ordering::Relaxed);
    SUBMISSION_US[1].fetch_add(us, Ordering::Relaxed);
}

/// What the thread that lands flights fetches card copies' pieces with
/// ([`late`]): a list, a fence and an event of its own (the host's are
/// behind the submission lock), and the memory the pieces come down to.
struct RelayFetch {
    list: Prelude,
    fence: ID3D12Fence,
    event: HANDLE,
    /// The last value signalled on `fence`.
    sent: u64,
    /// Buffer, mapping, bytes.
    buffer: Option<(ID3D12Resource, usize, u64)>,
}

/// The thread that lands flights ([`late`]): as soon as the card has run
/// the first flights of the line it takes them, with what follows them,
/// and does what they left to do ([`Host::relay_land`]); else it waits for
/// the card, or for a flight. It takes neither the submission lock nor
/// anything a caller of [`Host::settle`] may hold: resetting the landed
/// lists is left to [`lander`], looking at what queues hold to
/// [`late_helper`].
fn relay_worker() {
    frame_thread();
    let Some(host) = host() else {
        return;
    };
    #[cfg(feature = "diagnostics")]
    crate::copystat::own_thread();
    // Its merges spread over threads are counted apart from the submitting
    // thread's refreshes and snapshots.
    crate::shadow::wide_behind();
    // SAFETY: a plain event of our own.
    let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
        fail(format_args!(
            "no event for the thread that lands submissions sent ahead"
        ));
    };
    let mut fetch: Option<RelayFetch> = None;
    loop {
        let next = {
            let mut line = line();
            loop {
                if line.line.is_empty() {
                    let _noted = crate::stall::doing(crate::stall::Doing::Idle, 0);
                    line = RELAY_MOVED.wait(line).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                let fence = |l: &Late| match l {
                    Late::Run(flight) => Some((flight.queue, flight.fence)),
                    _ => None,
                };
                // SAFETY: plain queries.
                let completed = host
                    .fences
                    .each_ref()
                    .map(|f| unsafe { f.GetCompletedValue() });
                let n = landable(line.line.iter().map(fence), completed);
                if n == 0 {
                    // The first thing is a flight the card has not run.
                    break Err(
                        fence(&line.line[0]).expect("only a pending flight blocks the relay")
                    );
                }
                break Ok((line.begin_landing(n, completed), completed));
            }
        };
        match next {
            Ok((items, completed)) => host.relay_land(items, completed, &mut fetch),
            Err((queue, target)) => {
                let waiting = std::time::Instant::now();
                let _noted = crate::stall::doing(crate::stall::Doing::CardWait, target);
                // SAFETY: the flight's queue's fence and this thread's event.
                let waited = unsafe {
                    host.fences[queue]
                        .SetEventOnCompletion(target, event)
                        .map(|()| {
                            wait_card(event, "the relay");
                        })
                };
                if waited.is_err() {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                RELAY_STATS[2].fetch_add(waiting.elapsed().as_micros() as u64, Ordering::Relaxed);
            }
        }
    }
}

impl Line {
    fn begin_landing(&mut self, n: usize, completed: [u64; 2]) -> Vec<Late> {
        self.settling = true;
        self.landing_completed = completed;
        self.landing_targets = [None; 2];
        let items: Vec<Late> = self.line.drain(..n).collect();
        self.in_hand.clear();
        self.in_hand.extend(items.iter().filter_map(|l| match l {
            Late::Write(at, what, bytes, _) => Some((*at, *what, *bytes)),
            Late::Run(flight) => {
                self.landing_targets[flight.queue] = Some(flight.fence);
                None
            }
            Late::Signal(..) => None,
        }));
        items
    }
}

fn check_relay_completion(
    completed: [u64; 2],
    wine: bool,
    query: impl FnOnce() -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    // Native GetCompletedValue reports UINT64_MAX on removal. For normal
    // values the fences already certify this prefix. Asking the driver again
    // can block the relay with completed readbacks and list slots still held.
    if completed.contains(&u64::MAX) {
        query()?;
        // Never retire an unproven flight, even if the driver disagrees.
        return Err(DXGI_ERROR_DEVICE_REMOVED.into());
    }
    // vkd3d-proton can report ordinary fence values after device loss.
    if wine {
        return query();
    }
    Ok(())
}

#[cfg(test)]
static RELAY_QUERIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The relay can be waiting inside D3D12 even after the fence event fired.
/// Keep the wait note scoped to the query, excluding readbacks and DRED.
fn relay_device_status(device: &ID3D12Device, first: u64) -> windows::core::Result<()> {
    #[cfg(test)]
    RELAY_QUERIES.fetch_add(1, Ordering::Relaxed);
    let checking = crate::stall::doing(crate::stall::Doing::RelayDeviceCheck, first);
    // SAFETY: a plain query on the relay's live device.
    let status = unsafe { device.GetDeviceRemovedReason() };
    drop(checking);
    if let Err(reason) = &status {
        // Report before the much larger flight dump and any more driver calls.
        tracing::error!(
            "relay: GetDeviceRemovedReason returned {:#010x} at submission {first}",
            reason.code().0 as u32
        );
    }
    status
}

/// [`late`]: what shaders wrote to the declared ranges `back` of copies
/// in the PC's memory goes into title memory. As [`hand_back`], each byte
/// once, the pieces that differ found on several threads; but the merge is
/// `Shadow::relay_merge`, which does not write the copy, and the ranges
/// are not done with here (each flight's are, afterwards).
fn relay_hand_back(back: &[Declared]) {
    let _zone = jaxe_tracy::zone!("relay: hand back what shaders wrote");
    let mut work: Vec<(std::sync::Arc<crate::shadow::Shadow>, usize, usize)> = Vec::new();
    for (shadow, declared) in back {
        if shadow.carded() {
            continue;
        }
        let mut spans: Vec<(usize, usize)> = Vec::new();
        join_ranges(&mut spans, declared.iter().copied());
        for &(from, to) in &spans {
            shadow.relay_compared(from, to - from);
        }
        work.extend(
            spans
                .into_iter()
                .map(|(from, to)| (shadow.clone(), from, to)),
        );
    }
    if work.is_empty() {
        return;
    }
    #[cfg(feature = "diagnostics")]
    let scanning = std::time::Instant::now();
    // Looked through without a lock: a piece that changes meanwhile (a
    // later flight writing, the title's bytes going in) is found now or by
    // that flight's landing, and the merge looks again under the lock.
    let found = crate::shadow::find_all(&work);
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(
        crate::copystat::C::BackScanUs,
        scanning.elapsed().as_micros() as u64,
    );
    let (mut now, mut title) = (Vec::new(), Vec::new());
    for ((shadow, from, to), found) in work.iter().zip(found) {
        let mut written = 0;
        for (at, n) in found {
            written += shadow.relay_merge(at, n, &mut now, &mut title);
        }
        COPY_BACK[1].fetch_add(written as u64, Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        crate::copystat::compared(*from, to - from, written);
        let _ = (from, to);
    }
}

/// For the frame-rate line, with [`late`]: what the line of flights did
/// per frame since the last one.
fn late_line(frames: f64) {
    if !late() {
        return;
    }
    let s: Vec<f64> = LATE_STATS
        .iter()
        .map(|s| s.swap(0, Ordering::Relaxed) as f64 / frames)
        .collect();
    tracing::debug!(
        "submissions sent ahead per frame: {:.1} in {:.1} settles, {:.1} ms waiting for the card in them; \
         settled for: a synchronous submission or present {:.1}, a wait for a memory value {:.1}, \
         title memory changed under shader writes {:.1}, title memory read {:.1} (by a buffer copy {:.1}, a fill of upload memory {:.1}, \
         another copy {:.1}), a step of ours {:.1}, lists in the air {:.1}, \
         a blocking fence wait {:.1}; \
         {:.1} waits for memory values met by a flight's bottom-of-pipe write, {:.1} fence signals set behind flights",
        s[0],
        s[1],
        s[12] / 1000.0,
        s[WHY_SYNC],
        s[WHY_VALUE],
        s[WHY_STALE],
        s[WHY_READ],
        s[15],
        s[16],
        s[17],
        s[WHY_RUN],
        s[WHY_MOST],
        s[WHY_FENCE],
        s[13],
        s[14],
    );
    {
        let most = LAND_STATS[0].swap(0, Ordering::Relaxed);
        let longest = LAND_STATS[1].swap(0, Ordering::Relaxed) as f64 / 1000.0;
        let r = crate::queue::release_waited().map(|us| us as f64 / 1000.0 / frames);
        tracing::debug!(
            "landed lists: at most {most} waiting at once for their reset, {longest:.2} ms the longest from a landing to its reset; \
             waiting to look at what queues hold, per frame: the title's queue calls {:.2} ms, its presents {:.2}, \
             fence signals {:.2}, the thread that looks after a landing {:.2}, the memory value watcher {:.2}",
            r[0],
            r[1],
            r[2],
            r[3],
            r[4],
        );
        let m = crate::queue::merge_stats();
        if m[0] + m[1] + m[2] + m[3] > 0 {
            tracing::debug!(
                "merge submissions per frame: {:.1} held for merging, {:.1} title submissions merged into a sent flight, \
                 {:.1} flights sent from the pending buffer (of ~264 title submissions: {:.0} host submissions), \
                 {:.1} window expired without a merge",
                m[0] as f64 / frames,
                m[1] as f64 / frames,
                m[2] as f64 / frames,
                m[2] as f64 / frames,
                m[3] as f64 / frames,
            );
        }
        // JAXE_SUBMIT_STATS detailed counters.
        let s = crate::queue::submit_stats();
        let ecl = HOST_ECL_CALLS.swap(0, Ordering::Relaxed);
        if s[0] > 0 || ecl > 0 {
            tracing::debug!(
                "submit stats per frame: {:.1} title submissions ({:.1} merged into pending, {:.1} new pending, \
                 {:.1} unmergeable), {:.1} host ECL calls; flush reasons: signal {:.1}, wait {:.1}, present {:.1}, \
                 new-submission {:.1}",
                s[0] as f64 / frames,
                s[1] as f64 / frames,
                s[2] as f64 / frames,
                s[3] as f64 / frames,
                ecl as f64 / frames,
                s[4] as f64 / frames,
                s[5] as f64 / frames,
                s[6] as f64 / frames,
                s[7] as f64 / frames,
            );
        }
        let l = LAYER_ECL_STATS.each_ref().map(|c| c.swap(0, Ordering::Relaxed));
        if l.iter().any(|&v| v != 0) {
            tracing::debug!(
                "layer sends per frame: {:.1} ECL calls ({:.1} direct, {:.1} coalesced groups), \
                 {:.1} send batches coalesced, {:.1} layer ECL calls eliminated",
                (l[LAYER_DIRECT] + l[LAYER_GROUPS]) as f64 / frames,
                l[LAYER_DIRECT] as f64 / frames,
                l[LAYER_GROUPS] as f64 / frames,
                l[LAYER_BATCHES] as f64 / frames,
                l[LAYER_SAVED] as f64 / frames,
            );
        }
    }
    {
        let w: Vec<f64> = LATE_WAITED
            .iter()
            .map(|w| w.swap(0, Ordering::Relaxed) as f64 / 1000.0 / frames)
            .collect();
        tracing::debug!(
            "of the waiting for the card in settles, per frame, by what settled: a synchronous submission or present {:.1} ms, \
             a wait for a memory value {:.1}, title memory changed under shader writes {:.1}, \
             title memory read {:.1}, a step of ours {:.1}, lists in the air {:.1}, a blocking fence wait {:.1}",
            w[WHY_SYNC],
            w[WHY_VALUE],
            w[WHY_STALE],
            w[WHY_READ],
            w[WHY_RUN],
            w[WHY_MOST],
            w[WHY_FENCE],
        );
    }
    #[cfg(feature = "diagnostics")]
    {
        let r: Vec<u64> = READ_SETTLES
            .iter()
            .map(|r| r.swap(0, Ordering::Relaxed))
            .collect();
        let n = r[0].max(1) as f64;
        tracing::debug!(
            "settles for title memory read per frame (with the relay): {:.1}, each {:.1} ms; flights in the air when \
             one began {:.1}, still in the air when it ended {:.1} (the card kept busy behind it), {:.1} of them \
             left nothing in the air (the card idle until the next submission is prepared); {:.1} ms of the \
             relay's waits for fetches of card copies' pieces ended inside them (a fetch runs behind every flight \
             sent before it, so pieces come down inside their own flight where they can); \
             of the settling submissions' steps, {:.0} of {:.0} came before the first one the flights block (those \
             could be done while waiting); settles for the sweep (at least {} ms apart): {:.2} a frame, {:.1} \
             ms a frame",
            r[0] as f64 / frames,
            r[3] as f64 / 1e3 / n,
            r[1] as f64 / n,
            r[2] as f64 / n,
            r[5] as f64 / frames,
            r[4] as f64 / 1e3 / frames,
            r[8] as f64 / n,
            r[9] as f64 / n,
            sweep_settle_ms(),
            r[6] as f64 / frames,
            r[7] as f64 / 1e3 / frames,
        );
        let l: Vec<u64> = FILL_LATE
            .iter()
            .map(|r| r.swap(0, Ordering::Relaxed))
            .collect();
        tracing::debug!(
            "  fills of upload memory that met flights' writes when their submission began, per frame \
             (on: {}): {:.1}; done on the card in their list's prelude {:.1} ({:.3} MB, in {:.1} \
             lists' preludes, each a barrier that waits for the work before it, the copies and a barrier for the \
             scratch); the others on the CPU after the flights they meet: before their list's steps {:.1} waits \
             ({:.1} ms), the rest found those flights landed by then",
            u8::from(fill_late()),
            l[3] as f64 / frames,
            l[0] as f64 / frames,
            l[4] as f64 / 1e6 / frames,
            l[5] as f64 / frames,
            l[1] as f64 / frames,
            l[2] as f64 / 1e3 / frames,
        );
        tracing::debug!(
            "  tables' constant views in the fed graphics heap, read in the heap view with no copy: {:.1} a frame",
            CONSTANTS_IN_PLACE.swap(0, Ordering::Relaxed) as f64 / frames,
        );
        let c: Vec<f64> = CARD_CONSTANTS
            .iter()
            .map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames)
            .collect();
        tracing::debug!(
            "  constant views of bytes in a buffer on the card, a frame: tables' views of what flights write {:.1} \
             bound where they are, {:.1} copied on the card for not lying on 256 bytes, {:.1} for the view's room; \
             of memory the GPU owns {:.1} bound where they are, {:.1} copied for not lying on 256 bytes, {:.1} for \
             the view's room; root views of memory the GPU owns not on 256 bytes, copied {:.1}; of the tables' \
             views not on 256 bytes of their host buffer, {:.1} at a title address on 256 bytes, {:.1} inside a \
             piece: {:.1} filled on the CPU from its system copy (no copy), and copied on the card {:.1} of a \
             piece a program was declared to write, {:.1} with no scratch memory (a copy on the card is three \
             legacy barrier calls and ends an open render pass)",
            c[0],
            c[1],
            c[2],
            c[3],
            c[4],
            c[5],
            c[6],
            c[7],
            c[8],
            c[9],
            c[10],
            c[11],
        );
        let w: Vec<f64> = WIDE_REFRESH
            .iter()
            .map(|r| r.swap(0, Ordering::Relaxed) as f64)
            .collect();
        let lw: Vec<f64> = crate::watch::LOCK_WAITS
            .iter()
            .map(|r| r.swap(0, Ordering::Relaxed) as f64)
            .collect();
        tracing::debug!(
            "the refreshes spread over threads per frame: {:.1} flushes, {:.1} ms of wall time, \
             {:.0} jobs (a copy each) of {:.1} ms in all (so {:.1} threads at once on average), the longest job of each \
             flush {:.1} ms summed, the submitting thread in jobs itself {:.1} ms (it stood {:.1} ms waiting for the \
             others); waits for the guards' lock {:.1} ms ({:.0} of 0.1 ms or more), for the write-watch journal's {:.1} \
             ms ({:.0}), all threads",
            w[0] / frames,
            w[1] / 1e3 / frames,
            w[2] / frames,
            w[3] / 1e3 / frames,
            w[3] / w[1].max(1.0),
            w[4] / 1e3 / frames,
            w[5] / 1e3 / frames,
            (w[1] - w[5]).max(0.0) / 1e3 / frames,
            lw[0] / 1e3 / frames,
            lw[2] / frames,
            lw[1] / 1e3 / frames,
            lw[3] / frames,
        );
        let p = crate::shadow::wide_stats().map(|v| v as f64);
        let notes = crate::stall::notes();
        tracing::debug!(
            "  the threads kept for work spread over threads, per frame: calls from the submitting side {:.1}, {:.1} ms \
             of wall time, {:.1} ms of it waiting for the kept threads after its own jobs; calls from the thread that \
             lands flights {:.1}, {:.1} ms, {:.1} ms waiting; jobs of another call run by a caller {:.1}; the stall \
             diagnostic's notes {:.0} and lock takers noted {:.0}",
            p[0] / frames,
            p[1] / 1e3 / frames,
            p[2] / 1e3 / frames,
            p[3] / frames,
            p[4] / 1e3 / frames,
            p[5] / 1e3 / frames,
            p[6] / frames,
            notes[0] as f64 / frames,
            notes[1] as f64 / frames,
        );
        let g = crate::shadow::gaps_stats().map(|v| v as f64);
        tracing::debug!(
            "  refreshes around ranges shaders of flights in the air may be writing, per frame: {:.0}, in {:.0} gaps",
            g[0] / frames,
            g[1] / frames,
        );
        let d = crate::shadow::snap_stats().map(|v| v as f64);
        tracing::debug!(
            "  shader-written ranges declared per frame: {:.0} declarations (their time: the phase \
             \"submission: shader-written ranges declared\"; {:.1} ms waiting for the copy's declared ranges' lock, {:.1} for the flights' counts', {:.1} for the snapshot's), each finding {:.1} \
             declared ranges and {:.1} flights' counted ranges in its copy on average; {:.0} found the snapshot's memory \
             without its lock, {:.1} snapshot buffers made ({:.1} ms); {:.1} MB noted for snapshots, taken in {:.1} \
             takings of {:.1} ms",
            d[0] / frames,
            d[2] / 1e3 / frames,
            d[3] / 1e3 / frames,
            d[4] / 1e3 / frames,
            d[1] / d[0].max(1.0),
            d[11] / d[0].max(1.0),
            d[12] / frames,
            d[6] / frames,
            d[7] / 1e3 / frames,
            d[10] / 1e6 / frames,
            d[8] / frames,
            d[9] / 1e3 / frames,
        );
        let k: Vec<[f64; 2]> = crate::safecopy::NOT_IN_PLACE
            .iter()
            .map(|r| {
                [
                    r[0].swap(0, Ordering::Relaxed) as f64 / frames,
                    r[1].swap(0, Ordering::Relaxed) as f64 / 1e6 / frames,
                ]
            })
            .collect();
        tracing::debug!(
            "reads of title memory through the kernel per frame, by why not in place: into title memory {:.0} \
             ({:.1} MB), the runtime changing the mapping {:.0} ({:.1} MB), the guards' lock held {:.0} ({:.1} MB), view \
             memory not read-only by us now (open for writing, absent, an alias) {:.0} ({:.1} MB), memory the guards \
             do not keep (write-watched heaps, windows) {:.0} ({:.1} MB)",
            k[0][0],
            k[0][1],
            k[2][0],
            k[2][1],
            k[3][0],
            k[3][1],
            k[4][0],
            k[4][1],
            k[5][0],
            k[5][1],
        );
        let c: Vec<u64> = CARD_ORDER
            .iter()
            .map(|r| r.swap(0, Ordering::Relaxed))
            .collect();
        tracing::debug!(
            "  done on the card in queue order instead of settling, per frame: title buffer copies whose bytes \
             flights write (on: {}) {:.1} ({:.3} MB; with {:.1} card copies of their bytes into other \
             copies over the destination that the submission refreshes after the copy), {:.1} left to the settle; \
             refreshes over bytes another copy's shaders write (on: {}) {:.1} followed by card \
             copies ({:.3} MB; {:.1} of them of copies not in the card's memory: windows), {:.1} left to the settle \
             (the first ones of each kind are said once, with why); {:.1} steps taken off the plan after the asking \
             (the title wrote their source under the flights' writes: copies, refreshes and fills), \
             and the waits that made {:.1} ms",
            u8::from(copy_late()),
            c[0] as f64 / frames,
            c[1] as f64 / 1e6 / frames,
            c[8] as f64 / frames,
            c[2] as f64 / frames,
            u8::from(refresh_late()),
            c[3] as f64 / frames,
            c[4] as f64 / 1e6 / frames,
            c[9] as f64 / frames,
            c[5] as f64 / frames,
            c[6] as f64 / frames,
            c[7] as f64 / 1e3 / frames,
        );
        let r: Vec<f64> = RECHECK
            .iter()
            .map(|r| r.swap(0, Ordering::Relaxed) as f64 / frames)
            .collect();
        tracing::debug!(
            "  steps taken off the plan after the asking, per frame, by why their source counted as written under \
             the flights' writes (not write-watched / the asking did not cover it / a 64 KiB page of it written \
             since the copy took it): title buffer copies {:.1} / {:.1} / {:.1}, refreshes (by piece) {:.1} / {:.1} / \
             {:.1}, fills {:.1} / {:.1} / {:.1}",
            r[0],
            r[1],
            r[2],
            r[3],
            r[4],
            r[5],
            r[6],
            r[7],
            r[8],
        );
        let f: Vec<u64> = READ_FIRST
            .iter()
            .map(|r| r.swap(0, Ordering::Relaxed))
            .collect();
        tracing::debug!(
            "  the first blocked step of those settles, per frame: a fill of upload memory only one host copy's \
             shaders may write {:.1} (a copy on the card behind the flights could take it without the settle), \
             another fill {:.1}, a title buffer copy {:.1}, a read of ours {:.1}, a refresh of a copy over bytes \
             another copy's shaders write {:.1}, a step that may write title memory {:.1}; it read {:.3} MB on \
             average, and met {:.1} MB of declared shader writes",
            f[0] as f64 / frames,
            f[1] as f64 / frames,
            f[2] as f64 / frames,
            f[3] as f64 / frames,
            f[4] as f64 / frames,
            f[5] as f64 / frames,
            f[6] as f64 / 1e6 / n,
            f[7] as f64 / 1e6 / n,
        );
    }
    {
        let r: Vec<f64> = RELAY_STATS
            .iter()
            .map(|r| r.swap(0, Ordering::Relaxed) as f64 / frames)
            .collect();
        tracing::debug!(
            "the relay per frame: {:.1} flights landed in {:.1} landings by the thread that copies back, \
             beside the submitting thread; that thread waited {:.1} ms for the card with nothing to land and {:.1} ms for \
             fetches of card copies' pieces, and was {:.1} ms landing in all (the frame line's \"copying back\" is its time; \
             \"settles\" above are waits of other threads for it)",
            r[1],
            r[0],
            r[2] / 1000.0,
            r[3] / 1000.0,
            r[4] / 1000.0,
        );
        if inflight_fetch() {
            let i: Vec<f64> = INFLIGHT_STATS
                .iter()
                .map(|i| i.swap(0, Ordering::Relaxed) as f64 / frames)
                .collect();
            tracing::debug!(
                "card copies' pieces fetched inside their flights per frame: {:.1} pieces \
                 ({:.2} MB) merged with no fetch of their own; {:.1} landings fetched after their flight (the wait above), {:.1} of \
                 them because a flight's pieces overflowed the slots",
                i[0],
                i[1] / (1 << 20) as f64,
                i[3],
                i[2],
            );
        }
    }
    {
        let [pages, runs, bytes] = crate::shadow::merged_stats().map(|n| n as f64 / frames);
        tracing::debug!(
            "title bytes put in under flights' shader writes per frame: {pages:.0} pages looked at, \
             {runs:.0} changed runs, {:.2} MB",
            bytes / (1 << 20) as f64
        );
    }
}

/// The ranges the shaders of `runs` may write, per host copy, as declared.
/// One list's lock at a time: a submission may name a list twice.
fn declared_writes(runs: &[&HostList]) -> Vec<Declared> {
    let mut back: Vec<Declared> = Vec::new();
    let mut add = |shadow: &std::sync::Arc<crate::shadow::Shadow>, address: usize, len: usize| {
        let range = (address, address + len);
        match back
            .iter_mut()
            .find(|(s, _)| std::sync::Arc::ptr_eq(s, shadow))
        {
            Some((_, ranges)) => {
                if !ranges.contains(&range) {
                    ranges.push(range);
                }
            }
            None => back.push((shadow.clone(), vec![range])),
        }
    };
    for list in runs {
        for step in &list.deferred().copies {
            if let Step::GpuWrite(shadow, address, len) = step {
                add(shadow, *address, *len);
            }
        }
        // What the list's card copies write ([`copy_late`]).
        for (shadow, address, len) in list
            .card_declared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            add(shadow, *address, *len);
        }
    }
    back
}

/// After `list` has run: the texels its read-backs copied into host
/// buffers of ours go to the title's memory (`HostList::defer_read_back`).
///
/// A submission that is waited for did this itself. One sent ahead
/// ([`late`]) did not, at any stage: the flights' lists were settled
/// without it, so the title read a buffer nobody wrote, as before read-backs
/// were made (the exposure metering's two small float targets, every frame).
fn read_backs(list: &HostList) {
    // Diagnostics: the constants the list read in the heap view, against
    // what they held at its submission.
    #[cfg(feature = "diagnostics")]
    list.deferred().heap_constants.compare();
    let texture_backs = std::mem::take(&mut list.deferred().texture_backs);
    if !texture_backs.is_empty() {
        crate::copyback::ran(texture_backs);
    }
    let readback_backs = std::mem::take(&mut list.deferred().readback_backs);
    if !readback_backs.is_empty() {
        crate::copyback::readbacks::land(readback_backs);
    }
    for (buffer, at, [row, rows, pitch]) in &list.deferred().backs {
        let mut data = std::ptr::null_mut();
        // SAFETY: a read-back buffer of ours, written by the list that has
        // run; the title's destination holds every row (checked when the
        // copy was recorded).
        unsafe {
            if buffer.Map(0, None, Some(&mut data)).is_ok() && !data.is_null() {
                let from = data.cast::<u8>().cast_const();
                for line in 0..*rows {
                    std::ptr::copy_nonoverlapping(
                        from.add(line * row.next_multiple_of(256)),
                        (*at as *mut u8).add(line * pitch),
                        *row,
                    );
                }
                buffer.Unmap(0, None);
            }
        }
    }
}

/// After the card ran what declared `back`: what shaders wrote there goes
/// into title memory, and the ranges are done with.
fn hand_back(back: &[Declared]) {
    let _zone = jaxe_tracy::zone!("hand back what shaders wrote");
    // Every range first (the pieces that differ, found on several threads),
    // then the merges, in order. Each byte compared once: the world
    // declares dozens of views of its 174 MB heap that overlap almost
    // entirely, and comparing every one whole was gigabytes a frame
    // (0.3-0.5 s) for the few MB shaders wrote. Only ranges that overlap or
    // touch are joined: what lies between two was not given to shaders
    // (the snapshot does not hold it).
    let mut work: Vec<(std::sync::Arc<crate::shadow::Shadow>, usize, usize)> = Vec::new();
    for (shadow, declared) in back {
        if shadow.carded() {
            // Done before (`Host::card_back`).
            continue;
        }
        let mut sorted = declared.clone();
        sorted.sort_unstable();
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for (from, to) in sorted {
            match spans.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => spans.push((from, to)),
            }
        }
        work.extend(
            spans
                .into_iter()
                .map(|(from, to)| (shadow.clone(), from, to)),
        );
    }
    #[cfg(feature = "diagnostics")]
    let scanning = std::time::Instant::now();
    let found = crate::shadow::find_all(&work);
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(
        crate::copystat::C::BackScanUs,
        scanning.elapsed().as_micros() as u64,
    );
    for ((shadow, from, to), found) in work.iter().zip(found) {
        let written = shadow.copy_back_with(*from, to - from, found);
        COPY_BACK[1].fetch_add(written as u64, Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        crate::copystat::compared(*from, to - from, written);
    }
    for (shadow, declared) in back {
        shadow.copy_back_done(declared);
    }
}

impl Host {
    /// Whether the host runs mesh shaders at shader model 6.6 (translated
    /// mesh shaders need both); logged once.
    pub(crate) fn mesh_shaders(&self) -> bool {
        static MESH: OnceLock<bool> = OnceLock::new();
        *MESH.get_or_init(|| {
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
            let mut model = D3D12_FEATURE_DATA_SHADER_MODEL {
                HighestShaderModel: D3D_SHADER_MODEL_6_6,
            };
            // SAFETY: each query writes its own structure of the given size.
            let ok = unsafe {
                self.device
                    .CheckFeatureSupport(
                        D3D12_FEATURE_D3D12_OPTIONS7,
                        (&raw mut options).cast(),
                        size_of_val(&options) as u32,
                    )
                    .is_ok()
                    && self
                        .device
                        .CheckFeatureSupport(
                            D3D12_FEATURE_SHADER_MODEL,
                            (&raw mut model).cast(),
                            size_of_val(&model) as u32,
                        )
                        .is_ok()
            };
            let mesh = ok
                && options.MeshShaderTier != D3D12_MESH_SHADER_TIER_NOT_SUPPORTED
                && model.HighestShaderModel.0 >= D3D_SHADER_MODEL_6_6.0;
            tracing::info!(
                supported = mesh,
                sampler_feedback_tier = options.SamplerFeedbackTier.0,
                descriptor_feedback = crate::frame_work::feedback(),
                hardware_feedback_in_game = false,
                physical_mips = mip_tiles::enabled(),
                "host device: mesh shaders"
            );
            mesh
        })
    }

    /// The host device as `ID3D12Device10` if it reports relaxed format
    /// casting (`D3D12_OPTIONS12.RelaxedFormatCastingSupported`): what makes
    /// a texture castable to formats outside its family
    /// (`crate::formatviews`); with the answer and whether the device has
    /// that interface. Asked once.
    pub(crate) fn format_casting(&self) -> (Option<&'static ID3D12Device10>, bool, bool) {
        static CASTING: OnceLock<(Option<ID3D12Device10>, bool, bool)> = OnceLock::new();
        let (device, relaxed, device10) = CASTING.get_or_init(|| {
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
            // SAFETY: writes `options` of the given size.
            let ok = unsafe {
                self.device
                    .CheckFeatureSupport(
                        D3D12_FEATURE_D3D12_OPTIONS12,
                        (&raw mut options).cast(),
                        size_of_val(&options) as u32,
                    )
                    .is_ok()
            };
            let relaxed = ok && options.RelaxedFormatCastingSupported.as_bool();
            let device = self.device.cast::<ID3D12Device10>().ok();
            let device10 = device.is_some();
            (device.filter(|_| relaxed), relaxed, device10)
        });
        (device.as_ref(), *relaxed, *device10)
    }

    /// The host device as `ID3D12Device10`, whose creation calls take a
    /// texture's first layout (`crate::resource` `host_texture`).
    pub(crate) fn device10(&self) -> Option<&'static ID3D12Device10> {
        static DEVICE: OnceLock<Option<ID3D12Device10>> = OnceLock::new();
        DEVICE.get_or_init(|| self.device.cast().ok()).as_ref()
    }

    /// Whether the host GPU supports the depth bounds test; logged once.
    pub(crate) fn depth_bounds(&self) -> bool {
        static BOUNDS: OnceLock<bool> = OnceLock::new();
        *BOUNDS.get_or_init(|| {
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS2::default();
            // SAFETY: writes `options` of the given size.
            let ok = unsafe {
                self.device
                    .CheckFeatureSupport(
                        D3D12_FEATURE_D3D12_OPTIONS2,
                        (&raw mut options).cast(),
                        size_of_val(&options) as u32,
                    )
                    .is_ok()
            };
            let supported = ok && options.DepthBoundsTestSupported.as_bool();
            tracing::info!(supported, "host device: depth bounds test");
            supported
        })
    }

    /// A new list, open for recording on one of this thread's allocators.
    #[track_caller]
    pub(crate) fn new_list(&self) -> windows::core::Result<HostList> {
        self.counted_list(true, crate::allocators::DIRECT)
    }

    /// [`Host::new_list`] of allocator kind `kind`.
    #[track_caller]
    pub(crate) fn new_list_for(&self, kind: usize) -> windows::core::Result<HostList> {
        self.counted_list(true, kind)
    }

    /// [`Host::new_closed_list`] of allocator kind `kind`.
    #[track_caller]
    pub(crate) fn new_closed_list_for(&self, kind: usize) -> windows::core::Result<HostList> {
        self.counted_list(false, kind)
    }

    /// A new list, closed and on no allocator, as one given back is
    /// ([`HostList::release`]): [`HostList::reset`] opens it.
    #[allow(dead_code)]
    #[track_caller]
    pub(crate) fn new_closed_list(&self) -> windows::core::Result<HostList> {
        self.counted_list(false, crate::allocators::DIRECT)
    }

    #[track_caller]
    fn counted_list(&self, open: bool, kind: usize) -> windows::core::Result<HostList> {
        crate::made::at("host list", 0);
        #[cfg(feature = "diagnostics")]
        let started = std::time::Instant::now();
        #[cfg(feature = "diagnostics")]
        let before = private_bytes();
        let list = self.make_list(open, kind);
        LISTS[0].fetch_add(1, Ordering::Relaxed);
        // (May shrink while a list is made, on another thread's account:
        // added as it is, the sum is what counts.)
        #[cfg(feature = "diagnostics")]
        LISTS[2].fetch_add(private_bytes().wrapping_sub(before), Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        {
            use crate::copystat::{C, add};
            add(C::HostLists, 1);
            add(C::HostListNs, started.elapsed().as_nanos() as u64);
        }
        list
    }

    /// An allocator and a closed list of their own, for the card copies'
    /// lists ([`CardWork`], [`RelayFetch`]): sent and waited for on threads
    /// of their own, they keep their allocators.
    #[track_caller]
    fn own_pair(&self) -> Option<Prelude> {
        crate::made::at("allocator and list", 0);
        // SAFETY: plain object creation.
        let made: windows::core::Result<Prelude> = unsafe {
            (|| {
                let allocator: ID3D12CommandAllocator = self
                    .device
                    .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(
                    0,
                    D3D12_COMMAND_LIST_TYPE_DIRECT,
                    &allocator,
                    None,
                )?;
                list.Close()?;
                Ok((allocator, list))
            })()
        };
        match made {
            Ok(pair) => Some(pair),
            Err(e) => {
                tracing::warn!(error = %e, "copies in the card's memory: no allocator and list");
                None
            }
        }
    }

    /// A closed list of `kind` (`crate::allocators`) on no allocator, for a
    /// list of ours opened on the allocators of the thread that records it
    /// (preludes, lists behind, the sends ahead of a submission).
    #[track_caller]
    fn closed_list(&self, kind: usize) -> Option<ID3D12GraphicsCommandList> {
        crate::made::at(
            if kind == crate::allocators::COPY {
                "copy list"
            } else {
                "list"
            },
            0,
        );
        match crate::allocators::closed_list(kind, &self.device) {
            Ok(list) => Some(list),
            Err(e) => {
                tracing::warn!(error = %e, "host lists: no list of our own");
                None
            }
        }
    }

    /// [`Host::closed_list`] for a host list's prelude or list behind,
    /// counted as a prelude ([`LISTS`]).
    #[track_caller]
    fn prelude_list(&self, kind: usize) -> Option<ID3D12GraphicsCommandList> {
        LISTS[1].fetch_add(1, Ordering::Relaxed);
        self.closed_list(kind)
    }

    /// A host list, open on one of this thread's allocators or closed on
    /// none.
    fn make_list(&self, open: bool, kind: usize) -> windows::core::Result<HostList> {
        let _zone = jaxe_tracy::zone!("host list made");
        let (lease, list) = if open {
            let (lease, list) = crate::allocators::create(kind, &self.device)?;
            (Some(lease), list)
        } else {
            (None, crate::allocators::closed_list(kind, &self.device)?)
        };
        {
            let prelude = OnceLock::new();
            #[cfg(feature = "diagnostics")]
            crate::passes::watch(&list);
            let list7 = list.cast::<ID3D12GraphicsCommandList7>()?;
            let list9 = self
                .dynamic_depth_bias
                .then(|| list.cast::<ID3D12GraphicsCommandList9>().ok())
                .flatten();
            Ok(HostList {
                legacy_buffers: Mutex::default(),
                stages: Default::default(),
                cable_batch: Default::default(),
                local_shadow: Default::default(),
                list,
                kind,
                list7,
                list9,
                deferred: Mutex::default(),
                held_lately: Default::default(),
                scratch: Mutex::default(),
                named: Mutex::default(),
                entries: Mutex::default(),
                away: Mutex::default(),
                twins: Mutex::default(),
                pass_state: std::sync::atomic::AtomicBool::new(false),
                uses_changed: std::sync::atomic::AtomicU64::new(0),
                texture_writes: std::sync::atomic::AtomicU64::new(0),
                prelude,
                behind: OnceLock::new(),
                leases: Mutex::new([lease, None, None]),
                pipelines: Mutex::default(),
                budget: OnceLock::new(),
                card_budget: OnceLock::new(),
                indirect_args: Mutex::default(),
                card_constants: Mutex::default(),
                card_reads: Mutex::default(),
                repeat: std::sync::atomic::AtomicU8::new(0),
                hudless: std::sync::atomic::AtomicU64::new(0),
                card_fills: Mutex::default(),
                card_declared: Mutex::default(),
                card_closed: Mutex::default(),
                id: std::sync::atomic::AtomicU64::new(fresh_id()),
                refresh_epoch: std::sync::atomic::AtomicU64::new(0),
                _alive: Counted::new(),
                queries: crate::query::OnList::default(),
                zones: crate::cardzones::OnList::default(),
                notes: Mutex::default(),
                dirty: std::sync::atomic::AtomicU16::new(0),
                gpu_work: std::sync::atomic::AtomicU8::new(GPU_EMPTY),
                barrier_batches: Mutex::default(),
                pending_close: std::sync::atomic::AtomicBool::new(false),
                #[cfg(feature = "diagnostics")]
                stamps: OnceLock::new(),
                #[cfg(feature = "diagnostics")]
                barrier_marks: Mutex::default(),
            })
        }
    }

    /// Whether the held-time threads (`card_clock_held`) and wait tracking
    /// are needed (`tracing::Level::DEBUG` or `JAXE_CARD_CLOCK=1`).
    fn card_clock_held_enabled() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| {
            tracing::enabled!(tracing::Level::DEBUG)
                || std::env::var_os("JAXE_CARD_CLOCK").is_some_and(|v| v == "1")
        })
    }

    /// The card's clock ([`CARD_CLOCK_US`]), made at the first send when the
    /// perf overlay or debug logging needs it.
    fn card_clock(&self) -> Option<&'static CardClock> {
        if !crate::overlay::shown() && !Self::card_clock_held_enabled() {
            return None;
        }
        static WATCH: std::sync::Once = std::sync::Once::new();
        let clock = CARD_CLOCK
            .get_or_init(|| {
                // SAFETY: plain fences on our device.
                let fence = || {
                    unsafe {
                        self.device
                            .CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE)
                    }
                    .ok()
                };
                let now = std::time::Instant::now();
                Some(CardClock {
                    fences: [fence()?, fence()?],
                    host: self.fences.clone(),
                    state: Mutex::new(ClockState {
                        sent: [0; 2],
                        idle: [Some(now); 2],
                        none: None,
                        waits: Default::default(),
                        held: [None; 2],
                        both: None,
                    }),
                    sent: [std::sync::Condvar::new(), std::sync::Condvar::new()],
                    waits: [std::sync::Condvar::new(), std::sync::Condvar::new()],
                })
            })
            .as_ref()?;
        WATCH.call_once(|| {
            for queue in [crate::queues::GRAPHICS, crate::queues::COMPUTE] {
                let name = format!("jaxe-card-clock-{}", crate::queues::name(queue));
                if let Err(e) = std::thread::Builder::new().name(name).spawn(move || card_clock_watch(clock, queue)) {
                    tracing::warn!(error = %e, "card's clock: no thread; its idle times stay 0");
                }
                if Self::card_clock_held_enabled() {
                    let name = format!("jaxe-card-clock-{}-held", crate::queues::name(queue));
                    if let Err(e) = std::thread::Builder::new().name(name).spawn(move || card_clock_held(clock, queue)) {
                        tracing::warn!(error = %e, "card's clock: no thread; its held times stay 0");
                    }
                }
            }
        });
        Some(clock)
    }

    /// A list for the sends ahead of a submission ([`Host::small_send`]
    /// and the others), open on one of this thread's allocators: one whose
    /// submission has finished, or a new one. [`keep_small`] keeps it once
    /// it is closed and sent.
    fn small_list(&self) -> Option<Small> {
        self.small_list_of(crate::allocators::DIRECT)
    }

    /// [`Host::small_list`] of allocator kind `kind`.
    fn small_list_of(&self, kind: usize) -> Option<Small> {
        let finished = FINISHED.load(Ordering::Acquire);
        let kept = {
            let mut pool = small_pool(kind).lock().unwrap_or_else(|e| e.into_inner());
            // Those whose submission has finished give their allocators back.
            for (_, lease, ..) in pool.iter_mut().filter(|(n, ..)| *n <= finished) {
                *lease = None;
            }
            pool.iter()
                .position(|(n, ..)| *n <= finished)
                .map(|i| pool.swap_remove(i).2)
        };
        let list = match kept {
            Some(list) => list,
            None => self.closed_list(kind)?,
        };
        match crate::submitzones::host(|| crate::allocators::open(kind, &list)) {
            Ok(lease) => Some((lease, list)),
            Err(e) => {
                tracing::warn!(error = %e, "submissions: a list sent ahead of one did not open");
                None
            }
        }
    }

    /// A list of ours with the title's wait for earlier work as
    /// `crate::barriers::sync_wait` records it, for a title list submitted
    /// again with no reset since ([`Repeat`]): one of the small lists, kept
    /// until submission `number` has finished, so that no list is sent
    /// again while it may be on the card. `None` where no list could be
    /// had, the wait not be recorded or the list not be closed.
    fn sync_list(&self, number: u64, kind: usize) -> Option<ID3D12CommandList> {
        let (lease, list) = self.small_list_of(kind)?;
        crate::cardzones::layer(
            &list,
            false,
            "layer: title's waits for earlier work, recorded again",
        );
        let recorded = crate::barriers::sync_on(&list).is_ok();
        // (A list not sent is not closed for the card's times: they are
        // not read.)
        if recorded {
            crate::cardzones::layer_close(&list);
        }
        // SAFETY: an open list of ours; closed also where nothing was
        // recorded, as a list kept is.
        let closed = unsafe { list.Close() }.is_ok();
        let out = if recorded && closed {
            list.cast().ok()
        } else {
            None
        };
        keep_small_of(kind, number, (lease, list), Vec::new());
        out
    }

    /// Records contiguous folded maintenance (repeated syncs, card fills, and
    /// folded title barrier batches) onto the preceding open title list when
    /// one of the same `kind` is parked, or onto a single small list otherwise
    /// (`JAXE_FOLD_BARRIER_LISTS=1`; ported from victory-bogdy V2.4 `vb-engine`,
    /// GPL-3.0-or-later).
    fn flush_prelude(
        &self,
        kind: usize,
        number: u64,
        prelude: &mut Vec<PreludeWork<CardFill>>,
        tail: Option<&HostList>,
        lists: &mut Vec<Option<ID3D12CommandList>>,
    ) {
        if prelude.is_empty() {
            return;
        }
        if group_barrier_lists()
            && prelude.iter().any(|work| matches!(work, PreludeWork::TitleBarriers(_)))
        {
            GROUPED_OUTPUT.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(title) = tail
            && title.kind == kind
        {
            let name = if matches!(prelude.as_slice(), [PreludeWork::TitleBarriers(_)]) {
                "layer: title's barriers"
            } else {
                "layer: submission maintenance"
            };
            crate::cardzones::own(title, name);
            Self::record_prelude(&title.list, prelude, Some(&title.list7));
            return;
        }
        let Some((lease, list)) = self.small_list_of(kind) else {
            fail(format_args!("no host list for the submission prelude"));
        };
        let name = if matches!(prelude.as_slice(), [PreludeWork::TitleBarriers(_)]) {
            "layer: title's barriers"
        } else if matches!(prelude.as_slice(), [PreludeWork::Fills(_)]) {
            "layer: preludes"
        } else if matches!(prelude.as_slice(), [PreludeWork::Sync]) {
            "layer: title's waits for earlier work, recorded again"
        } else {
            "layer: submission maintenance"
        };
        crate::cardzones::layer(&list, false, name);
        Self::record_prelude(&list, prelude, None);
        crate::cardzones::layer_close(&list);
        // SAFETY: this thread owns the open small list and its allocator lease.
        let closed = unsafe { list.Close() }.and_then(|()| list.cast());
        match closed {
            Ok(cmd) => lists.push(Some(cmd)),
            Err(e) => fail(format_args!("the submission prelude did not close ({e})")),
        }
        keep_small_of(kind, number, (lease, list), Vec::new());
    }

    fn record_prelude(
        list: &ID3D12GraphicsCommandList,
        prelude: &mut Vec<PreludeWork<CardFill>>,
        title: Option<&ID3D12GraphicsCommandList7>,
    ) {
        let standalone = (title.is_none()
            && prelude
                .iter()
                .any(|work| !matches!(work, PreludeWork::Fills(_))))
        .then(|| {
            list.cast()
                .unwrap_or_else(|e| fail(format_args!("no host barrier interface ({e})")))
        });
        let list7 = title.or(standalone.as_ref());
        for work in prelude.drain(..) {
            match work {
                PreludeWork::Sync => {
                    crate::barriers::sync_on_list7(
                        list7.expect("barrier interface for a repeated wait"),
                    );
                }
                PreludeWork::TitleBarriers(batches) => {
                    let list7 = list7.expect("barrier interface for title barriers");
                    for batch in batches {
                        batch.record(list7);
                    }
                }
                PreludeWork::Fills(fills) => {
                    FILL_LATE[5].fetch_add(1, Ordering::Relaxed);
                    let mut chunks: FastSet<usize> = FastSet::default();
                    let mut read = Vec::new();
                    // SAFETY: the title lists keep the source and scratch
                    // buffers alive through the submission.
                    unsafe {
                        let read_state = if list.GetType() == D3D12_COMMAND_LIST_TYPE_COMPUTE {
                            D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER
                                | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
                                | D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT
                                | D3D12_RESOURCE_STATE_COPY_SOURCE
                        } else {
                            D3D12_RESOURCE_STATE_GENERIC_READ
                        };
                        list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                            ..Default::default()
                        }]);
                        for (chunk, at, shadow, from, len) in fills {
                            list.CopyBufferRegion(&chunk, at, &shadow.buffer, from, len);
                            if chunks.insert(chunk.as_raw() as usize) {
                                read.push(transition(
                                    &chunk,
                                    D3D12_RESOURCE_STATE_COPY_DEST,
                                    read_state,
                                ));
                            }
                        }
                        if !read.is_empty() {
                            list.ResourceBarrier(&read);
                        }
                    }
                }
            }
        }
    }

    /// Executes closed layer lists now. Their allocator leases and resources
    /// are already held by the callers until this submission has finished.
    fn layer_ecl(&self, lists: &[Option<ID3D12CommandList>]) {
        if lists.is_empty() {
            return;
        }
        HOST_ECL_CALLS.fetch_add(1, Ordering::Relaxed);
        crate::submitzones::host(|| {
            // SAFETY: closed lists of our own on the graphics queue.
            unsafe { crate::paging::execute(&self.queues[crate::queues::GRAPHICS], lists) };
        });
        self.card_sent(crate::queues::GRAPHICS);
    }

    /// Sends a layer batch now, or appends it to this submission's coalesced
    /// prefix. Returns whether the batch was deferred. Queue waits made by
    /// `graphics_send` stay ahead of the eventual ECL, where they belong.
    fn layer_execute(&self, lists: &[Option<ID3D12CommandList>]) -> bool {
        self.queue_layer(lists, false)
    }

    fn queue_layer(&self, lists: &[Option<ID3D12CommandList>], upload: bool) -> bool {
        if lists.is_empty() {
            return false;
        }
        let deferred = LAYER_SENDS.with_borrow_mut(|sends| {
            if !sends.active {
                return false;
            }
            sends.only_uploads &= upload;
            sends.batches += 1;
            sends.lists.extend_from_slice(lists);
            true
        });
        if deferred {
            return true;
        }
        LAYER_ECL_STATS[LAYER_DIRECT].fetch_add(1, Ordering::Relaxed);
        self.layer_ecl(lists);
        false
    }

    /// Notes one ECL that replaced `batches` separate layer sends.
    fn note_layer_group(batches: u64) {
        LAYER_ECL_STATS[LAYER_GROUPS].fetch_add(1, Ordering::Relaxed);
        LAYER_ECL_STATS[LAYER_BATCHES].fetch_add(batches, Ordering::Relaxed);
        LAYER_ECL_STATS[LAYER_SAVED].fetch_add(batches.saturating_sub(1), Ordering::Relaxed);
    }

    /// Takes the lists accumulated for the current submission.
    fn take_layer_lists() -> (Vec<Option<ID3D12CommandList>>, u64, bool) {
        LAYER_SENDS.with_borrow_mut(|sends| {
            (
                std::mem::take(&mut sends.lists),
                std::mem::take(&mut sends.batches),
                std::mem::replace(&mut sends.only_uploads, true),
            )
        })
    }

    /// A tile-mapping queue operation cannot join an ECL. Flush the deferred
    /// lists first so mappings and unmappings keep their original queue order.
    fn flush_layer_lists(&self) {
        let (lists, batches, _) = Self::take_layer_lists();
        if lists.is_empty() {
            return;
        }
        Self::note_layer_group(batches);
        self.layer_ecl(&lists);
    }

    /// Ahead of submission `number`'s lists, and of the card's other copies
    /// ([`Host::card_before`]): the bytes of taken buffers of the
    /// write-combined heap and of buffer objects waiting to go up to their
    /// copies (`crate::shadow::owned_sends`, `crate::wcheap`,
    /// `crate::bufobj`).
    ///
    /// Buffer objects' and taken buffers' go to the copy queue
    /// ([`Host::copy_send`]), in the order they were taken, and order
    /// neither host queue: every host submission from this one on goes
    /// behind them ([`Host::behind_copies`]). Each was taken at the title's
    /// event for its bytes (a write lock's close, initial data, a use under
    /// an open lock), into a buffer of its own in the card's memory. On the
    /// console a CPU write there is seen by all GPU work that has not run, so
    /// the title itself keeps lists still to run from depending on those
    /// bytes as they were: a buffer object no shader writes (it leaves the
    /// class otherwise), and a taken ring member is written by the CPU again
    /// only once the lists of its last use are behind the title's latency
    /// limit, their async work joined to the graphics queue.
    /// Nothing the layer's own work in a list does reads or writes
    /// these copies (their shader writes are not declared, compared or
    /// copied back).
    ///
    /// A readback object's (`crate::copyback`) stays on the graphics queue
    /// behind every compute flight the card may still run: the layer copies
    /// it back behind its writers, and no rule of the title's read so far
    /// orders a CPU write into it against that.
    fn small_send(&self, number: u64) -> Vec<CopyUp> {
        let _zone = jaxe_tracy::zone!("small_send");
        let mut pending = Vec::new();
        let owned = if crate::shadow::owned_sends_waiting() {
            crate::shadow::owned_sends(number)
        } else {
            Vec::new()
        };
        if owned.is_empty() {
            return pending;
        }
        let (owned, up): (Vec<_>, Vec<_>) = owned
            .into_iter()
            .partition(|send| send.copy.readback().is_some());
        if !up.is_empty() {
            let copies: Vec<CopyUp> = up
                .iter()
                .map(|send| CopyUp {
                    class: if send.copy.uploaded() {
                        CopyClass::Object
                    } else {
                        CopyClass::Taken
                    },
                    to: send.copy.buffer.clone(),
                    from: send.upload.clone(),
                    offset: send.offset,
                    at: 0,
                    len: send.len,
                })
                .collect();
            // Readback work must retain its position between these sends.
            if owned.is_empty() && crate::heapfeed::queued() && self.stage_together() {
                pending = copies;
            } else {
                self.copy_send(number, &copies);
            }
            // Until this submission has finished (it is counted started),
            // whose queue runs behind the copies: the copies they go into,
            // and the upload buffers of their own (an arena's piece is kept
            // by its arena until then).
            for send in up {
                if send.own_buffer() {
                    retire(send.upload);
                }
                retire(send.copy);
            }
        }
        if owned.is_empty() {
            return pending;
        }
        self.graphics_send(crate::queues::SEND_READBACK, |t| {
            owned
                .iter()
                .any(|send| t.names(std::sync::Arc::as_ptr(&send.copy) as usize))
        });
        let Some((lease, list)) = self.small_list() else {
            fail(format_args!(
                "no host list to send readback objects' bytes up"
            ));
        };
        crate::cardzones::layer(&list, true, "layer: readback objects' bytes up");
        // SAFETY: the list's last submission finished; live buffers (held
        // with the list until this one has).
        let sent = unsafe {
            (|| -> windows::core::Result<()> {
                // What shaders of submissions before wrote, first.
                list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    ..Default::default()
                }]);
                // In the order they were made: a later one holds later bytes.
                for send in &owned {
                    list.CopyBufferRegion(
                        &send.copy.buffer,
                        0,
                        &send.upload,
                        send.offset,
                        send.len,
                    );
                }
                if folding_uploads() {
                    finish_uploads(&list, owned.iter().map(|send| &send.copy.buffer));
                }
                crate::cardzones::layer_close(&list);
                crate::submitzones::host(|| -> windows::core::Result<()> {
                    list.Close()?;
                    self.queue_layer(&[Some(list.cast()?)], true);
                    Ok(())
                })?;
                Ok(())
            })()
        };
        if let Err(e) = sent {
            fail(format_args!(
                "readback objects' bytes could not be sent up ({e})"
            ));
        }
        let mut held: Vec<std::sync::Arc<crate::shadow::Shadow>> = Vec::new();
        for send in owned {
            // Until this submission has finished (it is counted started);
            // an arena's piece is kept by its arena until then.
            if send.own_buffer() {
                retire(send.upload);
            }
            held.push(send.copy);
        }
        keep_small(number, (lease, list), held);
        pending
    }

    /// A list of the copy queue's for [`Host::copy_send`], open on one of
    /// this thread's copy allocators: one whose submission has finished, or
    /// a new one. [`keep_copy`] keeps it once it is closed and sent.
    fn copy_list(&self) -> Option<Small> {
        let kept_ready = {
            READY_COPY_LISTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pop()
        };
        let kept = match kept_ready {
            Some(list) => Some(list),
            None => {
                let finished = FINISHED.load(Ordering::Acquire);
                let mut leases = [const { None }; 8];
                let mut n_leases = 0usize;
                let mut extra = Vec::new();
                let got = {
                    let mut pool = COPY_LISTS.lock().unwrap_or_else(|e| e.into_inner());
                    let mut first = None;
                    while pool.front().is_some_and(|(n, ..)| *n <= finished) {
                        if let Some((_, lease, list)) = pool.pop_front() {
                            if n_leases < leases.len() {
                                leases[n_leases] = lease;
                                n_leases += 1;
                            } else {
                                drop(lease);
                            }
                            if first.is_none() {
                                first = Some(list);
                            } else {
                                extra.push(list);
                            }
                        }
                        if n_leases == leases.len() && first.is_some() {
                            break;
                        }
                    }
                    first
                };
                drop(leases);
                if !extra.is_empty() {
                    READY_COPY_LISTS
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .extend(extra);
                }
                got
            }
        };
        let list = match kept {
            Some(list) => list,
            None => self.closed_list(self.upload_kind())?,
        };
        match crate::submitzones::host(|| crate::allocators::open(self.upload_kind(), &list)) {
            Ok(lease) => Some((lease, list)),
            Err(e) => {
                tracing::warn!(error = %e, "copy queue: no list");
                None
            }
        }
    }

    /// Takes up to `want` closed copy lists whose submissions have finished
    /// from [`READY_COPY_LISTS`] and [`COPY_LISTS`], dropping finished leases outside locks.
    fn take_copy_lists(&self, want: usize, out: &mut Vec<ID3D12GraphicsCommandList>) {
        thread_local! {
            static FINISHED_LEASES: std::cell::RefCell<Vec<crate::allocators::Lease>> =
                const { std::cell::RefCell::new(Vec::new()) };
            static EXTRA_READY: std::cell::RefCell<Vec<ID3D12GraphicsCommandList>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        {
            let mut ready = READY_COPY_LISTS.lock().unwrap_or_else(|e| e.into_inner());
            let take = want.min(ready.len());
            if take > 0 {
                let start = ready.len() - take;
                out.extend(ready.drain(start..));
            }
        }
        let finished = FINISHED.load(Ordering::Acquire);
        FINISHED_LEASES.with_borrow_mut(|leases| {
            EXTRA_READY.with_borrow_mut(|extra| {
                leases.clear();
                extra.clear();
                {
                    let mut pool = COPY_LISTS.lock().unwrap_or_else(|e| e.into_inner());
                    while pool.front().is_some_and(|(n, ..)| *n <= finished) {
                        if let Some((_, lease, list)) = pool.pop_front() {
                            if let Some(l) = lease {
                                leases.push(l);
                            }
                            if out.len() < want {
                                out.push(list);
                            } else {
                                extra.push(list);
                            }
                        }
                    }
                }
                if !extra.is_empty() {
                    READY_COPY_LISTS
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .extend(extra.drain(..));
                }
                leases.clear();
            });
        });
    }

    /// `JAXE_COPY_ON_GRAPHICS=1`: host buffer/piece uploads go on `queues[GRAPHICS]`
    /// rather than the separate SDMA `copy_queue`, eliminating the cross-queue
    /// WDDM fence waits (`behind_copies`). Ported from a community build.
    fn copy_send_on_graphics<'a, T: 'a>(
        &self,
        number: u64,
        count: usize,
        same_dest: bool,
        get: impl Fn(usize) -> (CopyClass, &'a T, &'a ID3D12Resource, u64, u64, u64),
        to_res: impl Fn(&'a T) -> &'a ID3D12Resource,
    ) {
        let _zone = jaxe_tracy::zone!("copy_send_on_graphics");
        // Order the graphics queue behind any in-flight compute work that may
        // touch the destinations; copies then run in graphics-queue order.
        self.graphics_send(crate::queues::SEND_READBACK, |_| false);
        let do_merge = host_batch();
        let do_ecl_batch = copy_ecl_batch();
        let folding = do_ecl_batch && folding_uploads();
        thread_local! {
            static PLACES_SCRATCH: std::cell::RefCell<Vec<(usize, u64, u64)>> =
                const { std::cell::RefCell::new(Vec::new()) };
            static RUNS_SCRATCH: std::cell::RefCell<CopyRunsScratch> =
                std::cell::RefCell::new(CopyRunsScratch {
                    coords_u64: Vec::new(),
                    coords_pair: Vec::new(),
                    ranges: Vec::new(),
                    dsu_next: Vec::new(),
                    seg_tree: Vec::new(),
                    kept: Vec::new(),
                    runs_data: Vec::new(),
                    run_bounds: Vec::new(),
                });
            static ECL_SCRATCH: std::cell::RefCell<Vec<Option<ID3D12CommandList>>> =
                const { std::cell::RefCell::new(Vec::new()) };
            static CLOSED_SCRATCH: std::cell::RefCell<Vec<Small>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        PLACES_SCRATCH.with_borrow_mut(|places| {
            RUNS_SCRATCH.with_borrow_mut(|rs| {
                ECL_SCRATCH.with_borrow_mut(|exec_lists| {
                    CLOSED_SCRATCH.with_borrow_mut(|closed_lists| {
                        places.clear();
                        for i in 0..count {
                            let (_, to_ref, _, _, at, len) = get(i);
                            places.push((to_res(to_ref).as_raw() as usize, at, len));
                        }
                        copy_runs_into(places, same_dest, rs);
                        let num_runs = rs.run_bounds.len();
                        if num_runs == 0 {
                            return;
                        }
                        let mut class_counts = [(0u64, 0u64); COPY_CLASSES];
                        let mut total_bytes = 0u64;
                        exec_lists.clear();
                        closed_lists.clear();
                        for r in 0..num_runs {
                            let (start, end) = rs.run_bounds[r];
                            let Some((lease, list)) = self.small_list() else {
                                fail(format_args!("no host list for graphics-queue copies"));
                            };
                            crate::cardzones::layer(&list, true, "layer: copies on graphics");
                            let built = unsafe {
                                (|| -> windows::core::Result<ID3D12CommandList> {
                                    // Within a run, destinations are disjoint. Sort only
                                    // the retained indices, using the existing placement keys.
                                    let indices = &mut rs.runs_data[start..end];
                                    if do_merge {
                                        indices.sort_unstable_by_key(|&i| {
                                            let (buffer, at, _) = places[i];
                                            (buffer, at)
                                        });
                                    }
                                    // Credit each surviving write before adjacent commands
                                    // coalesce, even when they came from different classes.
                                    let mut pend: Option<(
                                        &'a T,
                                        &'a ID3D12Resource,
                                        usize,
                                        usize,
                                        u64,
                                        u64,
                                        u64,
                                    )> = None;
                                    for &idx in indices.iter() {
                                        let (class, to_ref, from, offset, at, len) = get(idx);
                                        class_counts[class as usize].0 += 1;
                                        class_counts[class as usize].1 += len;
                                        total_bytes += len;
                                        let to_raw = to_res(to_ref).as_raw() as usize;
                                        let from_raw = from.as_raw() as usize;
                                        if let Some((
                                            pt_ref,
                                            pf_ref,
                                            p_to,
                                            p_from,
                                            p_off,
                                            p_at,
                                            p_len,
                                        )) = pend
                                        {
                                            if p_to == to_raw
                                                && p_from == from_raw
                                                && p_at + p_len == at
                                                && p_off + p_len == offset
                                            {
                                                pend = Some((
                                                    pt_ref,
                                                    pf_ref,
                                                    p_to,
                                                    p_from,
                                                    p_off,
                                                    p_at,
                                                    p_len + len,
                                                ));
                                                continue;
                                            }
                                            list.CopyBufferRegion(
                                                to_res(pt_ref),
                                                p_at,
                                                pf_ref,
                                                p_off,
                                                p_len,
                                            );
                                        }
                                        pend = Some((
                                            to_ref, from, to_raw, from_raw, offset, at, len,
                                        ));
                                    }
                                    if let Some((pt_ref, pf_ref, _, _, p_off, p_at, p_len)) =
                                        pend
                                    {
                                        list.CopyBufferRegion(
                                            to_res(pt_ref),
                                            p_at,
                                            pf_ref,
                                            p_off,
                                            p_len,
                                        );
                                    }
                                    if folding {
                                        finish_uploads(
                                            &list,
                                            rs.runs_data[start..end]
                                                .iter()
                                                .map(|&i| to_res(get(i).1)),
                                        );
                                    }
                                    crate::cardzones::layer_close(&list);
                                    list.Close()?;
                                    list.cast()
                                })()
                            };
                            let cmd = match built {
                                Ok(cmd) => cmd,
                                Err(e) => fail(format_args!(
                                    "copies could not be sent on the graphics queue ({e})"
                                )),
                            };
                            if do_ecl_batch {
                                exec_lists.push(Some(cmd));
                                closed_lists.push((lease, list));
                            } else {
                                crate::submitzones::host(|| unsafe {
                                    crate::paging::execute(
                                        &self.queues[crate::queues::GRAPHICS],
                                        &[Some(cmd)],
                                    )
                                });
                                self.card_sent(crate::queues::GRAPHICS);
                                keep_small(number, (lease, list), Vec::new());
                            }
                        }
                        if do_ecl_batch && !exec_lists.is_empty() {
                            // Route through layer_execute so graphics-queue copies can
                            // coalesce into the submission's prefix ECL when active.
                            self.queue_layer(exec_lists, true);
                            for (lease, list) in closed_lists.drain(..) {
                                keep_small(number, (lease, list), Vec::new());
                            }
                            exec_lists.clear();
                        }
                        for (k, &(cnt, bytes)) in class_counts.iter().enumerate() {
                            if cnt != 0 {
                                COPY_COUNTS[2 * k].fetch_add(cnt, Ordering::Relaxed);
                                COPY_COUNTS[2 * k + 1].fetch_add(bytes, Ordering::Relaxed);
                            }
                        }
                        COPY_STATS[3].fetch_add(rs.runs_data.len() as u64, Ordering::Relaxed);
                        COPY_STATS[4].fetch_add(num_runs as u64, Ordering::Relaxed);
                        COPY_STATS[8].fetch_add(total_bytes, Ordering::Relaxed);
                        COPY_COUNTS[COPY_LIST_COUNT].fetch_add(num_runs as u64, Ordering::Relaxed);
                    });
                });
            });
        });
    }

    /// Whether uploads go on the graphics queue ([`copy_on_graphics`]): not once
    /// the title has sent work to its compute queue. A copy on the graphics
    /// queue waits there for every compute flight, and every compute list after
    /// it for the graphics work ahead of it: the two queues took turns.
    fn uploads_on_graphics(&self) -> bool {
        copy_on_graphics()
            && self.signalled[crate::queues::COMPUTE].load(Ordering::Relaxed) == 0
    }

    fn stage_together(&self) -> bool {
        crate::cardmem::radeon::options().staged_batch
            && !self.direct_uploads
            && !self.uploads_on_graphics()
    }

    fn upload_kind(&self) -> usize {
        if self.direct_uploads {
            crate::allocators::DIRECT
        } else {
            crate::allocators::COPY
        }
    }

    /// Called under the submission lock, before any lists of this batch.
    /// The graphics timeline already contains both previous graphics writes
    /// and tile mappings. Every prior compute submission ends in signal(),
    /// so one deduplicated wait covers its writes even after flight removal.
    /// Heap ranges are CPU-owned and have no prior GPU writers.
    fn order_uploads(&self, class: CopyClass, writes: impl Fn(&Touch) -> bool) {
        let gpu_written = !matches!(class, CopyClass::Heap);
        if self.direct_uploads {
            if gpu_written {
                let last = self.signalled[crate::queues::COMPUTE].load(Ordering::Acquire);
                if last != 0 {
                    self.order(crate::queues::GRAPHICS, last, crate::queues::WHY_SEND);
                }
            }
        } else if COPIES_ON_GRAPHICS.swap(false, Ordering::Relaxed)
            || (gpu_written && crate::queues::one())
        {
            // (Behind older copies of the same bytes the graphics queue has.)
            self.copies_behind_queues();
        } else if gpu_written {
            self.copies_behind_writers(writes);
        }
    }

    /// All uploads precede sends_signal() in submit(). On the direct path
    /// share that signal with textures and mappings. compute_lists() folds
    /// it into the strongest graphics dependency. Synchronous submissions
    /// instead finish on graphics before releasing the submission lock.
    fn uploaded(&self) {
        if self.direct_uploads {
            self.sends_made.store(true, Ordering::Relaxed);
        } else {
            COPIES_UNSIGNALLED.store(true, Ordering::Relaxed);
        }
    }

    /// The last ordered_heap entries are disjoint CPU-owned writes to
    /// one resource independent of every preceding destination.
    fn copy_send_raw<'a, T: 'a>(
        &self,
        number: u64,
        count: usize,
        same_dest: bool,
        ordered_heap: usize,
        get: impl Fn(usize) -> (CopyClass, &'a T, &'a ID3D12Resource, u64, u64, u64),
        to_res: impl Fn(&'a T) -> &'a ID3D12Resource,
    ) {
        if count == 0 {
            return;
        }
        COPY_STATS[0].fetch_add(1, Ordering::Relaxed);
        COPY_STATS[if count == 1 { 1 } else { 2 }].fetch_add(count as u64, Ordering::Relaxed);
        if !self.direct_uploads && self.uploads_on_graphics() {
            COPIES_ON_GRAPHICS.store(true, Ordering::Relaxed);
            self.copy_send_on_graphics(number, count, same_dest, get, to_res);
            return;
        }
        let ordinary = count - ordered_heap;
        self.order_uploads(get(0).0, |t| {
            !t.held_written.is_empty()
                && (0..ordinary)
                    .any(|i| t.held_written.contains(&(to_res(get(i).1).as_raw() as usize)))
        });
        if count == 1 {
            let t_rec = std::time::Instant::now();
            let (class, to_ref, from, offset, at, len) = get(0);
            let to = to_res(to_ref);
            let Some((lease, list)) = self.copy_list() else {
                fail(format_args!("no list for the copy queue"));
            };
            // SAFETY: the list's last submission finished; live buffers.
            let built = unsafe {
                (|| -> windows::core::Result<ID3D12CommandList> {
                    list.CopyBufferRegion(to, at, from, offset, len);
                    list.Close()?;
                    lease.closed();
                    list.cast()
                })()
            };
            let cmd = match built {
                Ok(cmd) => cmd,
                Err(e) => fail(format_args!(
                    "copies could not be sent on the copy queue ({e})"
                )),
            };
            let rec_us = t_rec.elapsed().as_micros() as u64;
            let t_exec = std::time::Instant::now();
            // SAFETY: closed list of our own on `self.copy_queue`.
            crate::submitzones::host(|| unsafe {
                crate::paging::execute(&self.copy_queue, &[Some(cmd)])
            });
            keep_copy(number, (lease, list));
            let exec_us = t_exec.elapsed().as_micros() as u64;
            COPY_STATS[3].fetch_add(1, Ordering::Relaxed);
            COPY_STATS[4].fetch_add(1, Ordering::Relaxed);
            COPY_STATS[6].fetch_add(rec_us, Ordering::Relaxed);
            COPY_STATS[7].fetch_add(exec_us, Ordering::Relaxed);
            COPY_STATS[8].fetch_add(len, Ordering::Relaxed);
            COPY_COUNTS[2 * class as usize].fetch_add(1, Ordering::Relaxed);
            COPY_COUNTS[2 * class as usize + 1].fetch_add(len, Ordering::Relaxed);
            COPY_COUNTS[COPY_LIST_COUNT].fetch_add(1, Ordering::Relaxed);
            self.uploaded();
            return;
        }
        thread_local! {
            static PLACES_SCRATCH: std::cell::RefCell<Vec<(usize, u64, u64)>> =
                const { std::cell::RefCell::new(Vec::new()) };
            static RUNS_SCRATCH: std::cell::RefCell<CopyRunsScratch> =
                std::cell::RefCell::new(CopyRunsScratch {
                    coords_u64: Vec::new(),
                    coords_pair: Vec::new(),
                    ranges: Vec::new(),
                    dsu_next: Vec::new(),
                    seg_tree: Vec::new(),
                    kept: Vec::new(),
                    runs_data: Vec::new(),
                    run_bounds: Vec::new(),
                });
            static REUSE_LISTS: std::cell::RefCell<Vec<ID3D12GraphicsCommandList>> =
                const { std::cell::RefCell::new(Vec::new()) };
            static EXEC_SCRATCH: std::cell::RefCell<Vec<Option<ID3D12CommandList>>> =
                const { std::cell::RefCell::new(Vec::new()) };
            static CLOSED_SCRATCH: std::cell::RefCell<Vec<Small>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        PLACES_SCRATCH.with_borrow_mut(|places| {
            RUNS_SCRATCH.with_borrow_mut(|rs| {
                let t_runs = std::time::Instant::now();
                places.clear();
                for i in 0..ordinary {
                    let (_, to_ref, _, _, at, len) = get(i);
                    places.push((to_res(to_ref).as_raw() as usize, at, len));
                }
                copy_runs_into(places, same_dest, rs);
                if ordered_heap != 0 {
                    // Append to the last list. Preserve all prefix splits
                    // and the removal of superseded writes in that prefix.
                    rs.runs_data.extend(ordinary..count);
                    if let Some((_, end)) = rs.run_bounds.last_mut() {
                        *end = rs.runs_data.len();
                    } else {
                        rs.run_bounds.push((0, ordered_heap));
                    }
                }
                let runs_us = t_runs.elapsed().as_micros() as u64;
                COPY_STATS[3].fetch_add(rs.runs_data.len() as u64, Ordering::Relaxed);
                COPY_STATS[5].fetch_add(runs_us, Ordering::Relaxed);
                REUSE_LISTS.with_borrow_mut(|reused| {
                    EXEC_SCRATCH.with_borrow_mut(|exec_lists| {
                        CLOSED_SCRATCH.with_borrow_mut(|closed_lists| {
                            let t_rec = std::time::Instant::now();
                            reused.clear();
                            exec_lists.clear();
                            closed_lists.clear();
                            let num_runs = rs.run_bounds.len();
                            self.take_copy_lists(num_runs, reused);
                            let mut class_counts = [(0u64, 0u64); COPY_CLASSES];
                            for r in 0..num_runs {
                                let (start, end) = rs.run_bounds[r];
                                let list = match reused.pop() {
                                    Some(l) => l,
                                    None => match self.closed_list(self.upload_kind()) {
                                        Some(l) => l,
                                        None => fail(format_args!("no list for the copy queue")),
                                    },
                                };
                                let lease = match crate::submitzones::host(|| {
                                    crate::allocators::open(self.upload_kind(), &list)
                                }) {
                                    Ok(lease) => lease,
                                    Err(e) => fail(format_args!("copy queue: no allocator ({e})")),
                                };
                                // SAFETY: the list's last submission finished; live buffers (caller keeps them).
                                let built = unsafe {
                                    (|| -> windows::core::Result<ID3D12CommandList> {
                                        let mut pend: Option<(
                                            &'a T,
                                            &'a ID3D12Resource,
                                            usize,
                                            usize,
                                            u64,
                                            u64,
                                            u64,
                                        )> = None;
                                        for &idx in &rs.runs_data[start..end] {
                                            let (class, to_ref, from, offset, at, len) = get(idx);
                                            class_counts[class as usize].0 += 1;
                                            class_counts[class as usize].1 += len;
                                            let to_raw = to_res(to_ref).as_raw() as usize;
                                            let from_raw = from.as_raw() as usize;
                                            if let Some((
                                                pt_ref,
                                                pf_ref,
                                                p_to,
                                                p_from,
                                                p_off,
                                                p_at,
                                                p_len,
                                            )) = pend
                                            {
                                                if p_to == to_raw
                                                    && p_from == from_raw
                                                    && p_at + p_len == at
                                                    && p_off + p_len == offset
                                                {
                                                    pend = Some((
                                                        pt_ref,
                                                        pf_ref,
                                                        p_to,
                                                        p_from,
                                                        p_off,
                                                        p_at,
                                                        p_len + len,
                                                    ));
                                                    continue;
                                                }
                                                list.CopyBufferRegion(
                                                    to_res(pt_ref),
                                                    p_at,
                                                    pf_ref,
                                                    p_off,
                                                    p_len,
                                                );
                                            }
                                            pend = Some((
                                                to_ref, from, to_raw, from_raw, offset, at, len,
                                            ));
                                        }
                                        if let Some((pt_ref, pf_ref, _, _, p_off, p_at, p_len)) =
                                            pend
                                        {
                                            list.CopyBufferRegion(
                                                to_res(pt_ref),
                                                p_at,
                                                pf_ref,
                                                p_off,
                                                p_len,
                                            );
                                        }
                                        list.Close()?;
                                        // Release recording lock right away so subsequent runs reuse the same allocator.
                                        lease.closed();
                                        list.cast()
                                    })()
                                };
                                let cmd = match built {
                                    Ok(cmd) => cmd,
                                    Err(e) => fail(format_args!(
                                        "copies could not be sent on the copy queue ({e})"
                                    )),
                                };
                                exec_lists.push(Some(cmd));
                                closed_lists.push((lease, list));
                            }
                            let rec_us = t_rec.elapsed().as_micros() as u64;
                            let t_exec = std::time::Instant::now();
                            if !exec_lists.is_empty() {
                                // SAFETY: closed lists of our own on `self.copy_queue`, submitted in run order.
                                crate::submitzones::host(|| unsafe {
                                    crate::paging::execute(&self.copy_queue, exec_lists)
                                });
                                exec_lists.clear();
                                {
                                    let mut pool =
                                        COPY_LISTS.lock().unwrap_or_else(|e| e.into_inner());
                                    for (lease, list) in closed_lists.drain(..) {
                                        pool.push_back((number, Some(lease), list));
                                    }
                                }
                                let mut total_bytes = 0u64;
                                for (k, &(cnt, bytes)) in class_counts.iter().enumerate() {
                                    if cnt != 0 {
                                        total_bytes += bytes;
                                        COPY_COUNTS[2 * k].fetch_add(cnt, Ordering::Relaxed);
                                        COPY_COUNTS[2 * k + 1].fetch_add(bytes, Ordering::Relaxed);
                                    }
                                }
                                COPY_STATS[4].fetch_add(num_runs as u64, Ordering::Relaxed);
                                COPY_STATS[6].fetch_add(rec_us, Ordering::Relaxed);
                                COPY_STATS[7].fetch_add(
                                    t_exec.elapsed().as_micros() as u64,
                                    Ordering::Relaxed,
                                );
                                COPY_STATS[8].fetch_add(total_bytes, Ordering::Relaxed);
                                COPY_COUNTS[COPY_LIST_COUNT]
                                    .fetch_add(num_runs as u64, Ordering::Relaxed);
                                self.uploaded();
                            }
                            reused.clear();
                        });
                    });
                });
            });
        });
    }

    /// The heap planner lends its sources through recording. Only extend
    /// a dedicated copy batch when the heap cannot alias another write.
    pub(crate) fn copy_send_heap<'a>(
        &self,
        number: u64,
        before: &'a [CopyUp],
        to: &'a ID3D12Resource,
        count: usize,
        get: impl Fn(usize) -> (&'a ID3D12Resource, u64, u64, u64),
    ) {
        let _zone = jaxe_tracy::zone!("copy_send_heap");
        let mut end = 0;
        let ordered = count > 0
            && self.stage_together()
            && before.iter().all(|c| {
                matches!(c.class, CopyClass::Taken | CopyClass::Object)
                    && c.to.as_raw() != to.as_raw()
            })
            && (0..count).all(|i| {
                let (_, _, at, len) = get(i);
                let fits = len != 0 && at >= end;
                end = at + len;
                fits
            });
        let prefix = if ordered {
            if !before.is_empty() {
                JOINT_UPLOADS.fetch_add(1, Ordering::Relaxed);
            }
            before
        } else {
            if !before.is_empty() {
                self.copy_send(number, before);
            }
            &[]
        };
        self.copy_send_raw(
            number,
            prefix.len() + count,
            prefix.is_empty(),
            if ordered { count } else { 0 },
            |i| {
                if let Some(c) = prefix.get(i) {
                    (c.class, &c.to, &c.from, c.offset, c.at, c.len)
                } else {
                    let (from, offset, at, len) = get(i - prefix.len());
                    (CopyClass::Heap, to, from, offset, at, len)
                }
            },
            |t| t,
        );
    }

    #[cfg(test)]
    pub(crate) fn copy_send_same(
        &self,
        number: u64,
        class: CopyClass,
        to: &ID3D12Resource,
        copies: &[(&ID3D12Resource, u64, u64, u64)],
    ) {
        let _zone = jaxe_tracy::zone!("copy_send_same");
        self.copy_send_raw(
            number,
            copies.len(),
            true,
            0,
            |i| {
                let (from, offset, at, len) = copies[i];
                (class, to, from, offset, at, len)
            },
            |t| t,
        );
    }

    /// Ahead of submission `number`'s lists, under the submission lock:
    /// `copies` go to the copy queue in the order given, which is the order
    /// their bytes were taken (`copy_runs_into`: a copy all of whose bytes
    /// later ones write is left out; each run is a list of its own and an
    /// entry of one `ExecuteCommandLists` call, in order, its copies writing no
    /// byte another copy of the run writes; a byte two runs write is written
    /// by the later run last, the calls finishing in order on the queue).
    /// The copy queue's fence is signalled behind them where the next host
    /// submission's queue goes behind them ([`Host::behind_copies`]), so
    /// that one submission's sends of every class take one signal. The lists
    /// are used again once submission `number` has finished; what they read
    /// and write (the upload buffers and the destinations) is the caller's
    /// to keep until then.
    pub(crate) fn copy_send(&self, number: u64, copies: &[CopyUp]) {
        let _zone = jaxe_tracy::zone!("copy_send");
        self.copy_send_raw(
            number,
            copies.len(),
            false,
            0,
            |i| {
                let c = &copies[i];
                (c.class, &c.to, &c.from, c.offset, c.at, c.len)
            },
            |t| t,
        );
    }

    /// Host queue `queue` runs nothing sent to it from here on before the
    /// copy queue has run everything sent to it so far ([`Host::copy_send`]):
    /// the copy queue's fence signalled behind what it was sent since its
    /// last signal, and a wait on the queue for that value, unless the
    /// queue was told to wait for that much before or the fence has reached
    /// it. Counted ([`COPY_WAITS`]) where the queue was not behind it yet.
    /// Called under the submission lock, as [`Host::copy_send`] is; taken
    /// under the lock of [`Host::copy_waited`], so that whatever any thread
    /// sends to the queue after it returns is behind the copies.
    fn behind_copies(&self, queue: usize) {
        if self.direct_uploads {
            return;
        }
        if COPIES_UNSIGNALLED.swap(false, Ordering::Relaxed) {
            let value = self.copy_sent.load(Ordering::Acquire) + 1;
            // SAFETY: our queue and its fence.
            if let Err(e) = unsafe { self.copy_queue.Signal(&self.copy_fence, value) } {
                fail(format_args!(
                    "the copy queue's fence could not be signalled ({e})"
                ));
            }
            self.copy_sent.store(value, Ordering::Release);
            COPY_COUNTS[COPY_SIGNAL_COUNT].fetch_add(1, Ordering::Relaxed);
        }
        let value = self.copy_sent.load(Ordering::Acquire);
        let mut waited = self.copy_waited.lock().unwrap_or_else(|e| e.into_inner());
        if value <= waited[queue] {
            return;
        }
        waited[queue] = value;
        COPY_WAITS[0].fetch_add(1, Ordering::Relaxed);
        // SAFETY: a plain query.
        if unsafe { self.copy_fence.GetCompletedValue() } >= value {
            return;
        }
        // SAFETY: our queue and the copy queue's fence, at a value whose
        // signal is on the copy queue.
        if let Err(e) = unsafe { self.queues[queue].Wait(&self.copy_fence, value) } {
            fail(format_args!(
                "a host queue could not be told to wait for the copy queue ({e})"
            ));
        }
        COPY_WAITS[1].fetch_add(1, Ordering::Relaxed);
        crate::cardzones::behind(queue, crate::cardzones::WAIT_COPY);
    }

    /// Ahead of submission `number`'s lists and of everything else of it:
    /// the pieces' bytes waiting to go up (`crate::pieces`), on the copy
    /// queue, as the title's pager puts its page mappings on a copy queue of
    /// its own that nothing orders against its other queues. Every host
    /// submission from this one on goes behind them
    /// ([`Host::behind_copies`]).
    ///
    /// A piece's memory is a chunk of a reserved buffer, mapped on the
    /// graphics queue (`crate::sparse`): the mappings of every chunk taken
    /// so far go out first here, which holds those of every copy taken (a
    /// piece takes its chunks before its bytes are queued), and the copy
    /// queue goes behind them ([`Host::copies_behind_tiles`]).
    fn pieces_send(&self, number: u64) {
        let _zone = jaxe_tracy::zone!("pieces_send");
        let copies = crate::pieces::take();
        if copies.is_empty() {
            return;
        }
        crate::sparse::send(self);
        if !self.uploads_on_graphics() {
            self.copies_behind_tiles();
        }
        self.copy_send(number, &copies);
        crate::pieces::sent(&copies);
        // Until this submission has finished (it is counted started), whose
        // queue runs behind the copies: the upload memory, and the buffer
        // written (a piece's own buffer is let go when its piece's release
        // has settled, which can be before the copy has run).
        retire_vec(copies);
    }

    /// Ahead of submission `number`'s lists: what waits in
    /// `crate::texevents`. The slots showing textures whose memory was
    /// released keep them for the lists that may still read them
    /// (`crate::texevents::linger`), and are made null last here, once
    /// those have finished; one list moves the textures filled again to
    /// the copy state, copies every upload, and moves every texture of the
    /// drain to the shader-read state, where they stay; then the slots the
    /// events wrote are made, but those held on what they showed
    /// (`crate::texevents::hold`); then the held slots whose texture's
    /// copy now runs before every list that may read them, or whose texture
    /// left the registry.
    /// A known resource list can be empty. None means unrestricted access,
    /// including any draw or dispatch with bindless descriptors.
    fn texture_send(&self, number: u64, readers: Option<&[usize]>) {
        use crate::mips::Op;
        use crate::texevents::Hosted;
        let _zone = jaxe_tracy::zone!("texture_send");
        struct Seen {
            hosted: std::sync::Arc<Hosted>,
            texture: ID3D12Resource,
            state: D3D12_RESOURCE_STATES,
            batch_gen: u32,
        }
        struct Scratch {
            ops: Vec<Op>,
            seen: Vec<Seen>,
            seen_idx: FastMap<usize, usize>,
            shows: Vec<(u64, std::sync::Arc<Hosted>)>,
            stream: streaming::Scratch,
            buffers: Vec<ID3D12Resource>,
            barriers: Vec<D3D12_RESOURCE_BARRIER>,
            batch_ops: Vec<(usize, usize, usize)>,
            drain_seen: FastSet<usize>,
            drain_textures: Vec<usize>,
            to_copy: Vec<D3D12_RESOURCE_BARRIER>,
            to_read: Vec<D3D12_RESOURCE_BARRIER>,
        }
        thread_local! {
            static TEX_SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::new(Scratch {
                ops: Vec::new(),
                seen: Vec::new(),
                seen_idx: FastMap::with_hasher(FastHash::new()),
                shows: Vec::new(),
                stream: streaming::Scratch::default(),
                buffers: Vec::new(),
                barriers: Vec::new(),
                batch_ops: Vec::new(),
                drain_seen: FastSet::with_hasher(FastHash::new()),
                drain_textures: Vec::new(),
                to_copy: Vec::new(),
                to_read: Vec::new(),
            });
        }
        let send = |sc: &mut Scratch, drained: Option<crate::texevents::Drained>, mips_take_us: u64| {
            let t2 = std::time::Instant::now();
            if crate::stream_work::copy_waits() {
                stream_copy::resolve(self, number, readers, &sc.ops, drained.as_ref())
                    .unwrap_or_else(|e| fail(format_args!("pending texture copies: {e}")));
            }
            let has_mips = !sc.ops.is_empty();
            let mut parked = false;
            let has_drain_uploads = drained.as_ref().is_some_and(|d| !d.uploads.is_empty());

            let batch = (has_mips || has_drain_uploads) && crate::perf_flags::aim_streaming();
            if has_mips || has_drain_uploads {
                // One filled again is moved out of the state running lists
                // may read it in.
                let refills =
                    drained.as_ref().is_some_and(|d| d.uploads.iter().any(|u| u.hosted.ready()));
                self.graphics_send(
                    if has_mips {
                        crate::queues::SEND_MIP_HANDLES
                    } else {
                        crate::queues::SEND_EVENT_TEXTURES
                    },
                    |_| refills,
                );
                // A fresh COPY batch that can wait for its first reader has
                // no graphics work. Allocate and instrument a list only when
                // a mip operation, graphics copy or transition needs it.
                let graphics = std::cell::OnceCell::<Small>::new();
                let graphics_list = || {
                    &graphics
                        .get_or_init(|| {
                            let Some((lease, list)) = self.small_list() else {
                                fail(format_args!("no host list for the texture sends"));
                            };
                            crate::cardzones::layer(
                                &list,
                                true,
                                if has_mips && has_drain_uploads {
                                    "layer: mip handles & texture uploads"
                                } else if has_mips {
                                    "layer: mip handles' copies"
                                } else {
                                    "layer: texture uploads"
                                },
                            );
                            (lease, list)
                        })
                        .1
                };

                // Record mip handle copies/uploads first.
                sc.seen.clear();
                sc.seen_idx.clear();
                sc.shows.clear();
                sc.buffers.clear();
                sc.barriers.clear();
                sc.batch_ops.clear();
                let mut mips_created = 0u64;
                let mut mips_barriers = 0u64;
                let mut mips_find_us = 0u64;
                let mut mips_rec_us = 0u64;
                let mut mips_exec_us = 0u64;
                if has_mips {
                    let list = graphics_list();
                    MIPS_STATS[0].fetch_add(sc.ops.len() as u64, Ordering::Relaxed);
                    let mut find = |seen: &mut Vec<Seen>,
                                    seen_idx: &mut FastMap<usize, usize>,
                                    hosted: &std::sync::Arc<Hosted>|
                     -> Option<usize> {
                        let ptr = std::sync::Arc::as_ptr(hosted) as usize;
                        if let Some(&i) = seen_idx.get(&ptr) {
                            return Some(i);
                        }
                        let t_f = std::time::Instant::now();
                        let was_made = hosted.made().is_some();
                        let texture = hosted.texture(crate::texevents::Maker::Drain)?.clone();
                        hosted.activate_tiles(self, list);
                        mips_find_us += t_f.elapsed().as_micros() as u64;
                        if !was_made {
                            mips_created += 1;
                        }
                        let state = if hosted.ready() {
                            hosted.rest()
                        } else {
                            D3D12_RESOURCE_STATE_COPY_DEST
                        };
                        let i = seen.len();
                        seen.push(Seen {
                            hosted: hosted.clone(),
                            texture,
                            state,
                            batch_gen: 0,
                        });
                        seen_idx.insert(ptr, i);
                        Some(i)
                    };
                    fn move_to(
                        seen: &mut [Seen],
                        i: usize,
                        state: D3D12_RESOURCE_STATES,
                        barriers: &mut Vec<D3D12_RESOURCE_BARRIER>,
                    ) {
                        if seen[i].state != state {
                            barriers.push(transition(&seen[i].texture, seen[i].state, state));
                            seen[i].state = state;
                        }
                    }
                    unsafe fn flush_mips_batch(
                        list: &ID3D12GraphicsCommandList,
                        ops: &[Op],
                        seen: &[Seen],
                        barriers: &mut Vec<D3D12_RESOURCE_BARRIER>,
                        batch_ops: &mut Vec<(usize, usize, usize)>,
                        barriers_count: &mut u64,
                        rec_us: &mut u64,
                    ) {
                        let t_r = std::time::Instant::now();
                        if !barriers.is_empty() {
                            *barriers_count += 1;
                            unsafe { list.ResourceBarrier(barriers) };
                            barriers.clear();
                        }
                        for (op_idx, a, b) in batch_ops.drain(..) {
                            match &ops[op_idx] {
                                Op::Upload { buffer, copies, .. } => {
                                    for &(subresource, footprint) in copies {
                                        let to = D3D12_TEXTURE_COPY_LOCATION {
                                            pResource: unsafe {
                                                std::mem::transmute_copy(&seen[a].texture)
                                            },
                                            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                                SubresourceIndex: subresource,
                                            },
                                        };
                                        let from = D3D12_TEXTURE_COPY_LOCATION {
                                            pResource: unsafe { std::mem::transmute_copy(buffer) },
                                            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                                PlacedFootprint: footprint,
                                            },
                                        };
                                        unsafe {
                                            list.CopyTextureRegion(&to, 0, 0, 0, &from, None)
                                        };
                                    }
                                }
                                Op::Copy { subresources, .. } => {
                                    for &(source, destination) in subresources {
                                        let to = D3D12_TEXTURE_COPY_LOCATION {
                                            pResource: unsafe {
                                                std::mem::transmute_copy(&seen[b].texture)
                                            },
                                            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                                SubresourceIndex: destination,
                                            },
                                        };
                                        let from = D3D12_TEXTURE_COPY_LOCATION {
                                            pResource: unsafe {
                                                std::mem::transmute_copy(&seen[a].texture)
                                            },
                                            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                                SubresourceIndex: source,
                                            },
                                        };
                                        unsafe {
                                            list.CopyTextureRegion(&to, 0, 0, 0, &from, None)
                                        };
                                    }
                                }
                                Op::Shows { .. } => {}
                            }
                        }
                        *rec_us += t_r.elapsed().as_micros() as u64;
                    }
                    let mut batch_gen: u32 = 1;
                    for (op_idx, op) in sc.ops.iter().enumerate() {
                        match op {
                            Op::Upload { into, buffer, .. } => {
                                sc.buffers.push(buffer.clone());
                                let Some(i) = find(&mut sc.seen, &mut sc.seen_idx, into) else {
                                    continue;
                                };
                                if sc.seen[i].batch_gen == batch_gen
                                    && sc.seen[i].state != D3D12_RESOURCE_STATE_COPY_DEST
                                {
                                    // SAFETY: list's last submission finished; live textures & upload buffers.
                                    unsafe {
                                        flush_mips_batch(
                                            list,
                                            &sc.ops,
                                            &sc.seen,
                                            &mut sc.barriers,
                                            &mut sc.batch_ops,
                                            &mut mips_barriers,
                                            &mut mips_rec_us,
                                        );
                                    }
                                    batch_gen = batch_gen.wrapping_add(1).max(1);
                                }
                                move_to(
                                    &mut sc.seen,
                                    i,
                                    D3D12_RESOURCE_STATE_COPY_DEST,
                                    &mut sc.barriers,
                                );
                                sc.seen[i].batch_gen = batch_gen;
                                sc.batch_ops.push((op_idx, i, 0));
                            }
                            Op::Copy { from, into, .. } => {
                                let (Some(f), Some(i)) = (
                                    find(&mut sc.seen, &mut sc.seen_idx, from),
                                    find(&mut sc.seen, &mut sc.seen_idx, into),
                                ) else {
                                    continue;
                                };
                                if (sc.seen[f].batch_gen == batch_gen
                                    && sc.seen[f].state.0 & D3D12_RESOURCE_STATE_COPY_SOURCE.0 == 0)
                                    || (sc.seen[i].batch_gen == batch_gen
                                        && sc.seen[i].state != D3D12_RESOURCE_STATE_COPY_DEST)
                                {
                                    // SAFETY: list's last submission finished; live textures & upload buffers.
                                    unsafe {
                                        flush_mips_batch(
                                            list,
                                            &sc.ops,
                                            &sc.seen,
                                            &mut sc.barriers,
                                            &mut sc.batch_ops,
                                            &mut mips_barriers,
                                            &mut mips_rec_us,
                                        );
                                    }
                                    batch_gen = batch_gen.wrapping_add(1).max(1);
                                }
                                // (A shown one rests in a state that holds the
                                // read: the compute queue may be reading it.)
                                if sc.seen[f].state.0 & D3D12_RESOURCE_STATE_COPY_SOURCE.0 == 0 {
                                    move_to(
                                        &mut sc.seen,
                                        f,
                                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                                        &mut sc.barriers,
                                    );
                                }
                                move_to(
                                    &mut sc.seen,
                                    i,
                                    D3D12_RESOURCE_STATE_COPY_DEST,
                                    &mut sc.barriers,
                                );
                                sc.seen[f].batch_gen = batch_gen;
                                sc.seen[i].batch_gen = batch_gen;
                                sc.batch_ops.push((op_idx, f, i));
                            }
                            Op::Shows { handle, hosted } => {
                                let _ = find(&mut sc.seen, &mut sc.seen_idx, hosted);
                                sc.shows.push((*handle, hosted.clone()));
                            }
                        }
                    }
                    // SAFETY: list's last submission finished; live textures & upload buffers.
                    unsafe {
                        flush_mips_batch(
                            list,
                            &sc.ops,
                            &sc.seen,
                            &mut sc.barriers,
                            &mut sc.batch_ops,
                            &mut mips_barriers,
                            &mut mips_rec_us,
                        );
                        let t_r = std::time::Instant::now();
                        for i in 0..sc.seen.len() {
                            let rest = sc.seen[i].hosted.rest();
                            move_to(&mut sc.seen, i, rest, &mut sc.barriers);
                        }
                        if !sc.barriers.is_empty() {
                            mips_barriers += 1;
                            list.ResourceBarrier(&sc.barriers);
                            sc.barriers.clear();
                        }
                        mips_rec_us += t_r.elapsed().as_micros() as u64;
                    }
                }

                // A fresh texture can cross queues in COMMON. Refreshes and
                // mip handles depend on earlier graphics work and stay here.
                let mut stream = stream_copy::Batch::new();
                sc.drain_seen.clear();
                sc.drain_textures.clear();
                sc.to_copy.clear();
                sc.to_read.clear();
                if let Some(d) = drained.as_ref()
                    && !d.uploads.is_empty()
                {
                    let read = crate::texevents::shader_read();
                    let bytes = if crate::stream_work::budget() {
                        d.uploads
                            .iter()
                            .filter(|u| u.hosted.copy_queue())
                            .fold(0u64, |sum, u| sum.saturating_add(u.footprint_bytes()))
                    } else {
                        0
                    };
                    let dedicated = stream_copy::admits(bytes);
                    if !dedicated {
                        static FIRST: std::sync::Once = std::sync::Once::new();
                        FIRST.call_once(|| {
                            tracing::info!(bytes, "first COPY budget fallback to graphics")
                        });
                    }
                    let defer = readers.is_some()
                        && dedicated
                        && !has_mips
                        && d.unbind.is_empty()
                        && d.mirrors.is_empty()
                        && d.uploads.iter().all(|u| {
                            u.hosted.copy_queue() && u.footprint_bytes() > 0
                        });
                    for (idx, u) in d.uploads.iter().enumerate() {
                        let ptr = std::ptr::from_ref(&*u.hosted) as usize;
                        if sc.drain_seen.insert(ptr)
                            && let Some(texture) = u.hosted.texture(crate::texevents::Maker::Drain)
                        {
                            sc.drain_textures.push(idx);
                            if u.hosted.ready() || sc.seen_idx.contains_key(&ptr) {
                                sc.to_copy.push(transition(
                                    texture,
                                    read,
                                    D3D12_RESOURCE_STATE_COPY_DEST,
                                ));
                            }
                            let before = if u.hosted.copy_queue() && dedicated {
                                D3D12_RESOURCE_STATE_COMMON
                            } else {
                                if u.hosted.copy_queue() {
                                    sc.to_copy.push(transition(
                                        texture,
                                        D3D12_RESOURCE_STATE_COMMON,
                                        D3D12_RESOURCE_STATE_COPY_DEST,
                                    ));
                                }
                                D3D12_RESOURCE_STATE_COPY_DEST
                            };
                            sc.to_read.push(transition(texture, before, read));
                        }
                    }
                    // SAFETY: live textures & upload buffers, footprints inside them.
                    let drain_rec = unsafe {
                        (|| -> windows::core::Result<()> {
                            if !sc.to_copy.is_empty() {
                                graphics_list().ResourceBarrier(&sc.to_copy);
                            }
                            for upload in &d.uploads {
                                let Some((buffer, copies)) = upload.copies() else {
                                    continue;
                                };
                                let Some(texture) = upload.hosted.made() else {
                                    continue;
                                };
                                let destination = if dedicated
                                    && !copies.is_empty()
                                    && upload.hosted.copy_queue()
                                {
                                    stream.list(self, copies.len())
                                } else {
                                    graphics_list()
                                };
                                for (subresource, footprint) in copies {
                                    let to = D3D12_TEXTURE_COPY_LOCATION {
                                        pResource: std::mem::transmute_copy(texture),
                                        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                            SubresourceIndex: subresource,
                                        },
                                    };
                                    let from = D3D12_TEXTURE_COPY_LOCATION {
                                        pResource: std::mem::transmute_copy(buffer),
                                        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                            PlacedFootprint: footprint,
                                        },
                                    };
                                    destination.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                                }
                            }
                            let defer = defer && d.uploads.iter().all(|u| u.hosted.made().is_some());
                            if let Some((value, copy)) = stream.finish(self, bytes, defer)? {
                                if defer {
                                    stream_copy::park(value, copy, d);
                                    // The new upload itself is not a refill dependency. The
                                    // earlier resolve already handled outstanding writes.
                                    stream_copy::resolve(self, number, readers, &[], None)?;
                                    parked = true;
                                } else {
                                    retire(copy);
                                }
                            }
                            if !parked && !sc.to_read.is_empty() {
                                graphics_list().ResourceBarrier(&sc.to_read);
                            }
                            Ok(())
                        })()
                    };
                    if let Err(e) = drain_rec {
                        fail(format_args!(
                            "the texture events' uploads could not be sent ({e})"
                        ));
                    }
                }

                // Close and submit the combined list once.
                if let Some((lease, list)) = graphics.into_inner() {
                    let t_exec = std::time::Instant::now();
                    let sent = unsafe {
                        crate::cardzones::layer_close(&list);
                        crate::submitzones::host(|| -> windows::core::Result<()> {
                            list.Close()?;
                            self.layer_execute(&[Some(list.cast()?)]);
                            Ok(())
                        })
                    };
                    if let Err(e) = sent {
                        fail(format_args!(
                            "the texture sends could not be executed ({e})"
                        ));
                    }
                    keep_small(number, (lease, list), Vec::new());
                    mips_exec_us += t_exec.elapsed().as_micros() as u64;
                }

                let t_post = std::time::Instant::now();
                if has_mips {
                    for s in &sc.seen {
                        s.hosted.drained();
                    }
                    if batch {
                        sc.stream.publish(number, &sc.shows);
                        sc.stream.unique_uploads(&mut sc.buffers);
                    } else {
                        for (handle, hosted) in &sc.shows {
                            hosted.set_sent(number);
                            crate::texevents::handle_sent(*handle, hosted);
                            crate::mips::sent(*handle);
                        }
                    }
                    retire_vec(std::mem::take(&mut sc.buffers));
                    sc.seen.clear();
                    sc.seen_idx.clear();
                    sc.ops.clear();
                    if batch {
                        sc.stream.remake(|slot| {
                            crate::descriptor::remake(slot, crate::descriptor::host::By::Drain);
                        });
                    } else {
                        for (handle, _) in sc.shows.drain(..) {
                            let slots = crate::texevents::slots_showing(handle);
                            crate::mips::remade(slots.len() as u64);
                            for slot in slots {
                                crate::descriptor::remake(slot, crate::descriptor::host::By::Drain);
                            }
                        }
                    }
                }
                if !parked && let Some(d) = drained.as_ref() {
                    for &idx in &sc.drain_textures {
                        d.uploads[idx].hosted.set_sent(number);
                    }
                }
                if has_mips {
                    MIPS_STATS[1].fetch_add(mips_created, Ordering::Relaxed);
                    MIPS_STATS[2].fetch_add(mips_barriers, Ordering::Relaxed);
                    MIPS_STATS[3].fetch_add(mips_find_us, Ordering::Relaxed);
                    MIPS_STATS[4].fetch_add(mips_rec_us, Ordering::Relaxed);
                    MIPS_STATS[5].fetch_add(mips_exec_us, Ordering::Relaxed);
                    MIPS_STATS[6].fetch_add(t_post.elapsed().as_micros() as u64, Ordering::Relaxed);
                }
            }
            sc.ops.clear();
            sc.seen.clear();
            sc.seen_idx.clear();
            sc.shows.clear();
            sc.buffers.clear();
            sc.barriers.clear();
            sc.batch_ops.clear();
            sc.drain_seen.clear();
            sc.drain_textures.clear();
            sc.to_copy.clear();
            sc.to_read.clear();

            if let Some(drained) = drained {
                crate::texevents::linger_batch(drained.unbind, number);
                for upload in drained.uploads {
                    if let Some(buffer) = upload.buffer() {
                        sc.buffers.push(buffer);
                    }
                }
                if batch {
                    sc.stream.unique_uploads(&mut sc.buffers);
                }
                retire_vec(std::mem::take(&mut sc.buffers));
                for handle in drained.mirrors {
                    crate::descriptor::mirror_now(handle);
                }
            }
            let tail_us = t2.elapsed().as_micros() as u64;
            if has_mips && !has_drain_uploads {
                TEX_PARTS[0].fetch_add(mips_take_us + tail_us, Ordering::Relaxed);
            } else if has_drain_uploads && !has_mips {
                TEX_PARTS[0].fetch_add(mips_take_us, Ordering::Relaxed);
                TEX_PARTS[2].fetch_add(tail_us, Ordering::Relaxed);
            } else {
                TEX_PARTS[0].fetch_add(mips_take_us + tail_us / 2, Ordering::Relaxed);
                TEX_PARTS[2].fetch_add(tail_us - tail_us / 2, Ordering::Relaxed);
            }
        };
        TEX_SCRATCH.with_borrow_mut(|sc| {
            let t0 = std::time::Instant::now();
            crate::mips::submission();
            crate::mips::take_into(&mut sc.ops);
            let mut mips_take_us = t0.elapsed().as_micros() as u64;
            // Same graphics queue and submission lifetime. A ready prefix can
            // execute while take() finishes the remaining CPU detiles.
            if crate::perf_flags::upload_ahead()
                && let Some(prefix) = crate::texevents::ready_prefix(&sc.ops)
            {
                send(sc, Some(prefix), mips_take_us);
                mips_take_us = 0;
            }
            let t1 = std::time::Instant::now();
            let drained = crate::texevents::take();
            TEX_PARTS[1].fetch_add(t1.elapsed().as_micros() as u64, Ordering::Relaxed);
            send(sc, drained, mips_take_us);
            let t3 = std::time::Instant::now();
            let due = crate::texevents::due();
            if !due.is_empty() {
                let began = std::time::Instant::now();
                for handle in due {
                    crate::descriptor::mirror_now(handle);
                    crate::texevents::tried(handle);
                }
                crate::texevents::flips_took(began.elapsed().as_micros() as u64);
            }
            // Last, so that a slot held on a released texture is flipped
            // first: the slots whose released texture no list reads any more.
            for (handle, hosted) in crate::texevents::lingered(finished()) {
                // (A slot shows only a texture that was made.)
                if let Some(texture) = hosted.made()
                    && crate::descriptor::unmake_shown(handle, texture)
                {
                    crate::slotfree::nulled(
                        handle,
                        false,
                        || "a released texture of the registry".to_string(),
                        || "by the end of a linger".to_string(),
                    );
                    crate::texevents::nulled();
                }
            }
            TEX_PARTS[3].fetch_add(t3.elapsed().as_micros() as u64, Ordering::Relaxed);
        });
    }

    /// Ahead of submission `number`'s lists: the uploads of
    /// `crate::texevents` into title texture objects' host copies (the
    /// video planes). One list takes each texture from the layouts the
    /// lists submitted so far left it in to the copy destination layout
    /// where those do not hold a copy's write (`crate::barriers::bracket`),
    /// copies every upload in event order, and takes it back.
    fn object_send(&self, number: u64) {
        let _zone = jaxe_tracy::zone!("object_send");
        let uploads = crate::texevents::take_objects();
        if uploads.is_empty() {
            return;
        }
        self.graphics_send(crate::queues::SEND_OBJECT_TEXTURES, |t| {
            uploads.iter().any(|u| {
                t.textures
                    .contains_key(&(std::sync::Arc::as_ptr(&u.host) as usize))
            })
        });
        // Each texture is taken once to the copy layout and once out of it.
        let mut seen = std::collections::BTreeSet::new();
        let mut to_copy = Vec::new();
        let mut back = Vec::new();
        for u in &uploads {
            if !seen.insert(std::sync::Arc::as_ptr(&u.host) as usize) {
                continue;
            }
            let (there, from) =
                crate::barriers::bracket(&u.host, crate::barriers::ACCESS_COPY_DEST);
            to_copy.extend(there);
            back.extend(from);
        }
        let Some((lease, list)) = self.small_list() else {
            fail(format_args!(
                "no host list for the texture events' uploads into texture objects"
            ));
        };
        crate::cardzones::layer(&list, true, "layer: uploads into texture objects");
        // SAFETY: the list's last submission finished; live textures and
        // upload buffers (retired below, held until then), footprints
        // inside them.
        let sent = unsafe {
            (|| -> windows::core::Result<()> {
                crate::barriers::record_textures(&list, &to_copy);
                for u in &uploads {
                    for &(subresource, footprint) in &u.copies {
                        let to = D3D12_TEXTURE_COPY_LOCATION {
                            pResource: std::mem::transmute_copy(&u.host.texture),
                            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                SubresourceIndex: subresource,
                            },
                        };
                        let from = D3D12_TEXTURE_COPY_LOCATION {
                            pResource: std::mem::transmute_copy(&u.buffer),
                            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                PlacedFootprint: footprint,
                            },
                        };
                        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                    }
                }
                crate::barriers::record_textures(&list, &back);
                crate::cardzones::layer_close(&list);
                crate::submitzones::host(|| -> windows::core::Result<()> {
                    list.Close()?;
                    self.layer_execute(&[Some(list.cast()?)]);
                    Ok(())
                })?;
                Ok(())
            })()
        };
        if let Err(e) = sent {
            fail(format_args!(
                "the texture events' uploads into texture objects could not be sent ({e})"
            ));
        }
        keep_small(number, (lease, list), Vec::new());
        // Until this submission has finished (it is counted started).
        for u in uploads {
            retire(u.buffer);
            retire(u.host);
        }
    }

    /// Lists of ours just went to host queue `queue`: the clock's signal
    /// goes behind them, and that queue's idle stretch, if one was under
    /// way, ends here, with the card's if the other queue was idle too
    /// ([`CARD_CLOCK_US`]).
    fn card_sent(&self, queue: usize) {
        let Some(clock) = self.card_clock() else {
            return;
        };
        let _host = crate::submitzones::within(crate::submitzones::Kind::Host);
        let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
        state.sent[queue] += 1;
        // SAFETY: our queue and the clock's fence.
        let _ = unsafe { self.queues[queue].Signal(&clock.fences[queue], state.sent[queue]) };
        if state.idle[queue].take().is_some() {
            if let Some((since, worked_then)) = state.none.take() {
                CARD_CLOCK_US[0].fetch_add(since.elapsed().as_micros() as u64, Ordering::Relaxed);
                CARD_CLOCK_US[1].fetch_add(worked().saturating_sub(worked_then), Ordering::Relaxed);
            }
            clock_both(&mut state);
        }
        drop(state);
        clock.sent[queue].notify_one();
    }

    /// Whether the host has what copies in the card's memory need (three
    /// lists and the compare); made at the first ask. A copy goes to the
    /// card's memory only if it has.
    pub(crate) fn card_ready(&self) -> bool {
        static READY: OnceLock<bool> = OnceLock::new();
        *READY.get_or_init(|| match self.make_card_work() {
            Ok(work) => {
                *CARD_WORK.lock().unwrap_or_else(|e| e.into_inner()) = Some(work);
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "copies in the card's memory: off; the compare pass could not be made");
                false
            }
        })
    }

    fn make_card_work(&self) -> windows::core::Result<CardWork> {
        use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
        use windows::Win32::Graphics::Direct3D::ID3DBlob;
        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        let source = CARD_COMPARE_WIDE;
        // SAFETY: the source and names live through the call; the out
        // pointer is ours.
        let compiled = unsafe {
            D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                windows::core::s!("card compare"),
                None,
                None,
                windows::core::s!("main"),
                windows::core::s!("cs_5_1"),
                0,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        if let Err(e) = compiled {
            if let Some(errors) = errors {
                let text = unsafe {
                    std::slice::from_raw_parts(
                        errors.GetBufferPointer().cast::<u8>(),
                        errors.GetBufferSize(),
                    )
                };
                tracing::warn!(
                    "card compare: its shader did not compile: {}",
                    String::from_utf8_lossy(text)
                );
            }
            return Err(e);
        }
        let code = code.ok_or_else(windows::core::Error::empty)?;
        let list = || self.own_pair().ok_or_else(windows::core::Error::empty);
        // A megabyte of results: 262,144 pieces, 16 GB of declared ranges
        // in one submission.
        const RESULTS: u64 = 1 << 20;
        let (differs, data) = self
            .shared_buffer(Pool::ReadBack, RESULTS)
            .ok_or_else(windows::core::Error::empty)?;
        name(&differs, || "card compare results".into());
        let root = card_compare_root_signature(&self.device)?;
        // SAFETY: the blob's own bytes.
        unsafe {
            let bytes = std::slice::from_raw_parts(
                code.GetBufferPointer().cast::<u8>(),
                code.GetBufferSize(),
            );
            let pso: ID3D12PipelineState =
                self.device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: D3D12_SHADER_BYTECODE {
                            pShaderBytecode: bytes.as_ptr().cast(),
                            BytecodeLength: bytes.len(),
                        },
                        ..Default::default()
                    })?;
            Ok(CardWork {
                sync: vec![list()?],
                check: vec![list()?],
                fetch: list()?,
                root,
                pso,
                differs: (differs, data as usize, RESULTS),
                fetched: None,
                taken: 0,
                out: 0,
                inflight: if inflight_fetch() {
                    self.make_card_inflight(RESULTS)
                } else {
                    None
                },
            })
        }
    }

    /// [`CardInflight`] for `results` bytes of the compare's results; `None`
    /// (and the old fetch) if the shader or the memory cannot be had.
    fn make_card_inflight(&self, results: u64) -> Option<CardInflight> {
        use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
        use windows::Win32::Graphics::Direct3D::ID3DBlob;
        let made = (|| -> windows::core::Result<CardInflight> {
            let mut code: Option<ID3DBlob> = None;
            // SAFETY: the source and names live through the call; the out
            // pointer is ours.
            unsafe {
                D3DCompile(
                    CARD_FETCH.as_ptr().cast(),
                    CARD_FETCH.len(),
                    windows::core::s!("card fetch in flight"),
                    None,
                    None,
                    windows::core::s!("main"),
                    windows::core::s!("cs_5_1"),
                    0,
                    0,
                    &mut code,
                    None,
                )?;
            }
            let code = code.ok_or_else(windows::core::Error::empty)?;
            let slots = inflight_slots(INFLIGHT_FETCH_BYTES);
            let (table, table_data) = self
                .shared_buffer(Pool::ReadBack, 4 + results)
                .ok_or_else(windows::core::Error::empty)?;
            name(&table, || "card fetch in flight: tickets".into());
            let fetched_bytes = u64::from(slots) * INFLIGHT_SLOT;
            let (fetched, fetched_data) = self
                .shared_buffer(Pool::ReadBack, fetched_bytes)
                .ok_or_else(windows::core::Error::empty)?;
            name(&fetched, || "card fetch in flight: pieces".into());
            // SAFETY: the mapping holds the counter; nothing of ours ran
            // on the card with it yet.
            unsafe { table_data.cast::<u32>().write_volatile(0) };
            let root = card_fetch_root_signature(&self.device)?;
            // SAFETY: the blob's own bytes.
            unsafe {
                let bytes = std::slice::from_raw_parts(
                    code.GetBufferPointer().cast::<u8>(),
                    code.GetBufferSize(),
                );
                let pso: ID3D12PipelineState =
                    self.device
                        .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                            pRootSignature: std::mem::transmute_copy(&root),
                            CS: D3D12_SHADER_BYTECODE {
                                pShaderBytecode: bytes.as_ptr().cast(),
                                BytecodeLength: bytes.len(),
                            },
                            ..Default::default()
                        })?;
                Ok(CardInflight {
                    root,
                    pso,
                    table: (table, table_data as usize, 4 + results),
                    fetched: (fetched, fetched_data as usize, slots),
                    landed: 0,
                    brought: Vec::new(),
                })
            }
        })();
        match made {
            Ok(inflight) => {
                tracing::debug!(
                    slots = inflight.fetched.2,
                    "card copies' pieces: flagged ones are fetched inside their flights"
                );
                Some(inflight)
            }
            Err(e) => {
                tracing::warn!(error = %e, "card copies' pieces: no fetch inside flights; they are fetched after their flight lands");
                None
            }
        }
    }

    /// Before a submission's lists run, for copies in the card's memory
    /// ([`crate::shadow::cards`]): what changed on their CPU side since
    /// the last submission goes to their card side (a list of ours, run
    /// now; the submission's lists follow it on the queue), and the ranges
    /// this submission's shaders may write get a compare to run after its
    /// lists. `None` if there is nothing to do.
    ///
    /// `flown`: the submission is sent ahead with [`late`]. Its compare
    /// then stores the hashes it makes (see [`flagged_pieces`] and
    /// `crate::shadow`'s notes on the relay).
    fn card_before(
        &self,
        runs: &[&HostList],
        flown: bool,
    ) -> (
        Option<CardPlan>,
        Option<std::sync::MutexGuard<'static, u64>>,
    ) {
        let _zone = jaxe_tracy::zone!("card_before: copies in the card's memory up");
        use std::sync::Arc;
        // The ranges this submission's shaders may write, per copy.
        thread_local! {
            static DECLARED_SCRATCH: std::cell::RefCell<(
                FastMap<usize, usize>,
                FastSet<(usize, usize, usize)>,
                Vec<(Arc<crate::shadow::Shadow>, Vec<(usize, usize)>)>,
            )> = std::cell::RefCell::new((FastMap::default(), FastSet::default(), Vec::new()));
        }
        let mut declared = DECLARED_SCRATCH.with_borrow_mut(|(by_ptr, seen, out)| {
            by_ptr.clear();
            seen.clear();
            out.clear();
            let mut push_range =
                |shadow: &Arc<crate::shadow::Shadow>, address: usize, len: usize| {
                    let ptr = Arc::as_ptr(shadow) as usize;
                    let range = (address, address + len);
                    if !seen.insert((ptr, range.0, range.1)) {
                        return;
                    }
                    if let Some(&idx) = by_ptr.get(&ptr) {
                        out[idx].1.push(range);
                    } else {
                        by_ptr.insert(ptr, out.len());
                        out.push((shadow.clone(), vec![range]));
                    }
                };
            for list in runs {
                let deferred = list.deferred();
                for &idx in &deferred.gpu_writes {
                    if let Some(Step::GpuWrite(shadow, address, len)) = deferred.copies.get(idx)
                        && shadow.carded()
                    {
                        push_range(shadow, *address, *len);
                    }
                }
                drop(deferred);
                // What the list's card copies write ([`copy_late`]).
                for (shadow, address, len) in list
                    .card_declared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                {
                    if shadow.carded() {
                        push_range(shadow, *address, *len);
                    }
                }
            }
            std::mem::take(out)
        });
        // The compute flights in the air the sends below go behind
        // ([`Host::graphics_send`]): the newest, and the host copies they
        // name (`None`: one of them is not known). Taken before the order of
        // the queue is held, which the line's lock must not be taken under.
        let air = self
            .flights(crate::queues::COMPUTE, 0, |flights, waited| {
                let latest = flights.iter().rev().find(|f| f.0 > waited)?.0;
                let mut named: Option<FastSet<usize>> = Some(FastSet::default());
                for (_, t) in flights.iter().filter(|f| f.0 > waited) {
                    match (t, named.as_mut()) {
                        (Some(t), Some(n)) => n.extend(
                            t.held_keys()
                                .chain(t.reads.keys().copied())
                                .chain(t.writes.keys().copied())
                                .chain(t.steps.keys().copied())
                                .chain(t.card.iter().copied()),
                        ),
                        _ => named = None,
                    }
                }
                Some((latest, named))
            })
            .flatten();
        // With the relay: the order of the queue is held from here until
        // what is taken is on the queue, and the taking is numbered.
        let mut order = late().then(|| QUEUE_ORDER.lock().unwrap_or_else(|e| e.into_inner()));
        let sent_as = match order.as_mut() {
            Some(order) => {
                **order += 1;
                **order
            }
            None => 0,
        };
        let mut dirty = crate::shadow::card_dirty(sent_as);
        // The submission's copies between host copies ([`copy_late`],
        // [`refresh_late`]).
        let copies = CARD_COPIES.with(|c| std::mem::take(&mut *c.borrow_mut()));
        if declared.is_empty() && dirty.is_empty() && copies.is_empty() {
            return (None, None);
        }
        let mut work = CARD_WORK.lock().unwrap_or_else(|e| e.into_inner());
        let Some(work) = work.as_mut() else {
            return (None, None);
        };
        // A copy whose shader writes are declared for the first time gets
        // its bytes from before, whole.
        let mut whole: Vec<Arc<crate::shadow::Shadow>> = Vec::new();
        for (shadow, _) in &declared {
            if shadow.card_make_before(|size| {
                let before = self.uav_buffer(Pool::Copies, crate::shadow::card_hash_bytes(size))?;
                name(&before, || {
                    "title buffer on the card, hashes of its pieces".into()
                });
                Some(before)
            }) {
                whole.push(shadow.clone());
                if !dirty.iter().any(|(s, _)| Arc::ptr_eq(s, shadow)) {
                    dirty.push((shadow.clone(), Vec::new()));
                }
            }
        }
        // The sends below behind the compute flights in the air, and
        // marked for the compute queue's lists ([`Host::sends_signal`]).
        if !dirty.is_empty() || !copies.is_empty() {
            self.sends_made.store(true, Ordering::Relaxed);
        }
        if let Some((latest, named)) = &air
            && (!dirty.is_empty() || !copies.is_empty())
        {
            let key = |s: &Arc<crate::shadow::Shadow>| Arc::as_ptr(s) as usize;
            let touches = named.as_ref().is_none_or(|n| {
                dirty.iter().map(|(s, _)| key(s)).any(|k| n.contains(&k))
                    || copies
                        .iter()
                        .any(|c| n.contains(&key(&c.src)) || n.contains(&key(&c.dst)))
            });
            let why = if touches {
                crate::queues::WHY_SEND
            } else {
                crate::queues::WHY_UNTOLD
            };
            if self.order(crate::queues::GRAPHICS, *latest, why) && !touches {
                crate::queues::untold_send(crate::queues::SEND_COPIES);
            }
        }
        // A copy between host copies may write or read a buffer the copy
        // queue was sent bytes for (a taken buffer's copy, a buffer
        // object's): the graphics queue, which runs them, goes behind
        // those first, as the submission's lists do.
        if !copies.is_empty() {
            self.behind_copies(crate::queues::GRAPHICS);
        }
        let mut used: Vec<(bool, Prelude)> = Vec::new();
        let mut sync_exec: Vec<Option<ID3D12CommandList>> = Vec::new();
        if !dirty.is_empty() {
            let Some(sync) = work.sync.pop().or_else(|| self.own_pair()) else {
                fail(format_args!(
                    "no host list to bring host copies in the card's memory up to date"
                ));
            };
            let (allocator, list) = &sync;
            // SAFETY: the list's last run finished (it ran ahead of a
            // submission that was waited for, and came back after that);
            // live buffers, and the ranges lie in them.
            let recorded = unsafe {
                (|| -> windows::core::Result<ID3D12CommandList> {
                    crate::submitzones::host(|| -> windows::core::Result<()> {
                        allocator.Reset()?;
                        list.Reset(allocator, None)
                    })?;
                    crate::cardzones::layer(list, true, "layer: card copies brought up to date");
                    let copies = |shadow: &crate::shadow::Shadow,
                                  staging: &ID3D12Resource,
                                  ranges: &[(usize, usize)]| {
                        for &(a, b) in ranges {
                            list.CopyBufferRegion(
                                &shadow.buffer,
                                a as u64,
                                staging,
                                a as u64,
                                (b - a) as u64,
                            );
                            crate::shadow::CARD_STATS[0]
                                .fetch_add((b - a) as u64, Ordering::Relaxed);
                        }
                        crate::shadow::CARD_STATS[1]
                            .fetch_add(ranges.len() as u64, Ordering::Relaxed);
                    };
                    // All copies first, then one barrier, then all passes.
                    let mut barriers = Vec::new();
                    for (shadow, ranges) in &dirty {
                        let Some((staging, before, _)) = shadow.card_sides() else {
                            continue;
                        };
                        copies(shadow, staging, ranges);
                        if before.is_some() && !ranges.is_empty() {
                            barriers.push(transition(
                                &shadow.buffer,
                                D3D12_RESOURCE_STATE_COPY_DEST,
                                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                            ));
                        }
                    }
                    if !barriers.is_empty() {
                        list.ResourceBarrier(&barriers);
                    }
                    let mut root_bound = false;
                    for (shadow, ranges) in &dirty {
                        let Some((_, before, size)) = shadow.card_sides() else {
                            continue;
                        };
                        let Some(before) = before else {
                            continue;
                        };
                        if !root_bound {
                            list.SetComputeRootSignature(&work.root);
                            list.SetPipelineState(&work.pso);
                            list.SetComputeRootUnorderedAccessView(
                                3,
                                work.differs.0.GetGPUVirtualAddress(),
                            );
                            root_bound = true;
                        }
                        list.SetComputeRootShaderResourceView(
                            1,
                            shadow.buffer.GetGPUVirtualAddress(),
                        );
                        list.SetComputeRootUnorderedAccessView(2, before.GetGPUVirtualAddress());
                        let runs: Vec<crate::shadow::CardSpan> =
                            if whole.iter().any(|s| Arc::ptr_eq(s, shadow)) {
                                vec![shadow.card_run(0, usize::MAX)]
                            } else {
                                ranges.iter().map(|&(a, b)| shadow.card_run(a, b)).collect()
                            };
                        CARD_PASSES[0].fetch_add(runs.len() as u64, Ordering::Relaxed);
                        CARD_PASSES[1].fetch_add(
                            runs.iter().map(|r| u64::from(r.pieces)).sum::<u64>(),
                            Ordering::Relaxed,
                        );
                        for run in runs {
                            let constants = [run.first, run.skew, size as u32, run.pieces, 0, 0];
                            list.SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0);
                            list.Dispatch(run.pieces, 1, 1);
                        }
                    }
                    crate::cardzones::layer_close(list);
                    list.Close()?;
                    list.cast()
                })()
            };
            match recorded {
                Ok(cmd) => sync_exec.push(Some(cmd)),
                Err(e) => fail(format_args!(
                    "host copies in the card's memory could not be brought up to date ({e})"
                )),
            }
            used.push((false, sync));
        }
        // Behind the send-up, in a list of their own (every buffer starts
        // it in the common state and is in one state there: a copy's
        // source, or its destination): the copies between host copies,
        // behind the flights' shader writes (the graphics queue's by its
        // order, the compute queue's by the wait above), ahead of the
        // submission's lists.
        if !copies.is_empty() {
            let Some(sync) = work.sync.pop().or_else(|| self.own_pair()) else {
                fail(format_args!(
                    "no host list for copies between host copies on the card"
                ));
            };
            let (allocator, list) = &sync;
            // SAFETY: as for the send-up's list; the ranges lie in the
            // buffers (checked when they were planned).
            let recorded = unsafe {
                (|| -> windows::core::Result<ID3D12CommandList> {
                    crate::submitzones::host(|| -> windows::core::Result<()> {
                        allocator.Reset()?;
                        list.Reset(allocator, None)
                    })?;
                    crate::cardzones::layer(list, true, "layer: copies between card copies");
                    for c in &copies {
                        list.CopyBufferRegion(&c.dst.buffer, c.to, &c.src.buffer, c.from, c.len);
                    }
                    crate::cardzones::layer_close(list);
                    list.Close()?;
                    list.cast()
                })()
            };
            match recorded {
                Ok(cmd) => sync_exec.push(Some(cmd)),
                Err(e) => fail(format_args!(
                    "copies between host copies on the card could not be sent ({e})"
                )),
            }
            used.push((false, sync));
        }
        let deferred = !sync_exec.is_empty() && self.layer_execute(&sync_exec);
        // The copies' buffers live until the flight lands.
        let held: Vec<Arc<crate::shadow::Shadow>> =
            copies.into_iter().flat_map(|c| [c.src, c.dst]).collect();
        // A deferred sync list has not reached the graphics queue yet. Keep
        // QUEUE_ORDER held in the caller until the coalesced ECL has gone out,
        // so a relay fetch cannot overtake it. Otherwise this is the old drop.
        let order = if deferred { order } else { None };
        let mut plan = CardPlan {
            ranges: Vec::new(),
            check: None,
            _synced: dirty
                .into_iter()
                .map(|(shadow, _)| shadow)
                .chain(held)
                .collect(),
            lists: used,
            sent_as,
            inflight: false,
            inflight_landed: 0,
        };
        // Each byte once, as the copy-back joins the declared ranges. The
        // results go behind those of plans still in the air.
        let mut at = work.taken;
        let mut sorted: Vec<(usize, usize)> = Vec::new();
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for (shadow, ranges) in &mut declared {
            sorted.clear();
            sorted.extend_from_slice(ranges);
            sorted.sort_unstable();
            spans.clear();
            for &(from, to) in &sorted {
                match spans.last_mut() {
                    Some(last) if from <= last.1 => last.1 = last.1.max(to),
                    _ => spans.push((from, to)),
                }
            }
            let twin = shadow
                .card_sides()
                .is_some_and(|(_, before, _)| before.is_some());
            for &(from, to) in &spans {
                let Some(span) = shadow.card_span(from, to) else {
                    continue;
                };
                let compared = twin && u64::from(at + span.pieces) * 4 <= work.differs.2;
                plan.ranges.push(CardRange {
                    shadow: shadow.clone(),
                    declared: (from, to),
                    span,
                    at,
                    compared,
                });
                if compared {
                    at += span.pieces;
                }
            }
        }
        work.taken = at;
        if plan.ranges.iter().any(|r| r.compared) {
            let Some(check) = work.check.pop().or_else(|| self.own_pair()) else {
                fail(format_args!(
                    "no host list for the compare of host copies in the card's memory"
                ));
            };
            let (allocator, list) = &check;
            // SAFETY: the list's last run finished (its submission was
            // waited for, and it came back after that); live buffers; the
            // compare's own root signature.
            let recorded = unsafe {
                (|| -> windows::core::Result<ID3D12CommandList> {
                    allocator.Reset()?;
                    list.Reset(allocator, None)?;
                    crate::cardzones::layer(list, false, "layer: compare of card copies");
                    // What the submission's shaders wrote, first.
                    list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                        Anonymous: D3D12_RESOURCE_BARRIER_0 {
                            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                                pResource: std::mem::ManuallyDrop::new(None),
                            }),
                        },
                    }]);
                    list.SetComputeRootSignature(&work.root);
                    list.SetPipelineState(&work.pso);
                    list.SetComputeRootUnorderedAccessView(
                        3,
                        work.differs.0.GetGPUVirtualAddress(),
                    );
                    for r in plan.ranges.iter().filter(|r| r.compared) {
                        let Some((_, Some(before), size)) = r.shadow.card_sides() else {
                            continue;
                        };
                        let store = flown;
                        let constants = [
                            r.span.first,
                            r.span.skew,
                            size as u32,
                            r.span.pieces,
                            r.at * 4,
                            if store { 2 } else { 1 },
                        ];
                        list.SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0);
                        list.SetComputeRootShaderResourceView(
                            1,
                            r.shadow.buffer.GetGPUVirtualAddress(),
                        );
                        list.SetComputeRootUnorderedAccessView(2, before.GetGPUVirtualAddress());
                        list.Dispatch(r.span.pieces, 1, 1);
                        CARD_PASSES[2].fetch_add(1, Ordering::Relaxed);
                    }
                    // The fetch inside the flight (`inflight_fetch`): behind
                    // every compare of the list, the pieces they flagged go
                    // to slots in the PC's memory.
                    if flown && let Some(inflight) = &work.inflight {
                        list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                                    pResource: std::mem::ManuallyDrop::new(None),
                                }),
                            },
                        }]);
                        list.SetComputeRootSignature(&inflight.root);
                        list.SetPipelineState(&inflight.pso);
                        list.SetComputeRootUnorderedAccessView(
                            2,
                            work.differs.0.GetGPUVirtualAddress(),
                        );
                        list.SetComputeRootUnorderedAccessView(
                            3,
                            inflight.table.0.GetGPUVirtualAddress(),
                        );
                        list.SetComputeRootUnorderedAccessView(
                            4,
                            inflight.fetched.0.GetGPUVirtualAddress(),
                        );
                        let mut every = true;
                        for r in plan.ranges.iter().filter(|r| r.compared) {
                            let Some((_, Some(_), size)) = r.shadow.card_sides() else {
                                every = false;
                                continue;
                            };
                            let groups = r.span.pieces.clamp(1, 65535);
                            let constants = [
                                r.span.first,
                                r.span.skew,
                                size as u32,
                                r.span.pieces,
                                r.at * 4,
                                inflight.landed,
                                inflight.fetched.2,
                                groups,
                            ];
                            list.SetComputeRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
                            list.SetComputeRootShaderResourceView(
                                1,
                                r.shadow.buffer.GetGPUVirtualAddress(),
                            );
                            list.Dispatch(groups, 1, 1);
                        }
                        plan.inflight = every;
                        plan.inflight_landed = inflight.landed;
                    }
                    crate::cardzones::layer_close(list);
                    list.Close()?;
                    list.cast()
                })()
            };
            match recorded {
                Ok(list) => plan.check = Some(list),
                Err(e) => fail(format_args!(
                    "the compare of host copies in the card's memory could not be recorded ({e})"
                )),
            }
            plan.lists.push((true, check));
        }
        work.out += 1;
        (Some(plan), order)
    }

    /// With [`late`]: whether the compare's result area is half taken by
    /// plans in the air. It starts from the beginning only when no plan is
    /// out, so the caller lets the flights land first.
    fn card_results_low(&self) -> bool {
        CARD_WORK
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|work| u64::from(work.taken) * 8 > work.differs.2)
    }

    /// The plan's submission has run and its results were read
    /// ([`Host::card_back`]): its lists are free for the next plan. Called
    /// when nothing of ours is on the card, so the compare's results start
    /// from the beginning again.
    fn card_done(&self, plan: CardPlan) {
        let mut work = CARD_WORK.lock().unwrap_or_else(|e| e.into_inner());
        let Some(work) = work.as_mut() else {
            return;
        };
        for (check, list) in plan.lists {
            if check {
                work.check.push(list)
            } else {
                work.sync.push(list)
            }
        }
        work.out = work.out.saturating_sub(1);
        // With the relay other plans may be on the card, their results
        // not read yet: the area starts again only when none is out.
        if !late() || work.out == 0 {
            work.taken = 0;
        }
    }

    /// The relay's own list, fence, event for [`Host::relay_card_back`].
    fn make_relay_fetch(&self) -> Option<RelayFetch> {
        let list = self.own_pair()?;
        // SAFETY: plain objects of our own.
        unsafe {
            let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            let event = CreateEventW(None, false, false, None).ok()?;
            Some(RelayFetch {
                list,
                fence,
                event,
                sent: 0,
                buffer: None,
            })
        }
    }

    /// Copies subresources of `texture` (in a state a copy reads, with no
    /// move) into a read-back buffer at their footprints (`parts`, offsets
    /// from the buffer's start; `total` its bytes), on the graphics queue
    /// behind everything sent to it so far, with a list, a fence and an
    /// event of the layer's own (one such read at a time), and waits for it:
    /// the buffer's bytes. The layer's fences and submission numbers are
    /// not touched; the card's clock hears of the list as of any of ours.
    /// For `crate::mips::level_image`, on the thread that asks.
    pub(crate) fn read_now(
        &self,
        texture: &ID3D12Resource,
        parts: &[(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)],
        total: u64,
    ) -> Option<Vec<u8>> {
        struct Own {
            list: Prelude,
            fence: ID3D12Fence,
            event: HANDLE,
            sent: u64,
        }
        // SAFETY: D3D12 objects and an event handle, used under the lock.
        unsafe impl Send for Own {}
        static OWN: Mutex<Option<Own>> = Mutex::new(None);
        let _zone = jaxe_tracy::zone!("mips: a level read back");
        let mut own = OWN.lock().unwrap_or_else(|e| e.into_inner());
        if own.is_none() {
            let list = self.own_pair()?;
            // SAFETY: plain objects of our own.
            *own = unsafe {
                let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
                let event = CreateEventW(None, false, false, None).ok()?;
                Some(Own {
                    list,
                    fence,
                    event,
                    sent: 0,
                })
            };
        }
        let o = own.as_mut()?;
        let buffer = self.read_back_buffer(Pool::ReadBack, total)?;
        o.sent += 1;
        let ((allocator, list), fence, event, sent) = (&o.list, &o.fence, o.event, o.sent);
        // SAFETY: the list's last run was waited for under this lock; a live
        // texture and buffer, footprints inside the buffer, subresources of
        // the texture; the fence and the event are ours.
        let ran = unsafe {
            (|| -> windows::core::Result<()> {
                allocator.Reset()?;
                list.Reset(allocator, None)?;
                for (sub, footprint) in parts {
                    let to = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(&buffer),
                        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                            PlacedFootprint: *footprint,
                        },
                    };
                    let from = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(texture),
                        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                            SubresourceIndex: *sub,
                        },
                    };
                    list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                }
                list.Close()?;
                let graphics = &self.queues[crate::queues::GRAPHICS];
                crate::paging::execute(graphics, &[Some(list.cast::<ID3D12CommandList>()?)]);
                graphics.Signal(fence, sent)?;
                self.card_sent(crate::queues::GRAPHICS);
                fence.SetEventOnCompletion(sent, event)?;
                let _waiting = jaxe_tracy::zone!("wait: the card (a level read back)");
                WaitForSingleObject(event, INFINITE);
                Ok(())
            })()
        };
        if let Err(e) = ran {
            tracing::warn!(error = %e, "mips: a level could not be read back from the card");
            return None;
        }
        let mut data = std::ptr::null_mut();
        let read = D3D12_RANGE {
            Begin: 0,
            End: total as usize,
        };
        let written = D3D12_RANGE::default();
        // SAFETY: a read-back buffer of `total` bytes the card has written
        // and finished with; mapped for reading, copied, unmapped with
        // nothing written.
        unsafe {
            buffer.Map(0, Some(&raw const read), Some(&mut data)).ok()?;
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), total as usize).to_vec();
            buffer.Unmap(0, Some(&raw const written));
            Some(bytes)
        }
    }

    /// [`late`], on the thread that lands flights: for the plans of the
    /// flights being landed (the card has run them), the pieces their
    /// compares flagged are fetched, once each, with a list and a wait of
    /// this thread's own, and what shaders wrote in them goes into title
    /// memory (`Shadow::card_merge_relay`). As [`Host::card_back`], but:
    /// no submission lock; a piece flagged under one range of a plan is
    /// fetched under all ([`flagged_pieces`]); the fetch runs behind
    /// whatever was sent meanwhile, so it may bring a later flight's
    /// bytes, which that flight's landing then finds merged already; and
    /// nothing is sent back up.
    ///
    /// With [`inflight_fetch`] the pieces are first looked for where the
    /// flights' own compare lists put them ([`Host::relay_card_inflight`]);
    /// only a landing that cannot take them from there fetches, as here.
    fn relay_card_back(&self, plans: &[&CardPlan], fetch: &mut Option<RelayFetch>) {
        let _zone = jaxe_tracy::zone!("relay: card copies back");
        if inflight_fetch() {
            let landed = self.relay_card_inflight(plans);
            inflight_tickets_landed(plans);
            if landed {
                return;
            }
        }
        let differs = {
            let work = CARD_WORK.lock().unwrap_or_else(|e| e.into_inner());
            work.as_ref()
                .map(|work| (work.differs.1, (work.differs.2 / 4) as usize))
        };
        let mut pieces: Vec<(std::sync::Arc<crate::shadow::Shadow>, usize, usize, u64)> =
            Vec::new();
        let mut total = 0u64;
        if let Some((differs, dwords)) = differs {
            // SAFETY: the mapping of the results. The compares of these
            // plans have run, and their dwords are given to no other plan
            // before these are done with (`card_done`).
            let differs = unsafe { std::slice::from_raw_parts(differs as *const u32, dwords) };
            let mut seen = std::collections::HashSet::new();
            for plan in plans {
                let flags: Vec<(usize, u32, bool)> = plan
                    .ranges
                    .iter()
                    .flat_map(|r| {
                        (0..r.span.pieces).map(move |p| {
                            let flagged = !r.compared
                                || differs.get((r.at + p) as usize).is_none_or(|&d| d != 0);
                            (
                                std::sync::Arc::as_ptr(&r.shadow) as usize,
                                r.span.first + p,
                                flagged,
                            )
                        })
                    })
                    .collect();
                let fetched = flagged_pieces(&flags);
                for r in &plan.ranges {
                    let copy = std::sync::Arc::as_ptr(&r.shadow) as usize;
                    for p in 0..r.span.pieces {
                        if !fetched.contains(&(copy, r.span.first + p)) {
                            continue;
                        }
                        let (lo, hi) = r.shadow.card_piece(&r.span, p);
                        if lo < hi && seen.insert((copy, lo, hi)) {
                            pieces.push((r.shadow.clone(), lo, hi, total));
                            total += (hi - lo) as u64;
                        }
                    }
                    crate::shadow::CARD_STATS[2]
                        .fetch_add(u64::from(r.span.pieces), Ordering::Relaxed);
                }
            }
        }
        if pieces.is_empty() {
            if inflight_fetch() {
                // The next merge may be of a flight in the air now, with
                // bytes from when it ran: only sends up to these plans' are
                // older than it.
                if let Some(last) = plans.iter().map(|p| p.sent_as).max() {
                    crate::shadow::relay_fetched(last);
                }
                return;
            }
            // Nothing to fetch: every send so far is older than the next fetch.
            crate::shadow::relay_fetched(*QUEUE_ORDER.lock().unwrap_or_else(|e| e.into_inner()));
            return;
        }
        if inflight_fetch() {
            INFLIGHT_STATS[3].fetch_add(1, Ordering::Relaxed);
        }
        if fetch.is_none() {
            *fetch = self.make_relay_fetch();
        }
        let Some(f) = fetch.as_mut() else {
            fail(format_args!(
                "no list, fence or event to fetch what shaders wrote to the card's memory"
            ));
        };
        if f.buffer.as_ref().is_none_or(|b| b.2 < total) {
            let size = total.next_multiple_of(16 << 20);
            f.buffer = self
                .shared_buffer(Pool::ReadBack, size)
                .map(|(buffer, data)| (buffer, data as usize, size));
        }
        let Some((buffer, data, _)) = f.buffer.clone() else {
            fail(format_args!(
                "no memory to fetch what shaders wrote to the card's memory ({total} bytes)"
            ));
        };
        f.sent += 1;
        let ((allocator, list), fence, event, sent) =
            (f.list.clone(), f.fence.clone(), f.event, f.sent);
        let waiting = std::time::Instant::now();
        // SAFETY: the list's last run was waited for by this thread; live
        // buffers (the copies are held by the plans); the fence and the
        // event are this thread's.
        let ran = unsafe {
            (|| -> windows::core::Result<u64> {
                let recording = crate::stall::doing(crate::stall::Doing::RelayReadback, sent);
                allocator.Reset()?;
                list.Reset(&allocator, None)?;
                for (shadow, lo, hi, at) in &pieces {
                    list.CopyBufferRegion(
                        &buffer,
                        *at,
                        &shadow.buffer,
                        *lo as u64,
                        (*hi - *lo) as u64,
                    );
                }
                list.Close()?;
                let lists = [Some(list.cast::<ID3D12CommandList>()?)];
                // In the order of the graphics queue, where every send
                // goes: the sends of title bytes so far are ahead of this
                // fetch, every later one behind it. Behind the compute
                // queue's work sent so far too: the copies it reads may be
                // written there; and the compute queue's lists sent after it
                // go behind it ([`Host::behind_fetch`]), so it never reads
                // a piece a later flight is writing.
                let order = QUEUE_ORDER.lock().unwrap_or_else(|e| e.into_inner());
                let graphics = &self.queues[crate::queues::GRAPHICS];
                self.order(
                    crate::queues::GRAPHICS,
                    self.signalled[crate::queues::COMPUTE].load(Ordering::Acquire),
                    crate::queues::WHY_SEND,
                );
                crate::paging::execute(graphics, &lists);
                graphics.Signal(&fence, sent)?;
                {
                    let mut mark = RELAY_FETCH.lock().unwrap_or_else(|e| e.into_inner());
                    let told = mark.as_ref().map_or(0, |m| m.told);
                    *mark = Some(FetchMark {
                        fence: fence.clone(),
                        value: sent,
                        told,
                    });
                }
                let after = *order;
                drop(order);
                self.card_sent(crate::queues::GRAPHICS);
                fence.SetEventOnCompletion(sent, event)?;
                let waiting = jaxe_tracy::zone!("wait: the card (card copies fetched)");
                drop(recording);
                let _noted = crate::stall::doing(crate::stall::Doing::ReadbackWait, sent);
                wait_card(event, "the relay readback");
                drop(waiting);
                Ok(after)
            })()
        };
        let after = match ran {
            Ok(after) => after,
            Err(e) => fail(format_args!(
                "what shaders wrote to the card's memory could not be fetched ({e})"
            )),
        };
        // This fetch may bring bytes of flights in the air now: their own
        // slots are older than what it puts in the CPU's side there
        // (`relay_card_inflight`). Sends up to `after` are numbered, and the
        // submission numbered `after` may not have its lists on the queue
        // yet; every one before it has (the submission lock).
        if inflight_fetch()
            && after > 1
            && let Some(inflight) = CARD_WORK
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
                .and_then(|w| w.inflight.as_mut())
        {
            inflight.brought.extend(
                pieces
                    .iter()
                    .map(|(shadow, lo, hi, _)| (shadow.clone(), *lo, *hi, after - 1)),
            );
        }
        let us = waiting.elapsed().as_micros() as u64;
        RELAY_STATS[3].fetch_add(us, Ordering::Relaxed);
        {
            use crate::shadow::CARD_STATS;
            CARD_STATS[3].fetch_add(pieces.len() as u64, Ordering::Relaxed);
            CARD_STATS[4].fetch_add(total, Ordering::Relaxed);
            CARD_STATS[5].fetch_add(1, Ordering::Relaxed);
            CARD_STATS[6].fetch_add(us, Ordering::Relaxed);
        }
        // The pieces' guards opened together, copy by copy, before any is
        // put back.
        for chunk in pieces.chunk_by(|a, b| std::sync::Arc::ptr_eq(&a.0, &b.0)) {
            chunk[0]
                .0
                .opening(chunk.iter().map(|(_, lo, hi, _)| (*lo, *hi - *lo)));
        }
        let mut title = Vec::new();
        let mut written = 0;
        for (shadow, lo, hi, at) in &pieces {
            // SAFETY: the mapping of the fetched bytes, `total` of them;
            // the copy into it has run.
            let gpu =
                unsafe { std::slice::from_raw_parts((data + *at as usize) as *const u8, hi - lo) };
            let merged = shadow.card_merge_relay(*lo, gpu, after, &mut title);
            written += merged;
        }
        COPY_BACK[1].fetch_add(written as u64, Ordering::Relaxed);
        // Sends up to `after` are of no use to any later merge; with the
        // fetch inside flights only those up to these plans' are
        // (`fallback_fetched_mark`).
        let landed = plans.iter().map(|p| p.sent_as).max();
        crate::shadow::relay_fetched(fallback_fetched_mark(inflight_fetch(), after, landed));
    }

    /// [`Host::relay_card_back`] with [`inflight_fetch`]: the pieces these
    /// plans' compares flagged are taken from the slots their own compare
    /// lists copied them to ([`CARD_FETCH`]) and merged, plan by plan in the
    /// line's order, with no list or wait of ours. `false` (nothing merged)
    /// if any plan cannot land so; the caller then lands them all the old
    /// way, as without the switch.
    ///
    /// The merge's "fetched after" (`Shadow::card_merge_relay`) is the
    /// plan's own `sent_as`. `QUEUE_ORDER` is raised only in
    /// `Host::card_before`, under the submission lock, and that lock is held
    /// until the submission's lists and its compare's list are on the queue
    /// behind its sync list: so when the compare's list ran, the card had
    /// received exactly the sends 1..=`sent_as` of title bytes and no later
    /// one, which is what the merge's skip of later sends asks. (The old
    /// fetch, by contrast, ran whenever it reached the queue, and took the
    /// count at its own ExecuteCommandLists.)
    ///
    /// When a landing goes the old way instead, all of it does: a fetch the
    /// old way brings the card's bytes as they are now, newer than the slots
    /// of plans in the air then, and merging an older slot after it would
    /// put a flight's bytes back over a later flight's. For the same reason
    /// the bytes such a fetch brought (`CardInflight::brought`) are left
    /// out of the slots of flights whose lists were on the queue ahead of
    /// it: the CPU's side holds what the card held after them there. The
    /// rest of their slots is merged, newer than anything merged there
    /// before. (Left out whole, a flight sent before such a fetch would have
    /// had to land the old way, its fetch taking a later count still: one
    /// overflow kept every landing on the old way while flights were in
    /// the air.) Plans land in the line's order, each plan's slot as it was
    /// right behind its own lists, so every merge here is of bytes at least
    /// as new as the CPU's side holds.
    ///
    /// shortcut: all or nothing per landing, and a plan whose pieces overflow
    /// the slots lands the old way for all its pieces, not only the ones
    /// left out.
    fn relay_card_inflight(&self, plans: &[&CardPlan]) -> bool {
        let _zone = jaxe_tracy::zone!("relay: card copies fetched in flight");
        use std::sync::Arc;
        type Piece = (Arc<crate::shadow::Shadow>, usize, usize, usize, u64);
        let mut pieces: Vec<Piece> = Vec::new();
        {
            let work = CARD_WORK.lock().unwrap_or_else(|e| e.into_inner());
            let Some(work) = work.as_ref() else {
                return false;
            };
            let Some(inflight) = &work.inflight else {
                return false;
            };
            let dwords = (work.differs.2 / 4) as usize;
            // SAFETY: the mappings of the results and the tickets. The
            // compares and fetches of these plans have run, and their dwords
            // are given to no other plan before these are done with
            // (`card_done`).
            let (differs, table) = unsafe {
                (
                    std::slice::from_raw_parts(work.differs.1 as *const u32, dwords),
                    std::slice::from_raw_parts((inflight.table.1 as *const u32).add(1), dwords),
                )
            };
            let slots = inflight.fetched.2;
            for plan in plans {
                if plan.ranges.is_empty() {
                    continue;
                }
                if !plan.inflight || plan.ranges.iter().any(|r| !r.compared) {
                    return false;
                }
                // Pieces (copy, number) the compare flagged, with their ticket.
                let mut tickets: std::collections::HashMap<(usize, u32), u32> =
                    std::collections::HashMap::new();
                let mut flags: Vec<(usize, u32, bool)> = Vec::new();
                for r in &plan.ranges {
                    let copy = Arc::as_ptr(&r.shadow) as usize;
                    for p in 0..r.span.pieces {
                        let at = (r.at + p) as usize;
                        let (Some(&flag), Some(&entry)) = (differs.get(at), table.get(at)) else {
                            return false;
                        };
                        if flag != 0 {
                            if entry == INFLIGHT_NONE {
                                return false;
                            }
                            if !inflight_gets_slot(entry, plan.inflight_landed, slots) {
                                INFLIGHT_STATS[2].fetch_add(1, Ordering::Relaxed);
                                return false;
                            }
                            tickets.insert((copy, r.span.first + p), entry);
                        }
                        flags.push((copy, r.span.first + p, flag != 0));
                    }
                }
                let fetched = flagged_pieces(&flags);
                let mut seen = std::collections::HashSet::new();
                for r in &plan.ranges {
                    let copy = Arc::as_ptr(&r.shadow) as usize;
                    for p in 0..r.span.pieces {
                        let piece = r.span.first + p;
                        if !fetched.contains(&(copy, piece)) {
                            continue;
                        }
                        let (lo, hi) = r.shadow.card_piece(&r.span, p);
                        if lo >= hi || !seen.insert((copy, lo, hi)) {
                            continue;
                        }
                        let from = inflight_piece_from(&r.span, p);
                        let Some(&k) = tickets.get(&(copy, piece)) else {
                            return false;
                        };
                        if lo < from || (hi - from) as u64 > INFLIGHT_SLOT {
                            return false;
                        }
                        let slot =
                            inflight.fetched.1 + (k % slots) as usize * INFLIGHT_SLOT as usize;
                        // Bytes a fetch the old way brought after this flight ran.
                        let newer: Vec<(usize, usize)> = inflight
                            .brought
                            .iter()
                            .filter(|b| {
                                b.3 >= plan.sent_as
                                    && Arc::ptr_eq(&b.0, &r.shadow)
                                    && b.1 < hi
                                    && b.2 > lo
                            })
                            .map(|b| (b.1, b.2))
                            .collect();
                        for (a, b) in crate::shadow::outside(lo, hi, newer) {
                            pieces.push((r.shadow.clone(), a, b, slot + (a - from), plan.sent_as));
                        }
                    }
                }
            }
        }
        // Outside the lock: no slot of these plans is written over before
        // their tickets are landed (`inflight_tickets_landed`, after this).
        let mut title = Vec::new();
        let (mut written, mut bytes) = (0, 0u64);
        for (shadow, lo, hi, at, after) in &pieces {
            // SAFETY: inside the mapping of the slots (checked above); the
            // copy into it ran in the plan's flight, which the card has run.
            let gpu = unsafe { std::slice::from_raw_parts(*at as *const u8, hi - lo) };
            written += shadow.card_merge_relay(*lo, gpu, *after, &mut title);
            bytes += (hi - lo) as u64;
        }
        for plan in plans {
            for r in &plan.ranges {
                crate::shadow::CARD_STATS[2].fetch_add(u64::from(r.span.pieces), Ordering::Relaxed);
            }
        }
        COPY_BACK[1].fetch_add(written as u64, Ordering::Relaxed);
        INFLIGHT_STATS[0].fetch_add(pieces.len() as u64, Ordering::Relaxed);
        INFLIGHT_STATS[1].fetch_add(bytes, Ordering::Relaxed);
        // The next merge is of a later plan, or a fetch the old way sent now.
        if let Some(last) = plans.iter().map(|p| p.sent_as).max() {
            crate::shadow::relay_fetched(last);
        }
        true
    }

    /// [`late`], on the thread that lands flights: `items` are the first
    /// things of the line, flights the card has run and what follows them.
    /// What their shaders wrote goes into title memory (copies in the
    /// card's memory first, then the others, each byte once whichever
    /// flights declared it); then every flight's ranges are done with;
    /// then, in the line's order, each flight's read-backs, its
    /// bottom-of-pipe writes and the fence signals behind it. Title memory
    /// is complete before the title is told anything.
    fn relay_land(
        &self,
        items: Vec<Late>,
        completed: [u64; 2],
        fetch: &mut Option<RelayFetch>,
    ) {
        let _zone = jaxe_tracy::zone!("relay: land flights");
        let landing = std::time::Instant::now();
        let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::RelayLand);
        {
            let flights: Vec<&Flight> = items
                .iter()
                .filter_map(|l| match l {
                    Late::Run(flight) => Some(flight),
                    _ => None,
                })
                .collect();
            if let Some(first) = flights.first() {
                if let Err(reason) = check_relay_completion(completed, on_wine(), || {
                    relay_device_status(&self.device, first.number)
                }) {
                    // A removed device's fences read as reached (vkd3d-proton
                    // with its fault report and breadcrumbs off), so these are
                    // every flight the line held, the ones the card finished
                    // before the fault among them: which one it stood in is
                    // not known here, so all are named. (With the fault
                    // report on, fences stay blocked and the wait for the
                    // first unfinished flight names it, [`wait_card`].)
                    say_flights(&flights, "landing at the removal", 3, true);
                    let runs: Vec<&HostList> = flights
                        .iter()
                        .flat_map(|f| f.order.iter().map(|&i| f.lists[i].host()))
                        .collect();
                    fail_with_reason(
                        format_args!(
                            "host GPU device removed after {} submissions sent ahead of {} lists{}{}",
                            flights.len(),
                            runs.len(),
                            self.removal_data(&runs),
                            last_notes(&runs)
                        ),
                        Some(reason),
                    );
                }
                let plans: Vec<&CardPlan> =
                    flights.iter().filter_map(|f| f.card.as_ref()).collect();
                self.relay_card_back(&plans, fetch);
                let mut back: Vec<Declared> = Vec::new();
                for flight in &flights {
                    for (shadow, ranges) in &flight.back {
                        match back
                            .iter_mut()
                            .find(|(s, _)| std::sync::Arc::ptr_eq(s, shadow))
                        {
                            Some((_, all)) => {
                                for range in ranges {
                                    if !all.contains(range) {
                                        all.push(*range);
                                    }
                                }
                            }
                            None => back.push((shadow.clone(), ranges.clone())),
                        }
                    }
                }
                relay_hand_back(&back);
                // Only now, and flight by flight: a range another flight
                // in the air declared too stays closed to refreshes.
                for flight in &flights {
                    release(flight);
                }
                COPY_BACK[0].fetch_add(landing.elapsed().as_micros() as u64, Ordering::Relaxed);
                RELAY_STATS[0].fetch_add(1, Ordering::Relaxed);
                RELAY_STATS[1].fetch_add(flights.len() as u64, Ordering::Relaxed);
            }
        }
        // In the order given: what tells the title the card is done.
        let mut last = 0;
        let mut landed = Vec::new();
        for item in items {
            match item {
                Late::Run(mut flight) => {
                    last = flight.number;
                    for (run, &i) in flight.order.iter().enumerate() {
                        crate::cardzones::layers_landed(&mut flight.layers, run, flight.sent_at);
                        read_backs(flight.lists[i].host());
                        crate::cardzones::landed(
                            flight.queue,
                            flight.lists[i].host(),
                            flight.sent_at,
                        );
                    }
                    crate::cardzones::layers_landed(&mut flight.layers, usize::MAX, flight.sent_at);
                    if let Some(card) = flight.card {
                        self.card_done(card);
                    }
                    landed.push((flight.lists, flight.order));
                }
                Late::Write(at, what, bytes, _) => what.write(at as *mut u8, bytes),
                Late::Signal(fence, value) => {
                    crate::fence::set(fence.as_this(), value)
                }
            }
        }
        if last > 0 {
            FINISHED.store(last, Ordering::Release);
            presents_landed(last);
        }
        self.log_messages();
        let (wake_lander, wake_helper) = {
            let mut line = line();
            let Line {
                line: items,
                written,
                by_copy,
                lists,
                settling,
                poke,
                landed: kept,
                in_hand,
                ..
            } = &mut *line;
            let wake_lander = kept.is_empty() && !landed.is_empty();
            if !landed.is_empty() {
                let at = std::time::Instant::now();
                kept.extend(landed.into_iter().map(|(lists, order)| (at, lists, order)));
                let waiting: usize = kept.iter().map(|(_, lists, _)| lists.len()).sum();
                LAND_STATS[0].fetch_max(waiting as u64, Ordering::Relaxed);
            }
            in_hand.clear();
            // What is still in the air, from the flights that are.
            written.clear();
            by_copy.clear();
            *lists = 0;
            for item in items.iter() {
                if let Late::Run(flight) = item {
                    *lists += flight.order.len().max(1);
                    for (shadow, r) in &flight.back {
                        let owner = std::sync::Arc::as_ptr(shadow) as usize;
                        by_copy.extend(
                            r.iter()
                                .filter(|&&(a, b)| a < b)
                                .map(|&(a, b)| (owner, a, b)),
                        );
                    }
                    by_copy.extend(
                        flight
                            .backs
                            .iter()
                            .filter(|&&(a, b)| a < b)
                            .map(|&(a, b)| (0, a, b)),
                    );
                    by_copy.extend(closed_in_line(&flight.closed).filter(|&(_, a, b)| a < b));
                }
            }
            join_copy_ranges(by_copy, std::iter::empty());
            join_ranges(written, by_copy.iter().map(|&(_, a, b)| (a, b)));
            in_air_changed(written, by_copy);
            *settling = false;
            // What queues hold is looked at by the helper thread (it takes
            // locks a waiter may hold); the landed lists are reset by the
            // lander ([`lander`]), which this landing's notice wakes: not
            // here, where every settle waits for the landing to end.
            (wake_lander, !std::mem::replace(poke, true))
        };
        if wake_lander {
            LISTS_READY.notify_one();
        }
        if wake_helper {
            LINE_MOVED.notify_one();
        }
        LINE_LANDED.notify_all();
        // Only now, with no lock held and the waiters woken: the drops need
        // neither the line's lock nor the submission lock, and no waiter
        // counts on these objects being gone when it wakes (a settle is for
        // title memory, a fence, a value or the count of lists in the air,
        // all set above; the card's budget figures are read, not waited on).
        if last > 0 {
            bury(last);
        }
        RELAY_STATS[4].fetch_add(landing.elapsed().as_micros() as u64, Ordering::Relaxed);
    }

    /// After a submission ran, for copies in the card's memory: the pieces
    /// of the declared ranges that the compare found differing (all of a
    /// range it did not compare) are fetched, with one more wait for the
    /// card, and what shaders wrote in them goes into title memory.
    /// `submitted` holds the last values signalled on the queues' fences
    /// (the fetch goes to the graphics queue). `seen` holds the pieces
    /// fetched already since the card was last waited for (several
    /// submissions settled together name the same ones).
    fn card_back(
        &self,
        plan: &CardPlan,
        submitted: &mut [u64; 2],
        seen: &mut std::collections::HashSet<(usize, usize, usize)>,
    ) {
        let _zone = jaxe_tracy::zone!("card copies back");
        if plan.ranges.is_empty() {
            return;
        }
        let mut work = CARD_WORK.lock().unwrap_or_else(|e| e.into_inner());
        let Some(work) = work.as_mut() else {
            return;
        };
        // SAFETY: the mapping of the results, which the compare (it has
        // run) wrote.
        let differs = unsafe {
            std::slice::from_raw_parts(work.differs.1 as *const u32, (work.differs.2 / 4) as usize)
        };
        // The pieces to fetch: the range, the offsets in its copy, and
        // where the bytes come down.
        let mut pieces: Vec<(usize, usize, usize, u64)> = Vec::new();
        let mut total = 0u64;
        for (i, r) in plan.ranges.iter().enumerate() {
            for p in 0..r.span.pieces {
                if r.compared && differs[(r.at + p) as usize] == 0 {
                    continue;
                }
                let (lo, hi) = r.shadow.card_piece(&r.span, p);
                if lo < hi && seen.insert((std::sync::Arc::as_ptr(&r.shadow) as usize, lo, hi)) {
                    pieces.push((i, lo, hi, total));
                    total += (hi - lo) as u64;
                }
            }
            crate::shadow::CARD_STATS[2].fetch_add(u64::from(r.span.pieces), Ordering::Relaxed);
        }
        let mut written = vec![0usize; plan.ranges.len()];
        if !pieces.is_empty() {
            if work.fetched.as_ref().is_none_or(|f| f.2 < total) {
                let size = total.next_multiple_of(16 << 20);
                work.fetched = self
                    .shared_buffer(Pool::ReadBack, size)
                    .map(|(buffer, data)| (buffer, data as usize, size));
            }
            let Some((fetched, data, _)) = &work.fetched else {
                fail(format_args!(
                    "no memory to fetch what shaders wrote to the card's memory ({total} bytes)"
                ));
            };
            let waiting = std::time::Instant::now();
            let (allocator, list) = &work.fetch;
            // SAFETY: the list's last run was waited for; live buffers; the
            // fence and event are ours, under the submission lock.
            let ran = unsafe {
                (|| -> windows::core::Result<()> {
                    allocator.Reset()?;
                    list.Reset(allocator, None)?;
                    for &(i, lo, hi, at) in &pieces {
                        list.CopyBufferRegion(
                            fetched,
                            at,
                            &plan.ranges[i].shadow.buffer,
                            lo as u64,
                            (hi - lo) as u64,
                        );
                    }
                    list.Close()?;
                    crate::paging::execute(
                        &self.queues[crate::queues::GRAPHICS],
                        &[Some(list.cast()?)],
                    );
                    self.card_sent(crate::queues::GRAPHICS);
                    let value = self.signal(submitted, crate::queues::GRAPHICS)?;
                    self.fences[crate::queues::GRAPHICS].SetEventOnCompletion(value, self.event)?;
                    let was_working = working(false);
                    let _noted = crate::stall::doing(crate::stall::Doing::CardWait, value);
                    wait_card(self.event, "a submission waited for at once");
                    stood(waiting);
                    working(was_working);
                    Ok(())
                })()
            };
            if let Err(e) = ran {
                fail(format_args!(
                    "what shaders wrote to the card's memory could not be fetched ({e})"
                ));
            }
            {
                use crate::shadow::CARD_STATS;
                CARD_STATS[3].fetch_add(pieces.len() as u64, Ordering::Relaxed);
                CARD_STATS[4].fetch_add(total, Ordering::Relaxed);
                CARD_STATS[5].fetch_add(1, Ordering::Relaxed);
                CARD_STATS[6].fetch_add(waiting.elapsed().as_micros() as u64, Ordering::Relaxed);
            }
            // The pieces' guards opened together, copy by copy, before
            // any is put back.
            for chunk in pieces.chunk_by(|a, b| a.0 == b.0) {
                plan.ranges[chunk[0].0]
                    .shadow
                    .opening(chunk.iter().map(|&(_, lo, hi, _)| (lo, hi - lo)));
            }
            let mut title = Vec::new();
            for &(i, lo, hi, at) in &pieces {
                // SAFETY: the mapping of the fetched bytes, `total` of
                // them; the copy into it has run.
                let gpu = unsafe {
                    std::slice::from_raw_parts((*data + at as usize) as *const u8, hi - lo)
                };
                let merged = plan.ranges[i].shadow.card_merge(lo, gpu, &mut title);
                written[i] += merged;
            }
        }
        for (r, written) in plan.ranges.iter().zip(written) {
            COPY_BACK[1].fetch_add(written as u64, Ordering::Relaxed);
            let (from, to) = r.declared;
            #[cfg(feature = "diagnostics")]
            crate::copystat::compared(from, to - from, written);
            let _ = (from, to);
        }
    }

    /// Runs closed lists and waits for them, and with [`late`] for
    /// everything sent to the card before them, which is settled first.
    pub(crate) fn execute(&self, runs: &[&HostList]) {
        let _ = self.submit(runs, false, false, crate::queues::GRAPHICS, [0; 2], false);
    }

    /// Host queue `queue` runs nothing sent to it from here on before the
    /// other queue has run what is signalled on its fence up to `value` (a
    /// value signalled already): a wait on the queue, unless it was told
    /// to wait for that much before. Counted for `why` (a `WHY_` place of
    /// `crate::queues`) if a wait was put on the queue. Taken under the
    /// lock of [`Host::waited`], so that whatever any thread sends to the
    /// queue after it returns is behind the wait.
    fn order(&self, queue: usize, value: u64, why: usize) -> bool {
        let mut waited = self.waited.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a plain query.
        if value <= waited[queue]
            || unsafe { self.fences[crate::queues::other(queue)].GetCompletedValue() } >= value
        {
            return false;
        }
        // SAFETY: our queue and the other queue's fence, at a value whose
        // signal is on that queue.
        if let Err(e) =
            unsafe { self.queues[queue].Wait(&self.fences[crate::queues::other(queue)], value) }
        {
            fail(format_args!(
                "a host queue could not be told to wait for the other ({e})"
            ));
        }
        waited[queue] = value;
        crate::queues::waited(queue, why);
        crate::cardzones::behind(
            queue,
            crate::cardzones::WAIT_OTHER | 1 << (crate::cardzones::WAIT_WHY + why),
        );
        // For the card's clock: the queue stands at this wait once what
        // was sent to it so far has run, until the other reaches `value`.
        if Self::card_clock_held_enabled()
            && let Some(clock) = self.card_clock()
        {
            let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
            let before = state.sent[queue];
            state.waits[queue].push_back((before, value));
            drop(state);
            clock.waits[queue].notify_one();
        }
        true
    }

    /// What host queue `queue`'s clock reads now, the clock its lists'
    /// timestamps are taken from, and its ticks a second.
    pub(crate) fn queue_clock(&self, queue: usize) -> Option<(u64, u64)> {
        let (mut card, mut ours) = (0, 0);
        // SAFETY: plain queries of our queue.
        unsafe {
            self.queues[queue]
                .GetClockCalibration(&mut card, &mut ours)
                .ok()?;
            Some((card, self.queues[queue].GetTimestampFrequency().ok()?))
        }
    }

    /// Signals host queue `queue`'s fence behind what was sent to it: the
    /// value (`submitted` is the submission lock's).
    fn signal(&self, submitted: &mut [u64; 2], queue: usize) -> windows::core::Result<u64> {
        submitted[queue] += 1;
        let value = submitted[queue];
        // SAFETY: our queue and its fence.
        unsafe { self.queues[queue].Signal(&self.fences[queue], value) }?;
        self.signalled[queue].store(value, Ordering::Release);
        Ok(value)
    }

    /// Sends a submission's `lists` to host queue `queue` and signals its
    /// fence behind them: the value. Counted as sent beside the other
    /// queue's work where that queue has work the card may still run that
    /// this one was not told to wait for (diagnostics).
    fn send_lists(
        &self,
        submitted: &mut [u64; 2],
        queue: usize,
        lists: &[Option<ID3D12CommandList>],
    ) -> windows::core::Result<u64> {
        // (None where every list of the submission was left out: then only
        // the signal is sent.)
        if !lists.is_empty() {
            HOST_ECL_CALLS.fetch_add(1, Ordering::Relaxed);
            crate::cardzones::sending(self, queue);
            let _timed = crate::framewaits::host_execute(lists.len());
            // SAFETY: closed lists and our queue.
            unsafe { crate::paging::execute(&self.queues[queue], lists) };
        }
        #[cfg(feature = "diagnostics")]
        {
            let other = crate::queues::other(queue);
            let waited = self.waited.lock().unwrap_or_else(|e| e.into_inner())[queue];
            // SAFETY: a plain query.
            let done = unsafe { self.fences[other].GetCompletedValue() };
            crate::queues::sent(
                queue,
                self.signalled[other].load(Ordering::Acquire) > waited.max(done),
            );
        }
        #[cfg(not(feature = "diagnostics"))]
        crate::queues::sent(queue, false);
        self.signal(submitted, queue)
    }

    /// [`Host::send_lists`] in groups: `lists` up to each of `ends` (places
    /// in `lists`, rising, each below its length) go to the queue with the
    /// fence signalled behind them, then the rest as `send_lists` sends
    /// them. The fence values behind the groups that `ends` closes, in
    /// order, and the value behind the last. A group's signal is reached
    /// once the card has run everything sent to the queue up to it: the
    /// mark from which a bottom-of-pipe write at the end of its last list
    /// counts ([`late_met`]).
    fn send_groups(
        &self,
        submitted: &mut [u64; 2],
        queue: usize,
        lists: &[Option<ID3D12CommandList>],
        ends: &[usize],
    ) -> windows::core::Result<(Vec<u64>, u64)> {
        // JAXE_BATCH_SIGNALS: one ECL over all lists, one signal at the end.
        // Every mark names that final value â€” conservative for `late_met`
        // (the fence value is monotonically increasing, so the final signal
        // covers at least as much work as each group's original signal).
        // The signal is on the queue before this returns, so any later
        // `order()` that reads `signalled` sees a signalled value. No
        // cross-call deferral: no flush points needed in `order`/`execute_own`.
        if batch_signals() && !ends.is_empty() {
            let value = self.send_lists(submitted, queue, lists)?;
            return Ok((vec![value; ends.len()], value));
        }
        let mut marks = Vec::with_capacity(ends.len());
        let mut start = 0;
        for &end in ends {
            HOST_ECL_CALLS.fetch_add(1, Ordering::Relaxed);
            crate::cardzones::sending(self, queue);
            let _timed = crate::framewaits::host_execute(end - start);
            // SAFETY: closed lists and our queue.
            unsafe { crate::paging::execute(&self.queues[queue], &lists[start..end]) };
            marks.push(self.signal(submitted, queue)?);
            crate::queues::marked(queue);
            start = end;
        }
        let last = self.send_lists(submitted, queue, &lists[start..])?;
        Ok((marks, last))
    }

    /// The flights of host queue `of` the card may still be running whose
    /// fence value is above `floor`, oldest first, each with what it
    /// touches (`None`: not known), given to `f` under the line's lock,
    /// with the value of `of`'s fence the other queue was told to wait for
    /// so far ([`Host::order`]). `None` if there are none.
    fn flights<R>(
        &self,
        of: usize,
        floor: u64,
        f: impl FnOnce(&[(u64, Option<&Touch>)], u64) -> R,
    ) -> Option<R> {
        let latest = self.signalled[of].load(Ordering::Acquire);
        let waited =
            self.waited.lock().unwrap_or_else(|e| e.into_inner())[crate::queues::other(of)];
        // SAFETY: a plain query.
        let done = unsafe { self.fences[of].GetCompletedValue() };
        let floor = floor.max(done);
        if latest <= floor {
            return None;
        }
        let line = line();
        let flights: Vec<(u64, Option<&Touch>)> = line
            .line
            .iter()
            .filter_map(|item| match item {
                Late::Run(flight) if flight.queue == of && flight.fence > floor => {
                    Some((flight.fence, flight.touch.as_deref()))
                }
                _ => None,
            })
            .collect();
        if flights.is_empty() {
            return None;
        }
        Some(f(&flights, waited))
    }

    /// Before a send of the layer's to the graphics queue (title bytes,
    /// textures, tile mappings, copies on the card): behind every compute
    /// flight in the air, as what the title's shaders read through views
    /// picked from a heap is not tracked. A texture filled from title memory
    /// goes behind the flights `touches` names only: a new one no flight can
    /// reach, and before the title writes a shown one's memory it waits
    /// itself for the lists that read it (on the console its write lands at
    /// once). Counted as a send if `touches`
    /// says a flight names what it writes, else as could not tell, by the
    /// send's `kind` (a `SEND_` place of `crate::queues`). The send is
    /// marked for the compute queue's lists ([`Host::sends_signal`]).
    fn graphics_send(&self, kind: usize, touches: impl Fn(&Touch) -> bool) {
        if crate::queues::one() {
            return;
        }
        self.sends_made.store(true, Ordering::Relaxed);
        let textures = matches!(
            kind,
            crate::queues::SEND_OBJECT_TEXTURES
                | crate::queues::SEND_EVENT_TEXTURES
                | crate::queues::SEND_MIP_HANDLES
        );
        let decided = self.flights(crate::queues::COMPUTE, 0, |flights, waited| {
            let named = newest_naming(flights, waited, &touches);
            let latest = if textures {
                named
            } else {
                newest_naming(flights, waited, |_| true)
            };
            latest.map(|l| (l, named.is_some()))
        });
        if let Some(Some((latest, named))) = decided {
            let why = if named {
                crate::queues::WHY_SEND
            } else {
                crate::queues::WHY_UNTOLD
            };
            if self.order(crate::queues::GRAPHICS, latest, why) {
                crate::cardzones::behind(
                    crate::queues::GRAPHICS,
                    1 << (crate::cardzones::WAIT_SEND + kind),
                );
                if !named {
                    crate::queues::untold_send(kind);
                }
            }
        }
    }

    /// After a submission's sends to the graphics queue (if it made any):
    /// the graphics queue's fence is signalled behind them, and the value is
    /// what every compute queue submission from here on goes behind
    /// ([`Host::compute_lists`]), whatever ran on the graphics queue after
    /// it.
    fn sends_signal(&self, submitted: &mut [u64; 2], late: bool) {
        // Only compute lists consume sends_at. On one timeline the uploads
        // and their consumers are already ordered by the graphics queue.
        if crate::queues::one() || !self.sends_made.swap(false, Ordering::Relaxed) || !late {
            return;
        }
        match self.signal(submitted, crate::queues::GRAPHICS) {
            Ok(value) => self.sends_at.store(value, Ordering::Release),
            Err(e) => fail(format_args!(
                "the sends to the graphics queue could not be followed by a signal ({e})"
            )),
        }
    }

    /// Tile mappings of reserved buffers (`crate::sparse`) go to the
    /// graphics queue ahead of the submission's lists: `send` puts them on
    /// the queue it is given. With `unmaps` (mappings taken out) the queue
    /// goes behind every compute flight in the air first
    /// ([`Host::graphics_send`]): a list that holds nothing of the tiles
    /// may still run there. New mappings need no wait: nothing sent before
    /// them reaches their tiles. Either way the send is marked, so that every
    /// compute submission from here on goes behind it ([`Host::sends_signal`]).
    pub(crate) fn tiles_send(&self, unmaps: bool, send: impl FnOnce(&ID3D12CommandQueue)) {
        self.flush_layer_lists();
        if unmaps {
            self.graphics_send(crate::queues::SEND_TILES, |_| false);
        } else {
            self.sends_made.store(true, Ordering::Relaxed);
        }
        crate::submitzones::host(|| send(&self.queues[crate::queues::GRAPHICS]));
    }

    /// The graphics queue goes behind every copy sent to the copy queue so far, before tile
    /// mappings of the pieces' buffers, which the copy queue writes (`crate::sparse::send`,
    /// under the submission lock).
    pub(crate) fn tiles_behind_copies(&self) {
        self.behind_copies(crate::queues::GRAPHICS);
    }

    /// A send mapped chunks of the pieces' buffers on the graphics queue
    /// (`crate::sparse::send`, under the submission lock): a fence of
    /// their own is signalled behind them there, for the copy queue
    /// ([`Host::copies_behind_tiles`]). The queues' own fences are left to
    /// the submissions.
    pub(crate) fn geometry_tiles_sent(&self) {
        if self.direct_uploads {
            return;
        }
        let value = self.tiles_sent.load(Ordering::Relaxed) + 1;
        // SAFETY: our queue and a fence of ours.
        if let Err(e) =
            unsafe { self.queues[crate::queues::GRAPHICS].Signal(&self.tiles_fence, value) }
        {
            fail(format_args!(
                "the tile mappings' fence could not be signalled on the graphics queue ({e})"
            ));
        }
        self.tiles_sent.store(value, Ordering::Relaxed);
    }

    /// The copy queue runs nothing sent to it from here on before the
    /// graphics queue has mapped every chunk of the pieces' buffers whose
    /// mapping was sent to it so far: a wait on the copy queue for the mappings' fence,
    /// unless it waits for that much already or the fence has reached it.
    /// Under the submission lock, as the sends are. No queue waits for
    /// what is sent after its own wait: the fence's signal is on the
    /// graphics queue before this wait is on the copy queue, and a host
    /// queue's wait for the copy queue ([`Host::behind_copies`]) is for a
    /// signal the copy queue got before or gets behind this.
    fn copies_behind_tiles(&self) {
        if self.direct_uploads {
            return;
        }
        let value = self.tiles_sent.load(Ordering::Relaxed);
        if value <= self.tiles_waited.load(Ordering::Relaxed) {
            return;
        }
        self.tiles_waited.store(value, Ordering::Relaxed);
        // SAFETY: a plain query.
        if unsafe { self.tiles_fence.GetCompletedValue() } >= value {
            return;
        }
        // SAFETY: our queue and a fence of ours, at a value whose signal is
        // on the graphics queue.
        if let Err(e) = unsafe { self.copy_queue.Wait(&self.tiles_fence, value) } {
            fail(format_args!(
                "the copy queue could not be told to wait for the tile mappings ({e})"
            ));
        }
        crate::pieces::copies_waited();
    }

    /// The uploads sent from here on go behind the last flight of each host
    /// queue that `writes` a buffer of theirs (D3D12 takes one queue writing a
    /// buffer at a time, whichever bytes: [`Host::copies_behind_queues`]).
    /// Nothing else asks for a wait: no upload writes bytes a list in the air
    /// reads ([`Host::small_send`], `crate::pieces`). Behind everything sent,
    /// every upload put the two host queues in step (the copy behind both, then
    /// both behind the copy), and the title's async compute ran beside nothing.
    /// Under the submission lock.
    fn copies_behind_writers(&self, writes: impl Fn(&Touch) -> bool) {
        for queue in [crate::queues::GRAPHICS, crate::queues::COMPUTE] {
            let last = self.flights(queue, 0, |flights, _| newest_naming(flights, 0, &writes));
            let Some(Some(value)) = last else { continue };
            COPY_WAITS[2].fetch_add(1, Ordering::Relaxed);
            // SAFETY: our queue and a host queue's fence, at a value signalled
            // on it behind a flight.
            if let Err(e) = unsafe { self.copy_queue.Wait(&self.fences[queue], value) } {
                fail(format_args!(
                    "the copy queue could not be told to wait for a writer ({e})"
                ));
            }
        }
    }

    /// The copy queue runs the pieces' uploads sent from here on behind
    /// everything sent to the host queues so far, signalled or not: a fence
    /// of its own per host queue (one for both could be reached early by the
    /// other queue), signalled now on it, and a wait on the copy queue for it. Without it the copy queue writes a large buffer of the
    /// pieces while lists of the graphics queue that write it may still run:
    /// D3D12 debug layer error 1047 (seen on an RX 7900 XT, the copy queue
    /// writing while the graphics queue's writes are in flight), a suspect of
    /// the card stops on RDNA 4 after a load, which go with host ray tracing
    /// off. No cycle: a host queue waits only for copy signals sent before
    /// this. Under the submission lock, as the sends are.
    /// `JAXE_PIECES_COPY_UNORDERED=1`: not done (as up to 14.0.7).
    fn copies_behind_queues(&self) {
        static STATE: Mutex<Option<([ID3D12Fence; 2], [u64; 2])>> = Mutex::new(None);
        static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let off = *OFF.get_or_init(|| {
            let off = std::env::var("JAXE_PIECES_COPY_UNORDERED").is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true"));
            if off {
                tracing::info!("JAXE_PIECES_COPY_UNORDERED: the pieces' uploads are not put behind the host queues' work");
            }
            off
        });
        if off {
            return;
        }
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.is_none() {
            // SAFETY: our device.
            let make = || unsafe {
                self.device
                    .CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE)
            };
            match make().and_then(|a| make().map(|b| [a, b])) {
                Ok(f) => *state = Some((f, [0; 2])),
                Err(e) => {
                    tracing::warn!(
                        "the pieces' uploads: no fence to order them behind the host queues ({e})"
                    );
                    return;
                }
            }
        }
        let Some((fences, values)) = state.as_mut() else {
            return;
        };
        for queue in [crate::queues::GRAPHICS, crate::queues::COMPUTE] {
            // The copy queue still has to wait on graphics, including all
            // compute dispatches routed there in single-queue mode.
            if queue == crate::queues::COMPUTE && crate::queues::one() {
                continue;
            }
            values[queue] += 1;
            let (fence, value) = (&fences[queue], values[queue]);
            // SAFETY: our queues and a fence of ours; the wait is for a
            // value signalled just before on a host queue.
            unsafe {
                if let Err(e) = self.queues[queue].Signal(fence, value) {
                    fail(format_args!(
                        "a host queue could not signal the pieces' fence ({e})"
                    ));
                }
                if let Err(e) = self.copy_queue.Wait(fence, value) {
                    fail(format_args!(
                        "the copy queue could not be told to wait for a host queue ({e})"
                    ));
                }
            }
            // Test (`JAXE_PIECES_COPY_CPU_WAIT=1`): the CPU waits for the
            // value too, so nothing of the host queue is in flight when the
            // copies are sent. Stalls the submission; tells whether the debug
            // layer's 1047 counts the queue's wait.
            if cpu_wait() {
                // SAFETY: our fence; a null event waits on this thread.
                unsafe {
                    if fence.GetCompletedValue() < value {
                        let _ = fence.SetEventOnCompletion(value, HANDLE::default());
                    }
                }
            }
        }
        fn cpu_wait() -> bool {
            static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *ON.get_or_init(|| {
                let on = std::env::var("JAXE_PIECES_COPY_CPU_WAIT").is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true"));
                if on {
                    tracing::info!("JAXE_PIECES_COPY_CPU_WAIT: the CPU waits for the host queues before each upload (test)");
                }
                on
            })
        }
    }

    /// The title's waits put a submission to host queue `queue` behind the
    /// flights `after` names (per host queue, [`Host::execute_late`]): the
    /// other queue's fence value its work is behind by the title's waits,
    /// this one's or an earlier one's on the same queue. What is above it
    /// on the other queue the title left unordered against this submission.
    fn title_ordered(&self, queue: usize, after: [u64; 2]) -> u64 {
        let other = after[crate::queues::other(queue)];
        self.ordered[queue]
            .fetch_max(other, Ordering::AcqRel)
            .max(other)
    }

    /// Before a graphics queue submission's lists (what they touch `g`) go
    /// to the card: behind each compute flight in the air they share
    /// something with ([`meet`]), behind every compute flight if the
    /// layer takes a texture a flight may read through a view picked from
    /// a heap to a copy layout ([`untold`]), and behind a compute flight
    /// whose copy back takes a texture to a copy layout that the lists may
    /// reach so ([`bracketed`]). `floor` is the compute queue's fence value
    /// the title's waits put them behind ([`Host::title_ordered`]).
    fn graphics_lists(&self, g: &Touch, floor: u64) {
        use crate::queues::{COMPUTE, GRAPHICS};
        let Some((shared, untold)) = self.flights(COMPUTE, floor, |flights, waited| {
            across(GRAPHICS, g, flights, waited, floor)
        }) else {
            return;
        };
        // The same monotonically increasing compute fence covers both
        // dependencies. No graphics work is issued between these waits.
        if crate::gpu_cost::schedule() && crate::queues::hw_compute()
            && let Some((latest, found)) = untold
            && combined_dependency(shared, latest)
        {
            let waited = self.order(GRAPHICS, latest, crate::queues::WHY_UNTOLD);
            crate::queues::untold_textures(GRAPHICS, found, waited);
            crate::gpu_cost::WAITS.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.order(GRAPHICS, shared, crate::queues::WHY_SHARED);
        if let Some((latest, found)) = untold {
            let waited = self.order(GRAPHICS, latest, crate::queues::WHY_UNTOLD);
            crate::queues::untold_textures(GRAPHICS, found, waited);
        }
    }

    /// Before a compute queue submission's lists (what they touch `c`) go
    /// to the card: behind what they need of the graphics queue, and no
    /// more. One wait, for the furthest of
    /// - `title`, the graphics queue's fence value behind the list that
    ///   ends at the bottom-of-pipe write that met the title's value waits
    ///   before them (the flight's own if the write did not end its list);
    /// - with `setup` (a title list with a wait for earlier work), all sent
    ///   to the graphics queue so far;
    /// - the layer's last sends ([`Host::sends_signal`]): its own, or an
    ///   earlier submission's;
    /// - each graphics flight in the air they share something with
    ///   ([`meet`]), every one if the layer takes a texture a flight may
    ///   read through a view picked from a heap to a copy layout
    ///   ([`untold`]), and one whose copy back takes a texture to a copy
    ///   layout that the lists may reach so ([`bracketed`]);
    ///
    /// counted for the reason that asked the furthest (the title's first on
    /// a tie, then a setup list's, the sends', what both touch). `floor` is
    /// the graphics queue's fence value the title's waits put them behind
    /// ([`Host::title_ordered`]).
    fn compute_lists(&self, c: &Touch, title: u64, floor: u64, setup: bool) {
        use crate::queues::{COMPUTE, GRAPHICS};
        let mut need = (title, crate::queues::WHY_TITLE);
        let mut raise = |value: u64, why: usize| {
            if value > need.0 {
                need = (value, why);
            }
        };
        if setup {
            raise(
                self.signalled[GRAPHICS].load(Ordering::Acquire),
                crate::queues::WHY_SETUP,
            );
        }
        raise(
            self.sends_at.load(Ordering::Acquire),
            crate::queues::WHY_SEND,
        );
        let mut found = [0; 2];
        if let Some((shared, untold)) = self.flights(GRAPHICS, floor, |flights, waited| {
            across(COMPUTE, c, flights, waited, floor)
        }) {
            raise(shared, crate::queues::WHY_SHARED);
            if let Some((latest, textures)) = untold {
                raise(latest, crate::queues::WHY_UNTOLD);
                found = textures;
            }
        }
        let (value, why) = need;
        let waited = self.order(COMPUTE, value, why) && why == crate::queues::WHY_UNTOLD;
        if found != [0; 2] {
            crate::queues::untold_textures(COMPUTE, found, waited);
        }
    }

    /// A compute queue submission's lists go behind the relay's last fetch
    /// of card copies' pieces on the graphics queue ([`RELAY_FETCH`]), if
    /// the card has not run it: a wait on the relay's own fence. Called
    /// with [`QUEUE_ORDER`] held up to the lists' `ExecuteCommandLists`, so
    /// that a fetch is either behind them (it waits for every compute flight
    /// sent before it) or ahead of them. (Not in the card's clock's waits:
    /// the compute queue counts as running while it stands there.)
    fn behind_fetch(&self) {
        let mark = {
            let mut mark = RELAY_FETCH.lock().unwrap_or_else(|e| e.into_inner());
            match mark.as_mut() {
                Some(m) if m.told < m.value => {
                    m.told = m.value;
                    Some((m.fence.clone(), m.value))
                }
                _ => None,
            }
        };
        let Some((fence, value)) = mark else { return };
        // SAFETY: a plain query.
        if unsafe { fence.GetCompletedValue() } >= value {
            return;
        }
        // SAFETY: our queue and the relay's fence, at a value whose signal
        // is on the graphics queue.
        if let Err(e) = unsafe { self.queues[crate::queues::COMPUTE].Wait(&fence, value) } {
            fail(format_args!(
                "the compute queue could not be told to wait for the relay's fetch ({e})"
            ));
        }
        crate::queues::waited(crate::queues::COMPUTE, crate::queues::WHY_FETCH);
        crate::cardzones::behind(crate::queues::COMPUTE, crate::cardzones::WAIT_FETCH);
    }

    /// A queue's submission with [`late`]: the host lists `lists`, taken
    /// from the title's, go to the card in `order` on host queue `queue`
    /// (`crate::queues`), behind the flights whose fence values `after`
    /// names per host queue (the title's value waits before them met by
    /// those flights' bottom-of-pipe writes), and are not waited for.
    /// They join the line of flights and are settled, with the others in
    /// the air, at the next point where what they do can be observed
    /// ([`late`] lists those points); their host lists are reset and kept
    /// for reuse then, as a queue does for the lists it ran.
    pub(crate) fn execute_late(
        &self,
        lists: Vec<crate::list::Detached>,
        order: Vec<usize>,
        queue: usize,
        after: [u64; 2],
    ) {
        if order.is_empty() {
            crate::list::recycle(lists, &order);
            return;
        }
        // The profiler's zones of what is done here around the submission.
        let _zones = crate::submitzones::enter(crate::submitzones::Place::Join);
        late_threads();
        let sent = {
            let runs: Vec<&HostList> = order.iter().map(|&i| lists[i].host()).collect();
            // Every detached list occurs at least once in `order`; any extra
            // entry reuses the same native recording within this call.
            self.submit(&runs, true, false, queue, after, order.len() == lists.len())
        };
        let Some((submitted, sent)) = sent else {
            // (Not reached: a submission sent ahead always comes back.)
            crate::list::recycle(lists, &order);
            return;
        };
        let most = {
            let mut line = line();
            let Line {
                line: items,
                written,
                by_copy,
                lists: flying,
                ..
            } = &mut *line;
            join_ranges(
                written,
                sent.back
                    .iter()
                    .flat_map(|(_, ranges)| ranges.iter().copied())
                    .chain(sent.backs.iter().copied())
                    .chain(closed_in_line(&sent.closed).map(|(_, a, b)| (a, b))),
            );
            join_copy_ranges(
                by_copy,
                sent.back
                    .iter()
                    .flat_map(|(shadow, ranges)| {
                        let owner = std::sync::Arc::as_ptr(shadow) as usize;
                        ranges.iter().map(move |&(a, b)| (owner, a, b))
                    })
                    .chain(sent.backs.iter().map(|&(a, b)| (0, a, b)))
                    .chain(closed_in_line(&sent.closed)),
            );
            in_air_changed(written, by_copy);
            *flying += order.len();
            items.push(Late::Run(Flight {
                number: sent.number,
                queue: sent.queue,
                fence: sent.fence,
                lists,
                order,
                card: sent.card,
                back: sent.back,
                closed: sent.closed,
                backs: sent.backs,
                touch: sent.touch,
                layers: sent.layers,
                sent_at: sent.sent_at,
            }));
            items.extend(
                sent.writes
                    .into_iter()
                    .map(|(at, what, bytes, mark)| Late::Write(at, what, bytes, mark)),
            );
            *flying >= LATE_MOST
        };
        LATE_STATS[0].fetch_add(1, Ordering::Relaxed);
        RELAY_MOVED.notify_one();
        crate::submitzones::to(crate::submitzones::Place::Most);
        if most {
            // Until there are fewer, not until there are none.
            relay_wait(WHY_MOST, |line| line.lists < LATE_MOST);
        }
        // (The lists of landed flights are reset by the lander, which each
        // landing wakes: not here, on the thread the frame waits for, nor
        // on the relay, whose landings every settle waits for.)
        drop(submitted);
    }

    /// Runs `list`, a closed list of frame generation's
    /// (`crate::dlssfg`), on the graphics queue, behind everything sent to
    /// it so far, and signals `fence` with `value` behind it. The list
    /// reads the texture the title presents and textures of the caller's
    /// own, and writes those and the swap chain's buffer: nothing a flight
    /// lands, so it is no flight and nothing settles for it.
    pub(crate) fn run_own(
        &self,
        list: &ID3D12GraphicsCommandList,
        fence: &ID3D12Fence,
        value: u64,
    ) -> windows::core::Result<()> {
        // SAFETY: a closed list, our queue and the caller's fence.
        unsafe {
            crate::paging::execute(&self.queues[crate::queues::GRAPHICS], &[Some(list.cast()?)]);
            self.queues[crate::queues::GRAPHICS].Signal(fence, value)?;
        }
        self.card_sent(crate::queues::GRAPHICS);
        Ok(())
    }

    /// Sends `list`, a closed list of ours (the present's copy), as a
    /// flight ([`late`]): not waited for, settled with the
    /// others. The caller keeps the list and does not reset it before the
    /// submission whose number comes back has finished ([`FINISHED`]); 0 if
    /// it ran and was waited for after all.
    fn execute_own(&self, list: &HostList) -> u64 {
        late_threads();
        let Some((submitted, sent)) =
            self.submit(&[list], true, true, crate::queues::GRAPHICS, [0; 2], false)
        else {
            return 0;
        };
        let number = sent.number;
        {
            let mut line = line();
            let Line {
                line: items,
                written,
                by_copy,
                lists: flying,
                ..
            } = &mut *line;
            join_ranges(
                written,
                sent.back
                    .iter()
                    .flat_map(|(_, ranges)| ranges.iter().copied())
                    .chain(sent.backs.iter().copied())
                    .chain(closed_in_line(&sent.closed).map(|(_, a, b)| (a, b))),
            );
            join_copy_ranges(
                by_copy,
                sent.back
                    .iter()
                    .flat_map(|(shadow, ranges)| {
                        let owner = std::sync::Arc::as_ptr(shadow) as usize;
                        ranges.iter().map(move |&(a, b)| (owner, a, b))
                    })
                    .chain(sent.backs.iter().map(|&(a, b)| (0, a, b)))
                    .chain(closed_in_line(&sent.closed)),
            );
            in_air_changed(written, by_copy);
            *flying += 1;
            items.push(Late::Run(Flight {
                number,
                queue: sent.queue,
                fence: sent.fence,
                lists: Vec::new(),
                order: Vec::new(),
                card: sent.card,
                back: sent.back,
                closed: sent.closed,
                backs: sent.backs,
                touch: sent.touch,
                layers: sent.layers,
                sent_at: sent.sent_at,
            }));
            items.extend(
                sent.writes
                    .into_iter()
                    .map(|(at, what, bytes, mark)| Late::Write(at, what, bytes, mark)),
            );
        }
        LATE_STATS[0].fetch_add(1, Ordering::Relaxed);
        RELAY_MOVED.notify_one();
        drop(submitted);
        number
    }

    /// Waits until the thread that lands flights ([`relay_worker`]) has
    /// landed everything in the air ([`late`]) and nothing is being landed.
    /// Every point that settled the flights comes here, so each still sees
    /// title memory, fences and bottom-of-pipe values as after a settle.
    /// `submitted` is the submission lock's value (held by the caller; the
    /// landing thread never takes it); `why` one of the `WHY_` places.
    /// Nothing happens if nothing flies.
    fn settle(&self, _submitted: &mut [u64; 2], why: usize) {
        if !late() {
            return;
        }
        let _zone = jaxe_tracy::zone!("settle: every flight landed", "why {why}");
        let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::RelayWait);
        relay_wait(why, |line| line.line.is_empty() && !line.settling);
    }

    /// [`Host::execute`], or with `late` the first half of
    /// [`Host::execute_late`]: the lists are prepared and sent to host
    /// queue `queue` (the graphics queue without `late`), behind the flights
    /// `after` names, and what is to be done once they have run comes back
    /// with the submission lock still held.
    fn submit<'a>(
        &'a self,
        runs: &[&HostList],
        late: bool,
        own: bool,
        queue: usize,
        after: [u64; 2],
        unique: bool,
    ) -> Option<(std::sync::MutexGuard<'a, [u64; 2]>, Sent)> {
        if !own && !runs.is_empty() && crate::stream_work::frame_gate() {
            frame_schedule::first_submission();
        }
        let queue = if late { queue } else { crate::queues::GRAPHICS };
        let _layer_sends = LayerSendScope::new(
            coalesce_layer() && queue == crate::queues::GRAPHICS,
        );
        sendprep::begin();
        // Diagnostics, with the fed heap's check: the lists' host queue,
        // for its lines (`crate::heapfeed::Reads::check`).
        #[cfg(feature = "diagnostics")]
        let _fed = crate::heapfeed::Submitting::to(queue);
        // The profiler's zones of the stages from here to the return.
        let _zones = crate::submitzones::submission();
        #[cfg(feature = "diagnostics")]
        let called = std::time::Instant::now();
        #[cfg(feature = "diagnostics")]
        crate::copystat::submission_begins();
        // Diagnostics: the phases of the submission (`crate::vmcalls`).
        let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::Begin);
        // One submission at a time from preparation to copy-back: snapshots
        // and the ranges shaders write are per host copy, not per submission.
        let mut submitted = self.submitted.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(feature = "diagnostics")]
        let locked = std::time::Instant::now();
        crate::submitzones::to(crate::submitzones::Place::Plan);
        let was_working = working(true);
        submitting(1, runs.len());
        // Flights in the air ([`late`]): a submission that is waited for
        // settles them first, one sent ahead only if preparing it reads
        // what they write.
        if late {
            plan_card_order(runs);
        } else {
            PLANNED.with(|p| p.borrow_mut().clear());
        }
        crate::submitzones::to(crate::submitzones::Place::Blocked);
        if !late {
            self.settle(&mut submitted, WHY_SYNC);
        } else if let Some(why) = late_blocked(runs) {
            sendprep::blocked();
            if why == WHY_READ {
                #[cfg(feature = "diagnostics")]
                let read_settle = ReadSettle::begin(runs);
                // Only until the flights that may write what is read have
                // landed: their copy-back's end, not the card's other work.
                relay_wait(why, |line| {
                    blocked_by(&line.written, &line.by_copy, runs, false).is_none()
                });
                #[cfg(feature = "diagnostics")]
                read_settle.end();
            } else {
                self.settle(&mut submitted, why);
            }
        }
        crate::submitzones::to(crate::submitzones::Place::Sweep);
        tick();
        crate::cardmem::auto::tick(COARSE_MS.load(Ordering::Relaxed));
        let behind = late && flying();
        // Before this submission counts as started: what the sweep lets go
        // of is named by no list, and nothing runs now (behind flights the
        // sweep waits for a submission that finds none in the air: there is
        // one at every present).
        static SWEPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        if !behind {
            sweep();
            reclaim_pool_views();
            SWEPT.store(now_ms(), Ordering::Relaxed);
        } else if now_ms() > SWEPT.load(Ordering::Relaxed) + sweep_settle_ms() {
            // With the present sent ahead nothing else brings a moment
            // with nothing in the air: one is made for the sweep.
            #[cfg(feature = "diagnostics")]
            let waiting = std::time::Instant::now();
            self.settle(&mut submitted, WHY_SYNC);
            #[cfg(feature = "diagnostics")]
            {
                READ_SETTLES[6].fetch_add(1, Ordering::Relaxed);
                READ_SETTLES[7].fetch_add(waiting.elapsed().as_micros() as u64, Ordering::Relaxed);
            }
            sweep();
            SWEPT.store(now_ms(), Ordering::Relaxed);
        } else {
            crate::pipeline::save_lists_soon();
        }
        crate::submitzones::to(crate::submitzones::Place::Begin);
        #[cfg(feature = "bench")]
        let begin = std::time::Instant::now();
        let behind = late && flying();
        // The slots that waited for a texture's host copy, before the
        // lists that may read them run.
        crate::descriptor::make_waiting();
        #[cfg(feature = "bench")]
        let descriptors = std::time::Instant::now();
        // The title's freed view slots whose lists have finished go back to its pool.
        crate::slotfree::send();
        #[cfg(feature = "bench")]
        let slots = std::time::Instant::now();
        let this_submission = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
        if dred_on() {
            for list in runs {
                remember_markers(list, this_submission);
            }
        }
        // The graphics queue's work of this submission (its sends, and its
        // lists if they run there) goes behind a compute flight the title's
        // value waits before it wait for. Otherwise it waits for compute
        // flights only where a send or the lists touch what they touch
        // ([`Host::graphics_send`], [`Host::graphics_lists`]). Compute
        // lists go behind the graphics queue's work they need, and no more
        // ([`Host::compute_lists`]).
        if queue == crate::queues::GRAPHICS {
            self.order(
                crate::queues::GRAPHICS,
                after[crate::queues::COMPUTE],
                crate::queues::WHY_TITLE,
            );
        }
        let floor = self.title_ordered(queue, after);
        crate::queues::submitted(queue);
        // A title list with a wait for earlier work (its setup lists): the
        // submission goes behind everything submitted before it on both
        // host queues (on the compute queue at [`Host::compute_lists`]); on
        // its own queue the wait is the list's, recorded anew where the
        // list was submitted before with no reset ([`Host::sync_list`]).
        let setup = runs.iter().any(|r| r.repeat().syncs);
        for r in runs {
            let repeat = r.repeat();
            if repeat.again {
                crate::queues::repeated(queue, repeat.syncs, repeat.worked);
            }
        }
        if setup && queue == crate::queues::GRAPHICS {
            self.order(
                crate::queues::GRAPHICS,
                submitted[crate::queues::COMPUTE],
                crate::queues::WHY_SETUP,
            );
        }
        // Uploads into title texture objects at the title's events
        // (`crate::texevents`, the video planes): on the queue ahead of
        // every list of this submission.
        #[cfg(feature = "bench")]
        let ordered = std::time::Instant::now();
        self.object_send(this_submission);
        #[cfg(feature = "bench")]
        let objects = std::time::Instant::now();
        // The ranges shaders write are counted for it (with the relay).
        crate::shadow::preparing(this_submission);
        let started = std::time::Instant::now();
        #[cfg(feature = "diagnostics")]
        let (lock, before) = (
            (locked - called).as_micros() as u64,
            (started - locked).as_micros() as u64,
        );
        #[cfg(feature = "diagnostics")]
        crate::copystat::add(crate::copystat::C::Submissions, 1);
        let mut lists: Vec<Option<ID3D12CommandList>> = Vec::with_capacity(2 * runs.len());
        // Where each run's lists start in `lists`.
        let mut firsts = Vec::with_capacity(runs.len());
        thread_local! {
            static BATCH_SCRATCH: std::cell::RefCell<Batch> = std::cell::RefCell::new(Batch::default());
        }
        let mut batch = BATCH_SCRATCH.with_borrow_mut(std::mem::take);
        batch.index.clear();
        batch.refreshes.clear();
        // The time a settle of flights takes inside this preparing: the
        // wait for the card and the copy-back have their own places on the
        // frame line (one run showed them twice, "preparing" 250 ms for 135).
        let mut settled = std::time::Duration::ZERO;
        // Split slow Begin intervals without per-submit logging in ordinary builds.
        #[cfg(feature = "bench")]
        {
            let ready = std::time::Instant::now();
            if (ready - begin).as_millis() >= 5 {
                tracing::info!(
                    submission = this_submission,
                    queue,
                    total_us = (ready - begin).as_micros() as u64,
                    descriptors_us = (descriptors - begin).as_micros() as u64,
                    slots_us = (slots - descriptors).as_micros() as u64,
                    ordering_us = (ordered - slots).as_micros() as u64,
                    objects_us = (objects - ordered).as_micros() as u64,
                    shadow_us = (started - objects).as_micros() as u64,
                    scratch_us = (ready - started).as_micros() as u64,
                    "slow submission begin"
                );
            }
        }
        crate::submitzones::to(crate::submitzones::Place::AskOnce);
        crate::vmcalls::set(crate::vmcalls::Phase::AskOnce);
        // One write-watch asking for everything the submission refreshes
        // (`crate::watch::ask_once`): per copy, the span of its refreshed
        // ranges.
        ASK_SCRATCH.with(|ask_cell| {
            let (spans, ranges) = &mut *ask_cell.borrow_mut();
            spans.clear();
            ranges.clear();
            let mut add_span =
                |shadow: &std::sync::Arc<crate::shadow::Shadow>, a: usize, b: usize| {
                    let span = spans
                        .entry(std::sync::Arc::as_ptr(shadow) as usize)
                        .or_insert((a, b));
                    *span = (span.0.min(a), span.1.max(b));
                };
            for list in runs {
                for step in &list.deferred().copies {
                    if let Step::Refresh(shadow, address, len, _) = step
                        && !shadow.unwatched()
                    {
                        add_span(shadow, *address, *address + *len);
                    }
                }
            }
            // The sources of steps done on the card ([`copy_late`],
            // [`refresh_late`]): whether the title wrote them under the
            // flights' writes is told by this asking.
            PLANNED.with(|p| {
                let p = p.borrow();
                if p.is_empty() {
                    return;
                }
                for planned in p.values() {
                    match planned {
                        Planned::Copy(source, _, src, len, _) => {
                            if !source.unwatched() {
                                add_span(source, *src, *src + *len);
                            }
                        }
                        Planned::Refresh(pieces) => {
                            for (shadow, a, b) in pieces {
                                if !shadow.unwatched() {
                                    add_span(shadow, *a, *b);
                                }
                            }
                        }
                        Planned::Fill(shadow, _, _, _, _, from, to) => {
                            if !shadow.unwatched() {
                                add_span(shadow, *from, *to);
                            }
                        }
                        Planned::Wait(..) => {}
                    }
                }
            });
            ranges.extend(spans.values().copied());
            crate::watch::ask_once(ranges);
            // Steps planned for the card whose source the title wrote under
            // the flights' writes: off the plan, and if that blocks the
            // submission now, the wait it would have had before its steps
            // (only for the flights that write what it reads), and the
            // asking again (the landing wrote title memory).
            if late && recheck_plan() && late_blocked(runs) == Some(WHY_READ) {
                sendprep::blocked();
                let settling = std::time::Instant::now();
                {
                    let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::RelayWait);
                    relay_wait(WHY_READ, |line| {
                        blocked_by(&line.written, &line.by_copy, runs, false).is_none()
                    });
                }
                let waited = settling.elapsed();
                CARD_ORDER[7].fetch_add(waited.as_micros() as u64, Ordering::Relaxed);
                settled += waited;
                crate::watch::ask_once(ranges);
            }
            // Behind flights: the title wrote memory that a flight's shaders
            // may write too, and this submission refreshes it. The flights
            // are settled, and the asking made again: the copy-back wrote
            // title memory, which other copies of it must see.
            if behind && stale_under_flights(runs) {
                sendprep::blocked();
                let settling = std::time::Instant::now();
                self.settle(&mut submitted, WHY_STALE);
                settled += settling.elapsed();
                crate::watch::ask_once(ranges);
            }
        });
        crate::vmcalls::set(crate::vmcalls::Phase::Refresh);
        let mut noted = PreludeNotes::default();
        // Where groups of `lists` end ([`Host::send_groups`]), and per run
        // the group its list is in.
        let mut ends: Vec<usize> = Vec::new();
        let mut groups_of: Vec<usize> = Vec::with_capacity(runs.len());
        let mut waits: Vec<(usize, usize)> = Vec::new();
        let skip_empty = !own && self.skip_empty_lists();
        let mut omitted = 0;
        let fold_barriers = !own
            && !dred_on()
            && match folding() {
                Folding::Off => false,
                Folding::Full => true,
                Folding::Compatible => has_foldable_boundary(runs),
            };
        #[cfg(feature = "diagnostics")]
        let fold_barriers = fold_barriers
            && !(!late && timing())
            && crate::capture::folder().is_none()
            && !crate::passrec::on();
        let mut prelude: Vec<PreludeWork<CardFill>> = Vec::new();
        let mut prelude_kind = if queue == crate::queues::COMPUTE && crate::queues::hw_compute() {
            crate::allocators::COMPUTE
        } else {
            crate::allocators::DIRECT
        };
        // An unknown reader consumes everything. Avoid collecting IDs for
        // earlier lists when a later draw already rules out deferral.
        let mut readers = (late
            && !own
            && crate::stream_work::copy_waits()
            && runs.iter().all(|l| {
                matches!(
                    l.gpu_work.load(Ordering::Relaxed),
                    GPU_TITLE_EMPTY | GPU_BARRIERS
                )
            }))
        .then(Vec::new);
        let mut title_tail: Option<&HostList> = None;
        // Copies of what the title reads by raw address (`crate::copyback`)
        // run right behind the last list that wrote any of it: behind the
        // submission's last list the card would wait for their bytes to
        // reach the PC's memory with nothing else to run.
        let mut backs_behind = (late && !own && !fold_barriers)
            .then(|| crate::copyback::last_writer(runs))
            .flatten()
            .filter(|&i| i + 1 < runs.len());
        let backs_early = backs_behind.is_some();
        for (i, list) in runs.iter().enumerate() {
            crate::submitzones::to(crate::submitzones::Place::Steps);
            // Fills of this list to be done on the CPU once the flights
            // that write their bytes have landed ([`fill_late`]): waited
            // for here, with no list's steps under way.
            waits.clear();
            PLANNED.with(|p| {
                let p = p.borrow();
                if p.is_empty() {
                    return;
                }
                waits.extend(p.values().filter_map(|v| match v {
                    &Planned::Wait(l, a, b) if l == i => Some((a, b)),
                    _ => None,
                }));
            });
            if !waits.is_empty() {
                let met = |line: &Line| waits.iter().any(|&(a, b)| touches(&line.written, a, b));
                if met(&line()) {
                    sendprep::blocked();
                    let waiting = std::time::Instant::now();
                    {
                        let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::RelayWait);
                        relay_wait(WHY_READ, |line| !met(line));
                    }
                    let waited = waiting.elapsed();
                    FILL_LATE[1].fetch_add(1, Ordering::Relaxed);
                    FILL_LATE[2].fetch_add(waited.as_micros() as u64, Ordering::Relaxed);
                    settled += waited;
                }
            }
            PLANNED.with(|p| list.run_deferred(&mut batch, &p.borrow(), queue, this_submission, i));
            sendprep::prepared();
            crate::submitzones::to(crate::submitzones::Place::Preludes);
            firsts.push(lists.len());
            let repeat = list.repeat();
            let write_mark = late && list.ends_at_write();
            if readers.is_some() {
                match list.gpu_work.load(Ordering::Relaxed) {
                    GPU_TITLE_EMPTY => {}
                    GPU_BARRIERS if !list.released() => {
                        // Automatic folding often keeps the original list.
                        // Its textures still consume pending copies.
                        if !fold_barriers && let Some(ids) = &mut readers {
                            let batches = list
                                .barrier_batches
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            ids.extend(batches.iter().flat_map(crate::barriers::Batch::resources));
                        }
                    }
                    _ => readers = None,
                }
            }
            // Only omit the native list. Keep the run, its preludes, fence
            // group, lifetime and retirement even if every list is empty.
            let empty = skip_empty && list.can_skip_empty(repeat, write_mark);
            omitted += u64::from(empty);
            if fold_barriers {
                if !prelude.is_empty() && prelude_kind != list.kind {
                    let tail = title_tail.take();
                    self.flush_prelude(prelude_kind, this_submission, &mut prelude, tail, &mut lists);
                    if let Some(title) = tail {
                        title.finish_pending_close();
                    }
                }
                prelude_kind = list.kind;
                let repeat_sync = repeat.again && repeat.syncs;
                queue_prelude(&mut prelude, repeat_sync, list.prelude_fills(&mut noted));
                let released = list.released();
                let folded = list.fold_barriers(!released, unique);
                let send_title_list = !released && !empty && folded.is_none();
                if let Some(batches) = folded {
                    if let Some(ids) = &mut readers {
                        ids.extend(batches.iter().flat_map(crate::barriers::Batch::resources));
                    }
                    list.layouts_submitted();
                    if group_barrier_lists() {
                        GROUPED_INPUT.fetch_add(1, Ordering::Relaxed);
                    }
                    queue_barriers(&mut prelude, batches);
                }
                if send_title_list || write_mark {
                    let tail = title_tail.take();
                    self.flush_prelude(list.kind, this_submission, &mut prelude, tail, &mut lists);
                    if let Some(title) = tail {
                        title.finish_pending_close();
                    }
                }
                crate::cardzones::layers_before(i, queue);
                if !send_title_list {
                    list.finish_pending_close();
                    crate::allocators::skipped();
                } else {
                    #[cfg(feature = "diagnostics")]
                    if list.untouched() {
                        crate::allocators::sent_untouched();
                    }
                    list.layouts_submitted();
                    lists.push(list.list.cast().ok());
                    crate::hudless::submitted(list.take_hudless());
                }
                if send_title_list
                    && can_append_prelude(unique, write_mark)
                    && list.pending_close()
                {
                    title_tail = Some(*list);
                } else {
                    list.finish_pending_close();
                }
            } else {
                list.finish_pending_close();
                if repeat.again
                    && repeat.syncs
                    && let Some(sync) = self.sync_list(this_submission, list.kind)
                {
                    lists.push(Some(sync));
                }
                if let Some(prelude) = list.prelude(&mut noted) {
                    lists.push(Some(prelude));
                }
                crate::cardzones::layers_before(i, queue);
                // A list given back with nothing recorded since (that of a
                // title list submitted again with no reset) is not run: its
                // allocator may have been reset since.
                if list.released() || empty {
                    crate::allocators::skipped();
                } else {
                    #[cfg(feature = "diagnostics")]
                    if list.untouched() {
                        crate::allocators::sent_untouched();
                    }
                    // Its title barriers run, in this order: the layouts they
                    // leave are the textures' from here.
                    list.layouts_submitted();
                    lists.push(list.list.cast().ok());
                    // Frame generation's colour without the interface: a copy this list recorded
                    // before the title's interface composite is the frame's (`crate::hudless`).
                    crate::hudless::submitted(list.take_hudless());
                }
            }
            // A list that ends at a bottom-of-pipe value write a queue may
            // wait for ends a group: the fence is signalled behind it, and
            // the write counts from there, not from the end of the flight.
            groups_of.push(ends.len());
            if write_mark {
                ends.push(lists.len());
            }
            if backs_behind == Some(i) {
                backs_behind = None;
                lists.extend(
                    crate::copyback::behind(self, &runs[..=i], this_submission, &mut noted.moves)
                        .map(Some),
                );
                crate::cardzones::layers_before(i + 1, queue);
            }
        }
        if omitted != 0 {
            crate::allocators::skipped_empty(omitted);
        }
        if fold_barriers {
            let tail = title_tail.take();
            self.flush_prelude(prelude_kind, this_submission, &mut prelude, tail, &mut lists);
            if let Some(title) = tail {
                title.finish_pending_close();
            }
            crate::cardzones::layers_before(runs.len(), queue);
        }
        // Copies of the textures the title reads by raw address
        // (`crate::copyback`), behind the lists that wrote them; every
        // host texture's layouts are as the lists leave them.
        if !own && !backs_early {
            if let Some(behind) =
                crate::copyback::behind(self, runs, this_submission, &mut noted.moves)
            {
                lists.push(Some(behind));
            }
        }
        crate::submitzones::to(crate::submitzones::Place::Flush);
        batch.flush();
        BATCH_SCRATCH.with_borrow_mut(|slot| *slot = batch);
        crate::submitzones::to(crate::submitzones::Place::Snapshots);
        crate::watch::ask_once_end();
        crate::vmcalls::set(crate::vmcalls::Phase::Snapshot);
        // The snapshots of the ranges shaders may write, left for now
        // (`crate::shadow::take_snapshots`): the refreshes are done, the
        // lists have not gone to the card.
        {
            #[cfg(feature = "diagnostics")]
            let snapshots = std::time::Instant::now();
            crate::shadow::take_snapshots();
            #[cfg(feature = "diagnostics")]
            crate::copystat::add(
                crate::copystat::C::SnapshotUs,
                snapshots.elapsed().as_micros() as u64,
            );
        }
        crate::vmcalls::set(crate::vmcalls::Phase::CardBefore);
        // Copies in the card's memory: what changed on their CPU side goes
        // up ahead of the lists, and a compare of what the shaders may
        // write follows them in the same submission.
        let flown = late;
        if flown && self.card_results_low() {
            sendprep::blocked();
            let settling = std::time::Instant::now();
            self.settle(&mut submitted, WHY_MOST);
            settled += settling.elapsed();
        }
        // The pieces' uploads (`crate::pieces`): ahead of everything of
        // this submission.
        crate::submitzones::to(crate::submitzones::Place::PiecesSend);
        self.pieces_send(this_submission);
        // Textures of the title's events (`crate::texevents`): their copies
        // ahead of this submission's lists, then the slots the events wrote.
        crate::submitzones::to(crate::submitzones::Place::TextureSend);
        self.texture_send(this_submission, readers.as_deref());
        // Buffer objects (`crate::bufobj`, diagnostics): the lists that used
        // one while a write lock on it was open, against the lock now; and
        // the check's sweep, once a frame.
        // An object a list used under an open write lock: the title wrote
        // the bytes the list reads before it recorded the use, and the
        // close that would send them up has not come or comes later. Its
        // bytes as they are now go up ahead of this submission, as the
        // console's GPU reads them when the list runs.
        // Each object goes up once a submission however many of its lists used it: every
        // upload lands ahead of all of them and reads the same title memory.
        if draw_fast() {
            thread_local! {
                static SENT_OBJECTS: std::cell::RefCell<FastSet<usize>> =
                    std::cell::RefCell::new(FastSet::default());
            }
            SENT_OBJECTS.with_borrow_mut(|sent_objects| {
                sent_objects.clear();
                for l in runs.iter() {
                    #[cfg(feature = "diagnostics")]
                    crate::barriers::submitted(l);
                    let used = l.take_open_uses();
                    for object in used.iter().filter(|o| o.in_class()) {
                        if !sent_objects.insert(std::sync::Arc::as_ptr(object) as usize) {
                            continue;
                        }
                        crate::bufobj::lock_event(object);
                        if matches!(
                            crate::shadow::object_written(object),
                            crate::bufobj::Closed::Sent
                        ) {
                            crate::bufobj::sent_at_submission(object.len as u64);
                        }
                    }
                    #[cfg(feature = "diagnostics")]
                    if !used.is_empty() {
                        crate::bufobj::submitting(used);
                    }
                }
                sent_objects.clear();
            });
        } else {
            let mut sent_objects = std::collections::HashSet::new();
            for l in runs.iter() {
                // Diagnostics: the list's uses of textures against the title's
                // barriers, in the order of submission.
                #[cfg(feature = "diagnostics")]
                crate::barriers::submitted(l);
                let used = l.take_open_uses();
                for object in used.iter().filter(|o| o.in_class()) {
                    if !sent_objects.insert(std::sync::Arc::as_ptr(object)) {
                        continue;
                    }
                    crate::bufobj::lock_event(object);
                    if matches!(
                        crate::shadow::object_written(object),
                        crate::bufobj::Closed::Sent
                    ) {
                        crate::bufobj::sent_at_submission(object.len as u64);
                    }
                }
                #[cfg(feature = "diagnostics")]
                if !used.is_empty() {
                    crate::bufobj::submitting(used);
                }
            }
        }
        #[cfg(feature = "diagnostics")]
        crate::bufobj::check::sweep();
        #[cfg(feature = "diagnostics")]
        crate::shadow::objdirect_check_sweep();
        // Taken buffers' and buffer objects' bytes
        // (`crate::shadow::owned_sends`): up ahead of everything.
        crate::submitzones::to(crate::submitzones::Place::SmallSend);
        let ts0 = std::time::Instant::now();
        let pending = if crate::shadow::owned_sends_waiting() {
            self.small_send(this_submission)
        } else {
            Vec::new()
        };
        SMALL_PARTS[0].fetch_add(ts0.elapsed().as_micros() as u64, Ordering::Relaxed);
        // `JAXE_OBJECT_DIRECT=1`: past the last take of queued object uploads,
        // cut this submission so in-place direct writes decided before it drain
        // to card memory before this submission executes on the GPU.
        let mut objdirect_cut = crate::shadow::objdirect_cut(this_submission);
        // The fed heap's copies (`crate::heapfeed`), whichever threads
        // queued them: to the copy queue, and this submission's lists behind
        // them where they are sent ([`Host::behind_copies`]).
        let ts1 = std::time::Instant::now();
        for list in runs {
            crate::uploadjournal::note(3, list.id(), 0, this_submission);
        }
        if !pending.is_empty() || crate::heapfeed::queued() {
            crate::heapfeed::send(self, this_submission, &pending);
        }
        drop(pending);
        SMALL_PARTS[1].fetch_add(ts1.elapsed().as_micros() as u64, Ordering::Relaxed);
        // Tile mappings of reserved buffers (`crate::sparse`): the memory of
        // what the lists of this submission and later ones use, on the
        // graphics queue ahead of them.
        let ts2 = std::time::Instant::now();
        crate::sparse::send(self);
        SMALL_PARTS[2].fetch_add(ts2.elapsed().as_micros() as u64, Ordering::Relaxed);
        crate::submitzones::to(crate::submitzones::Place::CardBefore);
        let (card, card_order) = self.card_before(runs, flown);
        if let Some(check) = card.as_ref().and_then(|c| c.check.clone()) {
            lists.push(Some(check));
        }
        // Clear only retired copy ranges. The submission's own final fence
        // protects them, including on an independent compute queue.
        if crate::heaps::copies::waiting() && !runs.is_empty() {
            let kind = crate::queues::allocator_kind(queue);
            if let Some((lease, list)) = self.small_list_of(kind) {
                let clears = crate::heaps::copies::record(self, &list);
                // SAFETY: this thread owns the open list and its lease.
                if let Ok(cmd) = unsafe { list.Close() }.and_then(|()| list.cast()) {
                    lists.push(Some(cmd));
                    clears.submitted();
                    keep_small_of(kind, this_submission, (lease, list), Vec::new());
                }
            }
        }
        // Layer uploads precede every title list in the same queue order.
        let (layer_lists, layer_batches, only_uploads) = Self::take_layer_lists();
        let fold = late
            && fold_prefix(
                only_uploads,
                !lists.is_empty(),
                card.as_ref().is_some_and(|c| c.check.is_some()),
            );
        let layer_count = layer_lists.len();
        if layer_count != 0 {
            Self::note_layer_group(layer_batches);
            // Discard a title group end at the old last list before shifting
            // the ends. The layer's own end is retained even without a title
            // list behind it: its sends_signal is still required.
            ends.retain(|&end| end < lists.len());
            for end in &mut ends {
                *end += layer_count;
            }
            // Synchronous per-list timing includes the layer prefix in the
            // first group; every later title list's start moves by the prefix.
            for first in firsts.iter_mut().skip(1) {
                *first += layer_count;
            }
            lists.splice(0..0, layer_lists);
        }
        let mark_uploads = layer_count != 0
            && late
            && self.sends_made.swap(false, Ordering::Relaxed);
        let coalesced_signal = mark_uploads && !fold;
        if coalesced_signal {
            ends.insert(0, layer_count);
            for group in &mut groups_of {
                *group += 1;
            }
        } else if !mark_uploads {
            self.sends_signal(&mut submitted, late);
        }
        let layer_signal = coalesced_signal.then_some(layer_count);
        let prepared = std::time::Instant::now();
        // What the lists touch, kept with the flight for the other queue's
        // work while they may run; the lists behind the other queue's
        // flights they need. (Every signal of a host queue is made under the
        // submission lock: the next on `queue` is this submission's first.)
        // Only the opposite queue consults these resource ranges. A single queue (JAXE_ONE_QUEUE, backend patch)
        // keeps list completion and title fences intact.
        let from = submitted[queue] + u64::from(coalesced_signal);
        let touch = (late && !crate::queues::one())
            .then(|| Box::new(Touch::of(runs, card.as_ref(), &noted, from)));
        if let Some(t) = &touch {
            if queue == crate::queues::GRAPHICS {
                self.graphics_lists(t, floor);
            } else {
                self.compute_lists(t, after[crate::queues::GRAPHICS], floor, setup);
            }
        }
        if late {
            crate::submitzones::to(crate::submitzones::Place::Execute);
            let signalled = crate::submitzones::host(|| {
                // The compute queue's lists and the relay's fetch go to the
                // queues one at a time ([`Host::behind_fetch`]).
                let _order = (queue == crate::queues::COMPUTE).then(|| {
                    let order = QUEUE_ORDER.lock().unwrap_or_else(|e| e.into_inner());
                    self.behind_fetch();
                    order
                });
                // A title group that would end with the submission's last
                // list is the submission itself. Keep a coalesced layer end:
                // its signal orders later compute work even with no title list.
                ends.retain(|&end| end < lists.len() || Some(end) == layer_signal);
                // Behind every copy the copy queue was sent so far, whichever
                // thread queued it: the lists may read what any of them
                // copies.
                self.behind_copies(queue);
                self.send_groups(&mut submitted, queue, &lists, &ends)
            });
            self.card_sent(queue);
            objdirect_cut.fire();
            crate::submitzones::to(crate::submitzones::Place::After);
            let (marks, fence) = match signalled {
                Ok(sent) => sent,
                Err(e) => fail(format_args!(
                    "a submission sent ahead could not be followed by a signal ({e})"
                )),
            };
            if mark_uploads {
                // With a folded prefix the first title mark covers the uploads.
                // A submission without an intermediate mark uses its final fence.
                self.sends_at
                    .store(marks.first().copied().unwrap_or(fence), Ordering::Release);
            }
            drop(card_order);
            sendprep::sent(queue, fence, runs);
            let back = declared_writes(runs);
            let closed = closed_ranges(runs);
            let mut backs: Vec<(usize, usize)> = Vec::new();
            for l in runs {
                for &(_, at, [row, rows, pitch]) in &l.deferred().backs {
                    if row > 0 && rows > 0 {
                        let span = rows
                            .saturating_sub(1)
                            .saturating_mul(pitch)
                            .saturating_add(row);
                        backs.push((at, at.saturating_add(span)));
                    }
                }
            }
            // Each write counts from the signal behind its list's group.
            let mut writes = Vec::new();
            for (l, &group) in runs.iter().zip(&groups_of) {
                let mark = marks.get(group).copied().unwrap_or(fence);
                writes.extend(
                    l.deferred()
                        .writes
                        .iter()
                        .map(|&(at, what, bytes)| (at, what, bytes, mark)),
                );
            }
            SUBMISSION_US[0].fetch_add(
                (prepared - started).saturating_sub(settled).as_micros() as u64,
                Ordering::Relaxed,
            );
            submitting(0, 0);
            #[cfg(feature = "diagnostics")]
            crate::copystat::submission_ends(lock, before);
            let sent_at = crate::cardzones::sent_at();
            let sent = Sent {
                number: this_submission,
                queue,
                fence,
                card,
                back,
                closed,
                backs,
                writes,
                touch,
                layers: crate::cardzones::layers_sent(runs.len(), queue),
                sent_at,
            };
            working(was_working);
            return Some((submitted, sent));
        }
        // Diagnostics: each list on its own, timed (`JAXE_GPU_TIMING`).
        #[cfg(feature = "diagnostics")]
        let groups: Vec<&[Option<ID3D12CommandList>]> = if timing() {
            firsts
                .iter()
                .zip(firsts.iter().skip(1).chain([&lists.len()]))
                .map(|(&a, &b)| &lists[a..b])
                .collect()
        } else {
            vec![&lists[..]]
        };
        #[cfg(not(feature = "diagnostics"))]
        let groups = [&lists[..]];
        crate::submitzones::to(crate::submitzones::Place::Sync);
        submitting(2, runs.len());
        crate::vmcalls::set(crate::vmcalls::Phase::Card);
        // Behind every copy the copy queue was sent so far, as above.
        self.behind_copies(crate::queues::GRAPHICS);
        for (i, group) in groups.iter().enumerate() {
            let _zone = jaxe_tracy::zone!("synchronous submission: run and wait");
            let started = std::time::Instant::now();
            // SAFETY: closed lists; the fence and event are ours.
            unsafe {
                let waited = self
                    .send_lists(&mut submitted, crate::queues::GRAPHICS, group)
                    .and_then(|value| {
                        self.card_sent(crate::queues::GRAPHICS);
                        self.fences[crate::queues::GRAPHICS].SetEventOnCompletion(value, self.event)
                    });
                match waited {
                    Ok(()) => {
                        working(false);
                        #[cfg(feature = "diagnostics")]
                        let _waiting =
                            crate::submitzones::within(crate::submitzones::Kind::Landings);
                        // A submission the card has not finished in 5 s is
                        // named with what it holds, then waited for as
                        // before: a title that waits on it gives up
                        // (the title's watchdog after about 30 s)
                        // and nothing said which lists were on the card.
                        #[cfg(feature = "diagnostics")]
                        if WaitForSingleObject(self.event, 5000)
                            == windows::Win32::Foundation::WAIT_TIMEOUT
                        {
                            let held = if timing() { &runs[i..=i] } else { &runs[..] };
                            tracing::warn!(
                                lists = held.len(),
                                submission = this_submission,
                                "host submission: not finished after 5 s; its lists follow"
                            );
                            for (n, run) in held.iter().enumerate() {
                                let pipelines = run
                                    .pipelines
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clone();
                                let notes = run.notes.lock().unwrap_or_else(|e| e.into_inner());
                                tracing::warn!(
                                    "  unfinished list {n}: {} commands, pipelines {pipelines:?}",
                                    notes.len()
                                );
                                // (all of them: the one the card stopped in may be the
                                // list's first, as vkd3d-proton's breadcrumbs showed)
                                for note in notes.iter().take(400) {
                                    tracing::warn!(
                                        "  unfinished list {n} command: {}",
                                        note.0.chars().take(6000).collect::<String>()
                                    );
                                }
                            }
                            wait_long(self.event, "a host submission");
                            tracing::warn!(
                                ms = started.elapsed().as_millis(),
                                submission = this_submission,
                                "host submission: finished after all"
                            );
                        }
                        #[cfg(not(feature = "diagnostics"))]
                        {
                            let _waiting =
                                crate::submitzones::within(crate::submitzones::Kind::Landings);
                            WaitForSingleObject(self.event, INFINITE);
                        }
                        stood(started);
                        working(true);
                    }
                    // Not sent, or sent and not waited for: what follows
                    // counts this submission finished, and what it retired
                    // is freed on that count, under lists that may run.
                    Err(e) => fail(format_args!(
                        "a synchronous submission could not be sent and waited for ({e})"
                    )),
                }
            }
            // With timing on each group is one of `runs` (and the compare
            // of copies in the card's memory, with the last): every
            // command's time on the card goes to the sums by pipeline.
            #[cfg(feature = "diagnostics")]
            if timing() {
                // SAFETY: a plain query.
                let frequency =
                    unsafe { self.queues[crate::queues::GRAPHICS].GetTimestampFrequency() }
                        .unwrap_or(1);
                let mut timed = 0.0;
                for (ms, op) in runs[i].slowest(frequency, usize::MAX) {
                    timed += ms;
                    crate::copystat::command_took(&op, ms);
                }
                // What the wait took past the timed commands.
                use crate::copystat::C;
                let outside = (started.elapsed().as_secs_f64() * 1e3 - timed).max(0.0);
                crate::copystat::add(C::TimedGroups, 1);
                crate::copystat::add(
                    if i == 0 {
                        C::TimedOutsideFirstUs
                    } else {
                        C::TimedOutsideUs
                    },
                    (outside * 1e3) as u64,
                );
                let notes = runs[i]
                    .notes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .len();
                crate::copystat::add(
                    C::UntimedCommands,
                    notes.saturating_sub(STAMPS as usize - 1) as u64,
                );
            }
            // A submission of one list was never named here (`groups.len()
            // > 1` was the test): the two 50 ms lists of the gameplay
            // frame, each a submission of its own, printed nothing.
            #[cfg(feature = "diagnostics")]
            if timing() && started.elapsed() > std::time::Duration::from_millis(50) {
                // SAFETY: a plain query.
                let frequency =
                    unsafe { self.queues[crate::queues::GRAPHICS].GetTimestampFrequency() }
                        .unwrap_or(1);
                let commands = runs[i]
                    .notes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .len();
                tracing::debug!(
                    ms = started.elapsed().as_millis(),
                    commands,
                    "host lists: a slow one (timing run)"
                );
                for (ms, op) in runs[i].slowest(frequency, 6) {
                    tracing::debug!("  slow list command, {ms:.1} ms: {op}");
                }
            }
            let _ = (i, started);
        }
        objdirect_cut.fire();
        drop(card_order);
        let _ = &firsts;
        crate::cardzones::layers_unread();
        FINISHED.store(this_submission, Ordering::Release);
        let gpu = prepared.elapsed();
        crate::frame_trace::span(started, prepared + gpu);
        SUBMISSION_US[0].fetch_add((prepared - started).as_micros() as u64, Ordering::Relaxed);
        SUBMISSION_US[1].fetch_add(gpu.as_micros() as u64, Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        crate::copystat::card_waited(gpu.as_micros() as u64, || {
            let pipelines: std::collections::BTreeSet<String> = runs
                .iter()
                .flat_map(|l| {
                    l.pipelines
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone()
                })
                .collect();
            let text = format!("{} lists, pipelines {pipelines:?}", runs.len());
            text.chars().take(1200).collect()
        });
        // The host resets a device whose submission runs for about 2 s.
        if gpu > std::time::Duration::from_millis(250) {
            let pipelines: std::collections::BTreeSet<String> = runs
                .iter()
                .flat_map(|l| {
                    l.pipelines
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone()
                })
                .collect();
            tracing::warn!(
                ms = gpu.as_millis(),
                lists = runs.len(),
                ?pipelines,
                "host submission: slow, over 250 ms"
            );
        }
        // SAFETY: a plain query.
        if let Err(reason) = unsafe { self.device.GetDeviceRemovedReason() } {
            // Flights sent ahead were settled before this submission was
            // sent: the card stood in one of these lists.
            for (n, run) in runs.iter().enumerate() {
                let pipelines = run
                    .pipelines
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                tracing::error!(
                    "the submission at the removal, list {n} of {}: pipelines {pipelines:?}",
                    runs.len()
                );
            }
            fail_with_reason(
                format_args!(
                    "host GPU device removed after a submission of {} lists{}{}",
                    runs.len(),
                    self.removal_data(runs),
                    last_notes(runs)
                ),
                Some(reason),
            );
        }
        submitting(3, runs.len());
        crate::vmcalls::set(crate::vmcalls::Phase::Back);
        // What shaders wrote goes back before the bottom-of-pipe writes,
        // which tell the title the GPU is done; each range once per
        // submission, however many dispatches declared it (the world's
        // passes declare the same big ranges dozens of times).
        let copying = std::time::Instant::now();
        // For copies in the card's memory the compare has run there: the
        // pieces that differ are fetched and merged.
        if let Some(card) = &card {
            self.card_back(card, &mut submitted, &mut std::collections::HashSet::new());
        }
        let back = declared_writes(runs);
        hand_back(&back);
        if let Some(card) = card {
            self.card_done(card);
        }
        #[cfg(feature = "diagnostics")]
        if !back.is_empty() {
            crate::copystat::add(crate::copystat::C::BackSubmissions, 1);
        }
        // Nothing of this submission goes back to the title: no range of
        // shader writes, no value written when it is done. The wait for
        // such a one is only for order and for what the card still holds.
        #[cfg(feature = "diagnostics")]
        if back.is_empty() && runs.iter().all(|l| l.deferred().writes.is_empty()) {
            use crate::copystat::{C, add};
            add(C::NothingBack, 1);
            add(C::NothingBackUs, gpu.as_micros() as u64);
        }
        COPY_BACK[0].fetch_add(copying.elapsed().as_micros() as u64, Ordering::Relaxed);
        for list in runs {
            // Read backs first: a value written at the bottom of the pipe
            // may be what tells the title that they are there.
            read_backs(list);
            for &(at, what, bytes) in &list.deferred().writes {
                what.write(at as *mut u8, bytes);
            }
        }
        self.log_messages();
        submitting(0, 0);
        #[cfg(feature = "diagnostics")]
        crate::copystat::submission_ends(lock, before);
        // With the relay: nothing is in the air now, so no fetch still to
        // be merged is older than the sends to card copies so far, and
        // their notes can go.
        if crate::host::late() {
            crate::shadow::relay_fetched(*QUEUE_ORDER.lock().unwrap_or_else(|e| e.into_inner()));
        }
        // What waited for this submission goes once the submission lock is
        // let go (the drops need no lock of ours, and no other submission
        // need wait for them), and still before the caller hears that the
        // submission is done.
        drop(submitted);
        bury(this_submission);
        working(was_working);
        None
    }

    /// With `JAXE_D3D12_DRED`: the faulting address and the allocations
    /// it lies in (by the names we give them) or the title memory copy just
    /// below it; for each list that did not finish, the command it stopped
    /// at and what the draws and dispatches in flight there run (the whole
    /// command in a diagnostics build, the program in one without; or, in
    /// lists that never started, the pipelines they bind).
    fn removal_data(&self, runs: &[&HostList]) -> String {
        // Several workers may observe the same removal. Wait for one complete
        // capture before any of them can exit via fail() and truncate it.
        static DUMP: std::sync::Once = std::sync::Once::new();
        DUMP.call_once(|| {
            crate::draw::cull_trace::dump();
            crate::uploadjournal::dump();
        });
        let Ok(dred) = self.device.cast::<ID3D12DeviceRemovedExtendedData1>() else {
            // vkd3d-proton has only the settings, as stubs: no data.
            return if dred_on() {
                "; no device-removed data from this D3D12".to_owned()
            } else {
                String::new()
            };
        };
        let mut text = String::new();
        let mut fault_va = None;
        // SAFETY: the outputs are the runtime's, valid while the device
        // lives; nodes are walked as linked, histories have their counts.
        unsafe {
            if let Ok(fault) = dred.GetPageFaultAllocationOutput1()
                && fault.PageFaultVA != 0
            {
                let va = fault.PageFaultVA;
                fault_va = Some(va);
                text.push_str(&format!("; page fault at {va:#x}"));
                for (what, head) in [
                    ("inside", fault.pHeadExistingAllocationNode),
                    ("inside freed", fault.pHeadRecentFreedAllocationNode),
                ] {
                    let mut names = Vec::new();
                    let mut node = head;
                    while let Some(n) = node.as_ref()
                        && names.len() < 8
                    {
                        let name = if n.ObjectNameW.is_null() {
                            "unnamed".to_owned()
                        } else {
                            n.ObjectNameW.to_string().unwrap_or_default()
                        };
                        names.push(format!("{name} (type {})", n.AllocationType.0));
                        node = n.pNext;
                    }
                    if !names.is_empty() {
                        text.push_str(&format!("; {what} {names:?}"));
                    }
                }
                text.push_str(&crate::shadow::near(va));
                text.push_str(&crate::descriptor::host::near_heaps(va));
            }
            // The plain output: the extended one (with marker texts) came
            // back without stopped lists on this host.
            let crumbs = match dred.GetAutoBreadcrumbsOutput() {
                Ok(crumbs) => crumbs,
                Err(e) => {
                    text.push_str(&format!("; no breadcrumbs ({e})"));
                    return text;
                }
            };
            // Every list's progress (done/count), in the runtime's order.
            let mut progress = Vec::new();
            let mut node = crumbs.pHeadAutoBreadcrumbNode;
            while let Some(p) = node.as_ref() {
                let done = p.pLastBreadcrumbValue.as_ref().copied().unwrap_or(0);
                let ours = p.pCommandList.as_ref().map(|l| l.as_raw());
                let index = runs.iter().position(|r| Some(r.list.as_raw()) == ours);
                progress.push(format!("{done}/{} {index:?}", p.BreadcrumbCount));
                node = p.pNext;
            }
            text.push_str(&format!("; breadcrumbs (done/count, list) {progress:?}"));
            let mut plain = crumbs.pHeadAutoBreadcrumbNode;
            while let Some(p) = plain.as_ref() {
                let done = p.pLastBreadcrumbValue.as_ref().copied().unwrap_or(0);
                if done < p.BreadcrumbCount && !p.pCommandHistory.is_null() {
                    let history =
                        std::slice::from_raw_parts(p.pCommandHistory, p.BreadcrumbCount as usize);
                    text.push_str(&format!(
                        "; a list stopped at command {done} of {} (op {})",
                        p.BreadcrumbCount, history[done as usize].0
                    ));
                    let list = p.pCommandList.as_ref().map(|l| l.as_raw());
                    let run = runs.iter().find(|r| Some(r.list.as_raw()) == list);
                    if done > 0 {
                        let id = if p.pCommandListDebugNameW.is_null() {
                            None
                        } else {
                            p.pCommandListDebugNameW
                                .to_string()
                                .ok()
                                .and_then(|n| n.strip_prefix("jaxe-list-")?.parse::<u64>().ok())
                        };
                        let raw = list.map(|p| p as usize);
                        let recent = RECENT_NOTES.lock().unwrap_or_else(|e| e.into_inner());
                        let markers = if let Some(record) = recent.lookup(raw, id) {
                            text.push_str(&format!(
                                ", list={} submission={} notes={}",
                                record.id,
                                record.submission,
                                record.notes.len()
                            ));
                            dred_markers(history, &record.notes, fault_va)
                        } else if let Some(r) = run.filter(|r| id.is_none_or(|n| n == r.id())) {
                            drop(recent);
                            let notes = r.notes.lock().unwrap_or_else(|e| e.into_inner());
                            dred_markers(history, &notes, fault_va)
                        } else {
                            Vec::new()
                        };
                        if markers.is_empty() {
                            let marks = history
                                .iter()
                                .filter(|op| **op == D3D12_AUTO_BREADCRUMB_OP_SETMARKER)
                                .count();
                            text.push_str(&format!(
                                ", unresolved markers raw={raw:x?} id={id:?} GPU marks={marks}"
                            ));
                        }
                        text.push_str(&in_flight(history, &markers, done as usize));
                    } else if let Some(r) = run {
                        let pipelines = r.pipelines.lock().unwrap_or_else(|e| e.into_inner());
                        text.push_str(&format!(", its pipelines {pipelines:?}"));
                    }
                }
                plain = p.pNext;
            }
        }
        text
    }

    /// Moves the debug layer's messages into our log; returns the first
    /// error among them.
    pub(crate) fn log_messages(&self) -> Option<String> {
        let Some(queue) = &self.messages else {
            return None;
        };
        // The frame and submission paths also drain this queue. Preserve
        // the first validation error even when Close fails later.
        let mut first = self.first_validation_error.lock().unwrap_or_else(|e| e.into_inner());
        let mut first_error = None;
        // SAFETY: each message is read into a buffer of the size the queue
        // reports, then the queue is emptied.
        unsafe {
            for i in 0..queue.GetNumStoredMessages() {
                let mut size = 0;
                if queue.GetMessage(i, None, &mut size).is_err() || size == 0 {
                    continue;
                }
                let mut buffer = vec![0u64; size.div_ceil(8)];
                let message = buffer.as_mut_ptr().cast::<D3D12_MESSAGE>();
                if queue.GetMessage(i, Some(message), &mut size).is_ok() {
                    let m = &*message;
                    let text = std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength);
                    let text = String::from_utf8_lossy(text);
                    let text = text.trim_end_matches('\0');
                    tracing::warn!(
                        id = m.ID.0,
                        severity = m.Severity.0,
                        "D3D12 debug layer: {text}"
                    );
                    if m.Severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 && first_error.is_none() {
                        first.get_or_insert_with(|| format!("#{} {text}", m.ID.0));
                        first_error = Some(text.to_owned());
                    }
                }
            }
            queue.ClearStoredMessages();
        }
        first_error
    }

    /// This thread's own view heaps ([`TargetViews`]): the start of each,
    /// render target and depth.
    fn target_views(&self) -> (D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_CPU_DESCRIPTOR_HANDLE) {
        TARGET_VIEWS.with(|views| {
            let views = views.get_or_init(|| {
                let heap = |kind, count| {
                    // SAFETY: a plain creation on our device.
                    unsafe {
                        self.device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(
                            &D3D12_DESCRIPTOR_HEAP_DESC {
                                Type: kind,
                                NumDescriptors: count,
                                ..Default::default()
                            },
                        )
                    }
                    .unwrap_or_else(|e| {
                        fail(format_args!("no heap for a thread's target views ({e})"))
                    })
                };
                TargetViews {
                    rtvs: heap(D3D12_DESCRIPTOR_HEAP_TYPE_RTV, TARGET_SLOTS),
                    dsvs: heap(D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1),
                }
            });
            // SAFETY: plain queries of live heaps.
            unsafe {
                (
                    views.rtvs.GetCPUDescriptorHandleForHeapStart(),
                    views.dsvs.GetCPUDescriptorHandleForHeapStart(),
                )
            }
        })
    }

    /// A host render target view of `resource` in this thread's render
    /// target slot `slot` (below [`TARGET_SLOTS`]), valid until it is
    /// recorded or this thread makes another view at that slot
    /// ([`TargetViews`]).
    pub(crate) fn rtv(
        &self,
        slot: u32,
        resource: Option<&ID3D12Resource>,
        desc: Option<&D3D12_RENDER_TARGET_VIEW_DESC>,
    ) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        debug_assert!(slot < TARGET_SLOTS, "render target slot {slot}");
        // (A list binds no more targets than there are slots.)
        let slot = slot % TARGET_SLOTS;
        // A view of a mip or slice the host texture does not have is a
        // typed null view instead (`descriptor::host::in_texture`: a render
        // target view's description is laid out as an unordered access
        // view's): the host would draw into memory that is not the
        // texture's.
        let resource = match (resource, desc) {
            (Some(texture), Some(d))
                if !crate::descriptor::host::in_texture(
                    texture,
                    &crate::descriptor::host::view_words(d),
                    2,
                    true,
                ) =>
            {
                None
            }
            _ => resource,
        };
        // SAFETY: a slot of this thread's heap and a live resource, or none
        // with a description (a typed null view).
        unsafe {
            let mut handle = self.target_views().0;
            handle.ptr += (slot * self.rtv_size) as usize;
            self.device
                .CreateRenderTargetView(resource, desc.map(|d| d as *const _), handle);
            handle
        }
    }

    /// A host depth view of `resource` in this thread's depth slot, valid
    /// until it is recorded or this thread makes another depth view
    /// ([`TargetViews`]).
    pub(crate) fn dsv(
        &self,
        resource: &ID3D12Resource,
        desc: Option<&D3D12_DEPTH_STENCIL_VIEW_DESC>,
    ) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: this thread's depth slot and a live resource.
        unsafe {
            let handle = self.target_views().1;
            self.device
                .CreateDepthStencilView(resource, desc.map(|d| d as *const _), handle);
            handle
        }
    }
}

impl HostList {
    pub(crate) fn legacy_buffer_use(&self, buffer: &ID3D12Resource, who: crate::askwhy::Who) {
        if crate::barriers::legacy::enabled() {
            self.legacy_buffers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .use_buffer(&self.list, buffer, who);
        }
    }

    /// The timestamp heap and its read-back buffer (diagnostics, timing on).
    #[cfg(feature = "diagnostics")]
    fn stamps(&self) -> Option<&(ID3D12QueryHeap, ID3D12Resource)> {
        if !timing() {
            return None;
        }
        self.stamps
            .get_or_init(|| {
                let device = &host()?.device;
                let mut heap: Option<ID3D12QueryHeap> = None;
                let mut back: Option<ID3D12Resource> = None;
                let readback = D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_READBACK,
                    ..Default::default()
                };
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: u64::from(STAMPS) * 8,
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
                // SAFETY: plain object creation.
                unsafe {
                    device
                        .CreateQueryHeap(
                            &D3D12_QUERY_HEAP_DESC {
                                Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                                Count: STAMPS,
                                NodeMask: 0,
                            },
                            &mut heap,
                        )
                        .ok()?;
                    device
                        .CreateCommittedResource(
                            &readback,
                            D3D12_HEAP_FLAG_NONE,
                            &desc,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                            None,
                            &mut back,
                        )
                        .ok()?;
                }
                crate::hostmem::committed(Pool::Diagnostics, &readback, back.as_ref()?);
                Some((heap?, back?))
            })
            .as_ref()
    }

    /// The noted commands that took longest on the GPU, longest first, as
    /// (milliseconds, text) (diagnostics, timing on, after the list ran).
    #[cfg(feature = "diagnostics")]
    fn slowest(&self, frequency: u64, n: usize) -> Vec<(f64, String)> {
        let notes = self.notes.lock().unwrap_or_else(|e| e.into_inner());
        let (Some((_, back)), count) = (self.stamps(), notes.len().min(STAMPS as usize - 1)) else {
            return Vec::new();
        };
        let mut data = std::ptr::null_mut();
        let range = D3D12_RANGE {
            Begin: 0,
            End: (count + 1) * 8,
        };
        // SAFETY: a read-back buffer the finished list resolved into.
        let stamps: Vec<u64> = unsafe {
            if back.Map(0, Some(&range), Some(&mut data)).is_err() {
                return Vec::new();
            }
            let s = std::slice::from_raw_parts(data.cast::<u64>(), count + 1).to_vec();
            back.Unmap(0, None);
            s
        };
        let mut times: Vec<(f64, String)> = (0..count)
            .map(|i| {
                let ticks = stamps[i + 1].saturating_sub(stamps[i]);
                // The head, and the placements the note ends with (`{mem
                // ...}`, which the sums by placement read): a dispatch's
                // note runs to thousands of characters, and cut at 300
                // those sums saw only the shortest notes.
                let full = &notes[i].0;
                let mut text: String = full.chars().take(300).collect();
                if text.len() < full.len()
                    && let Some(at) = full.rfind(" {mem ")
                {
                    text.push_str(&full[at..]);
                }
                (ticks as f64 * 1e3 / frequency.max(1) as f64, text)
            })
            .collect();
        times.sort_by(|a, b| b.0.total_cmp(&a.0));
        times.truncate(n);
        times
    }

    pub(crate) fn close(&self) {
        self.prepare_close(false);
        self.close_native();
    }

    /// Finishes the title's recording on its worker thread. With
    /// `JAXE_FOLD_BARRIER_LISTS=1`, keeps up to [`MOST_PENDING_CLOSES`]
    /// command-bearing lists open until submission so folded barrier-only
    /// lists and preludes can append directly onto them before `Close()`.
    pub(crate) fn close_title(&self) {
        self.prepare_close(true);
        if folding() != Folding::Full {
            self.close_native();
            return;
        }
        let can_park = self.gpu_work.load(Ordering::Relaxed) >= GPU_COMMANDS && late() && !dred_on();
        #[cfg(feature = "diagnostics")]
        let can_park = can_park && crate::capture::folder().is_none() && !crate::passrec::on();
        if can_park
            && PENDING_CLOSES
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                    (n < MOST_PENDING_CLOSES).then_some(n + 1)
                })
                .is_ok()
        {
            self.pending_close.store(true, Ordering::Release);
        } else {
            self.close_native();
        }
    }

    fn pending_close(&self) -> bool {
        self.pending_close.load(Ordering::Acquire)
    }

    fn finish_pending_close(&self) {
        if self.pending_close.swap(false, Ordering::AcqRel) {
            self.close_native();
            PENDING_CLOSES.fetch_sub(1, Ordering::Relaxed);
        }
    }

    fn prepare_close(&self, title: bool) {
        crate::query::close(self);
        self.card_budget_out();
        // The fills held for the close (`crate::fillclose`), on the thread
        // that closes the list.
        {
            let mut deferred = self.deferred();
            // The named texture sets also set dirty. Internal lists and
            // intermediate cuts always take the normal submission path.
            if title
                && self.gpu_work.load(Ordering::Relaxed) == GPU_EMPTY
                && self.dirty.load(Ordering::Relaxed) == 0
                && deferred.empty_for_submit()
            {
                self.gpu_work.store(GPU_TITLE_EMPTY, Ordering::Relaxed);
            }
            deferred.at_close.run(true);
        }
        // After everything else the list records.
        self.own_back();
        if crate::barriers::legacy::enabled() {
            self.legacy_buffers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .finish(&self.list);
        }
    }

    fn close_context(&self) -> String {
        let notes = self.notes.lock().unwrap_or_else(|e| e.into_inner());
        let recent = notes[notes.len().saturating_sub(4)..]
            .iter()
            .map(|(what, _)| what.chars().take(160).collect::<String>())
            .collect::<Vec<_>>()
            .join(" -> ");
        let kind = match self.kind {
            crate::allocators::DIRECT => "direct",
            crate::allocators::COMPUTE => "compute",
            _ => "other",
        };
        format!(
            "list={kind} legacy={} markers={} recent=[{recent}]",
            crate::barriers::legacy::enabled(),
            notes.len()
        )
    }

    fn close_native(&self) {
        crate::cardzones::close(self);
        #[cfg(feature = "diagnostics")]
        if let Some((heap, back)) = self.stamps() {
            let count =
                (self.notes.lock().unwrap_or_else(|e| e.into_inner()).len() as u32).min(STAMPS - 1);
            // SAFETY: an open list, our heap and read-back buffer.
            unsafe {
                self.list.EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, count);
                self.list
                    .ResolveQueryData(heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, count + 1, back, 0);
            }
        }
        // SAFETY: our list.
        if let Err(e) = unsafe { self.list.Close() } {
            fail(format_args!(
                "a host command list did not close ({e}): a command recorded into it was invalid. {}",
                self.close_context()
            ));
        }
        self.closed_side(LEASE_LIST);
    }

    /// Marks that at least one non-barrier GPU command was recorded into this
    /// host list since its last open, preventing barrier-only list folding.
    #[inline(always)]
    pub(crate) fn note_gpu_work(&self) {
        if self.gpu_work.load(Ordering::Relaxed) != GPU_COMMANDS {
            self.gpu_work.store(GPU_COMMANDS, Ordering::Relaxed);
        }
    }

    /// Captures a title barrier batch while the list has no other GPU commands
    /// (`JAXE_FOLD_BARRIER_LISTS=1`).
    pub(crate) fn note_barriers(
        &self,
        globals: &[crate::barriers::Global],
        textures: &[crate::barriers::Texture],
    ) {
        let mode = folding();
        if self.gpu_work.load(Ordering::Relaxed) >= GPU_COMMANDS {
            return;
        }
        if mode == Folding::Off
            || (mode == Folding::Compatible
                && !crate::barriers::Batch::candidate(globals, textures))
        {
            self.note_gpu_work();
            return;
        }
        self.mark_dirty(1 << 8);
        self.barrier_batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(crate::barriers::Batch::new(globals, textures));
        self.gpu_work.store(GPU_BARRIERS, Ordering::Relaxed);
    }

    /// Returns the captured barrier batches when this list recorded only
    /// foldable title barriers.
    fn fold_barriers(&self, enabled: bool, take: bool) -> Option<Vec<crate::barriers::Batch>> {
        if enabled && self.gpu_work.load(Ordering::Relaxed) == GPU_BARRIERS {
            self.zones.reset();
            let mut batches = self
                .barrier_batches
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            return Some(if take {
                std::mem::take(&mut *batches)
            } else {
                batches.clone()
            });
        }
        None
    }

    /// Opens the list for recording on one of this thread's allocators,
    /// with nothing of its last recording kept. Only after the list's last
    /// submission finished (a host list is submitted again only after
    /// that), and with the list closed.
    pub(crate) fn reset(&self) {
        if crate::barriers::legacy::enabled() {
            self.legacy_buffers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
        #[cfg(feature = "diagnostics")]
        let started = std::time::Instant::now();
        self.finish_pending_close();
        self.clear();
        self.open();
        #[cfg(feature = "diagnostics")]
        crate::copystat::add(
            crate::copystat::C::ResetNs,
            started.elapsed().as_nanos() as u64,
        );
    }

    /// [`HostList::reset`] for a list given back ([`HostList::release`]) or
    /// with nothing recorded since: it is opened, and holds nothing of what
    /// it held before.
    pub(crate) fn open(&self) {
        self.stages.reset();
        self.cable_batch.reset();
        if let Err(e) = self.open_side(LEASE_LIST, &self.list) {
            fail(format_args!("a host command list did not reset ({e})"));
        }
    }

    /// Once the list's last submission finished, with the list closed: what
    /// it kept for its commands goes, as at [`HostList::reset`], and its
    /// recording, its prelude's and its list behind's give their
    /// allocators back. It stays closed and holds nothing to run
    /// ([`HostList::released`]) until it is opened again.
    #[allow(dead_code)]
    pub(crate) fn release(&self) {
        self.finish_pending_close();
        self.clear();
        *self.leases.lock().unwrap_or_else(|e| e.into_inner()) = [None, None, None];
    }

    /// Clears list state and appends freed scratch chunks and leases into batch buffers,
    /// avoiding per-list global `SPARE` / `TO_RESET` locks.
    pub(crate) fn release_batched(
        &self,
        chunks_out: &mut ScratchChunks,
        leases_out: &mut Vec<crate::allocators::Lease>,
    ) -> u64 {
        self.finish_pending_close();
        let kept_bytes = self.clear_inner(Some(&mut chunks_out.0));
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        for slot in leases.iter_mut() {
            if let Some(lease) = slot.take() {
                leases_out.push(lease);
            }
        }
        kept_bytes
    }

    /// Whether the list was given back ([`HostList::release`]) and not
    /// opened since: it holds nothing, and its allocator may have been
    /// reset, so it is not to be run.
    pub(crate) fn released(&self) -> bool {
        self.leases.lock().unwrap_or_else(|e| e.into_inner())[LEASE_LIST].is_none()
    }

    /// Opens `list` (this list, its prelude or its list behind: `side`, a
    /// place in [`HostList::leases`]) on one of this thread's allocators;
    /// the side's last recording gives its allocator back first. Only once
    /// the side's last submission has finished.
    fn open_side(
        &self,
        side: usize,
        list: &ID3D12GraphicsCommandList,
    ) -> windows::core::Result<()> {
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        leases[side] = None;
        let lease = crate::submitzones::host(|| crate::allocators::open(self.kind, list))?;
        leases[side] = Some(lease);
        Ok(())
    }

    /// The side `side` was closed ([`HostList::open_side`]).
    fn closed_side(&self, side: usize) {
        if let Some(lease) = &self.leases.lock().unwrap_or_else(|e| e.into_inner())[side] {
            lease.closed();
        }
    }

    /// What the list kept for its last recording goes. Only after the
    /// list's last submission finished.
    fn clear(&self) {
        let _ = self.clear_inner(None);
    }

    fn clear_inner(&self, chunks_out: Option<&mut Vec<(Chunk, u64)>>) -> u64 {
        self._alive.used();
        self.local_shadow.reset();
        self.id.store(fresh_id(), Ordering::Relaxed);
        self.gpu_work.store(GPU_EMPTY, Ordering::Relaxed);
        {
            let mut deferred = self.deferred();
            deferred.clear();
            for held in &self.held_lately {
                held.store(0, Ordering::Relaxed);
            }
        }
        #[cfg(feature = "diagnostics")]
        crate::texlevels::reset(std::ptr::from_ref(self) as usize);
        crate::query::reset(self);
        self.zones.reset();
        let dirty = self.dirty.swap(0, Ordering::AcqRel);
        if dirty & (1 << 0) != 0 {
            self.named.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        if dirty & (1 << 1) != 0 {
            self.entries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
        if dirty & (1 << 2) != 0 {
            self.away.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        if dirty & (1 << 3) != 0 {
            self.twins.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        self.pass_state.store(false, Ordering::Relaxed);
        if dirty & (1 << 4) != 0 {
            self.pipelines
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
        if dirty & (1 << 5) != 0 {
            self.card_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
        self.repeat.store(0, Ordering::Relaxed);
        self.hudless.store(0, Ordering::Relaxed);
        if dirty & (1 << 6) != 0
            && let Some(c) = self
                .card_constants
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
        {
            // Every submission of the list has run: the buffer is free, and
            // in the common state again.
            (c.1, c.2) = (0, false);
        }
        if dirty & (1 << 7) != 0 {
            self.notes.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        if dirty & (1 << 8) != 0 {
            self.barrier_batches
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
        let mut scratch = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        (scratch.current, scratch.used) = (0, 0);
        let kept_bytes: u64 = scratch.chunks.iter().map(|c| c.1).sum();
        // Every submission of the list has run: nothing reads its
        // scratch memory any more, and the next list to ask takes it.
        match chunks_out {
            Some(out) => out.append(&mut scratch.chunks),
            None => give_chunks(std::mem::take(&mut scratch.chunks)),
        }
        kept_bytes
    }

    /// A command of the title's about to be recorded uses title texture
    /// `resource`, host copy `copy`, in a way that needs legacy state
    /// `wanted` (a target, a depth target read or written, a shader's read
    /// or unordered access, a copy's or resolve's side). The list records
    /// no layout change for it: the title's barriers have the texture in a
    /// layout that holds the use (`crate::barriers`; diagnostics count a
    /// use they do not, `crate::barriers::used`). Noted: that the list
    /// names the texture and whether it writes it ([`Touch`]), and a write
    /// for the copy back (`crate::copyback`). A texture of the layer's own
    /// (an object at a loaded handle) is moved for the use
    /// ([`HostList::own_use`]).
    ///
    /// Whether the use is another than the list's last of the texture: a
    /// write after a read or another write, a read after a write, or the
    /// first ([`Named::last`]).
    #[cfg_attr(feature = "diagnostics", track_caller)]
    pub(crate) fn uses(
        &self,
        resource: crate::object::This,
        copy: &std::sync::Arc<crate::resource::HostTexture>,
        wanted: u32,
    ) -> bool {
        self.note_gpu_work();
        let legal = legal_for(copy.flags(), wanted);
        if copy.rest().is_some() {
            self.own_use(copy, wanted);
        }
        if crate::copyback::writes(legal) {
            self.deferred()
                .wrote
                .entry(resource as usize)
                .or_insert_with(|| copy.clone());
            // Diagnostics: a GPU writer of a texture whose lock writes go
            // into its host copy (`crate::texevents` `lock_written`).
            #[cfg(feature = "diagnostics")]
            copy.note_list_write();
        }
        // (By what the title asks: unordered access to a depth texture,
        // which its host copy's flags do not allow, writes its twin.)
        let write = wanted & WRITE_STATES != 0;
        let class = use_class(wanted);
        let (before, _new) = {
            self.mark_dirty(1 << 0);
            let mut named = self.named.lock().unwrap_or_else(|e| e.into_inner());
            let n = named
                .entry(std::sync::Arc::as_ptr(copy) as usize)
                .or_insert_with(|| Named::of(copy));
            let before = std::mem::replace(&mut n.last, class);
            if before != class {
                n.seen = 0;
            }
            let new = n.seen & wanted != wanted || wanted == 0 && before != class;
            n.seen |= wanted;
            n.write |= write;
            (before, new)
        };
        // Diagnostics: what the title's barriers say of the texture where
        // the use stands. (Unordered access asked of a depth texture is
        // its twin's: the title has the texture in that layout all the
        // same.)
        #[cfg(feature = "diagnostics")]
        if _new && copy.rest().is_none() {
            const UNORDERED_ACCESS: u32 = 0x8;
            let needed = if wanted == UNORDERED_ACCESS {
                wanted
            } else {
                legal
            };
            crate::barriers::used(
                self,
                resource as usize,
                needed,
                std::panic::Location::caller(),
            );
        }
        if before == class {
            return false;
        }
        self.uses_changed.fetch_add(1, Ordering::Relaxed);
        // (A texture the list names first has no draw of the list that
        // made it readable.)
        if write && before != 0 {
            self.texture_writes.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    /// How often a texture the list names went from another use to one
    /// that writes it (a target, unordered access, a copy or resolve
    /// destination, a clear): while it and [`HostList::id`] stand, what a
    /// draw did to make a texture readable for its shaders still holds
    /// (`crate::draw`'s `Seen`).
    pub(crate) fn texture_writes(&self) -> u64 {
        self.texture_writes.load(Ordering::Relaxed)
    }

    /// The list's last use of `copy` ([`HostList::uses`]), if it has one:
    /// for the diagnostics that read a texture inside the list.
    pub(crate) fn last_use(
        &self,
        copy: &std::sync::Arc<crate::resource::HostTexture>,
    ) -> Option<u32> {
        let named = self.named.lock().unwrap_or_else(|e| e.into_inner());
        named
            .get(&(std::sync::Arc::as_ptr(copy) as usize))
            .map(|n| n.last)
            .filter(|&last| last != 0)
    }

    /// The list's number and how often the last use of a texture it names
    /// changed since: while the key is the same, the last use noted of
    /// every texture is the one noted when the key was read.
    pub(crate) fn uses_key(&self) -> (u64, u64) {
        (self.id(), self.uses_changed.load(Ordering::Relaxed))
    }

    /// A barrier of the title's just read for this list leaves the
    /// subresources `sub` of host texture `copy` in host layout `layout`
    /// (`crate::barriers` `title_groups`); `written`: the title writes
    /// the texture in the layout the entry goes to. Kept for the list's
    /// submission ([`HostList::layouts_submitted`]); the list names the
    /// texture for the order between the host queues ([`Touch`]), as
    /// written where the entry says so.
    pub(crate) fn stated(
        &self,
        copy: &std::sync::Arc<crate::resource::HostTexture>,
        sub: [u32; 6],
        layout: u32,
        written: bool,
    ) {
        {
            self.mark_dirty((1 << 0) | (1 << 1));
            let mut named = self.named.lock().unwrap_or_else(|e| e.into_inner());
            named
                .entry(std::sync::Arc::as_ptr(copy) as usize)
                .or_insert_with(|| Named::of(copy))
                .write |= written;
        }
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((copy.clone(), sub, layout));
    }

    /// The list is submitted, in the title's order: its textures are in
    /// the layouts its barriers leave them in
    /// (`crate::resource::HostTexture::stated`).
    fn layouts_submitted(&self) {
        for (copy, sub, layout) in self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
        {
            copy.stated(*sub, *layout);
        }
    }

    /// The host layout `copy` is in at this point of the list's recording:
    /// the layouts the lists submitted so far left it in
    /// ([`crate::resource::HostTexture::layouts`]) with this list's own
    /// barrier entries of it applied in order. Only a texture of one
    /// subresource (a presented frame's): `None` for any other.
    pub(crate) fn layout_now(
        &self,
        copy: &std::sync::Arc<crate::resource::HostTexture>,
    ) -> Option<u32> {
        if copy.shape() != [1, 1, 1] {
            return None;
        }
        self.layout_of_now(copy, 0)
    }

    /// The host layout of flattened subresource `subresource` of `copy` at
    /// this point of the list's recording: the submitted layout with this
    /// list's own barrier entries covering `subresource` applied in order.
    pub(crate) fn layout_of_now(
        &self,
        copy: &std::sync::Arc<crate::resource::HostTexture>,
        subresource: u32,
    ) -> Option<u32> {
        let initial = copy.layout_of(subresource)?;
        let shape = copy.shape();
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let relevant = entries.iter().filter_map(|(held, sub, stated)| {
            std::sync::Arc::ptr_eq(held, copy).then_some((*sub, *stated))
        });
        crate::barriers::resolve_subresource_layout(shape, initial, relevant, subresource)
    }

    /// The layout of flattened `subresource` of `copy` for a copy read in
    /// the middle of this list: a barrier of this list's that covers it wins;
    /// otherwise, when the list already wrote the texture on the GPU (its
    /// move into that layout was recorded by the title in an earlier list,
    /// so the submitted layout is stale here), the layout that write needs.
    /// Bracketing out of the stale layout instead left the copy reading
    /// before the writes landed: the phone's saved photos came out black.
    pub(crate) fn layout_for_copy(
        &self,
        copy: &std::sync::Arc<crate::resource::HostTexture>,
        subresource: u32,
    ) -> Option<u32> {
        let initial = copy.layout_of(subresource)?;
        const UNTOUCHED: u32 = u32::MAX - 1;
        {
            let shape = copy.shape();
            let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let relevant = entries.iter().filter_map(|(held, sub, stated)| {
                std::sync::Arc::ptr_eq(held, copy).then_some((*sub, *stated))
            });
            let resolved = crate::barriers::resolve_subresource_layout(shape, UNTOUCHED, relevant, subresource)?;
            if resolved != UNTOUCHED {
                return Some(resolved);
            }
        }
        const DEPTH: u32 = 0x2;
        let inferred = match self.last_use(copy) {
            Some(0x4) => Some(crate::barriers::LAYOUT_RENDER_TARGET),
            Some(0x8) if copy.flags() & DEPTH == 0 => Some(crate::barriers::LAYOUT_UNORDERED_ACCESS),
            Some(0x10) => Some(crate::barriers::LAYOUT_DEPTH_STENCIL_WRITE),
            Some(0x400) => Some(crate::barriers::LAYOUT_COPY_DEST),
            Some(0x1000) => Some(crate::barriers::LAYOUT_RESOLVE_DEST),
            _ => None,
        };
        Some(inferred.unwrap_or(initial))
    }

    /// A texture of the layer's own (`crate::resource::HostTexture::rest`)
    /// is about to be used in this list in a way that needs legacy state
    /// `wanted`: moved there from the state the list has it in, its resting
    /// state where that holds the use. [`HostList::own_back`] brings it
    /// back before the list closes, so every list finds it resting.
    fn own_use(&self, copy: &std::sync::Arc<crate::resource::HostTexture>, wanted: u32) {
        let Some(rest) = copy.rest() else { return };
        let wanted = legal_for(copy.flags(), wanted);
        let to = if wanted & !rest == 0 { rest } else { wanted };
        let from = {
            self.mark_dirty(1 << 2);
            let mut away = self.away.lock().unwrap_or_else(|e| e.into_inner());
            let at = away
                .iter()
                .position(|(c, _)| std::sync::Arc::ptr_eq(c, copy));
            let from = at.map_or(rest, |at| away[at].1);
            match at {
                _ if from == to => return,
                Some(at) if to == rest => drop(away.swap_remove(at)),
                Some(at) => away[at].1 = to,
                None => away.push((copy.clone(), to)),
            }
            from
        };
        self.note_gpu_work();
        let barrier = transition(
            &copy.texture,
            D3D12_RESOURCE_STATES(from as i32),
            D3D12_RESOURCE_STATES(to as i32),
        );
        // SAFETY: an open list and a live texture.
        unsafe { self.list.ResourceBarrier(&[barrier]) };
    }

    /// Before the close: every texture of the layer's own the list has out
    /// of its resting state goes back to it ([`HostList::own_use`]).
    fn own_back(&self) {
        // No texture of the layer's own left its resting state since the list opened (`own_use` sets bit 2
        // before it adds one): nothing to put back, and `away` is not locked (larp-amd LARP_OPT_LIST_REUSE).
        if self.dirty.load(Ordering::Relaxed) & (1 << 2) == 0 {
            return;
        }
        let away =std::mem::take(&mut *self.away.lock().unwrap_or_else(|e| e.into_inner()));
        let barriers: Vec<D3D12_RESOURCE_BARRIER> = away
            .iter()
            .filter_map(|(copy, state)| {
                let rest = copy.rest()?;
                Some(transition(
                    &copy.texture,
                    D3D12_RESOURCE_STATES(*state as i32),
                    D3D12_RESOURCE_STATES(rest as i32),
                ))
            })
            .collect();
        if !barriers.is_empty() {
            // SAFETY: an open list and live textures (`away`).
            unsafe { self.list.ResourceBarrier(&barriers) };
        }
    }

    /// The list's commands name the twin of a depth texture (a view of it,
    /// a copy): held until the list is reset, whatever the title releases.
    pub(crate) fn holds_twin(&self, twin: &std::sync::Arc<crate::resource::Twin>) {
        self.mark_dirty(1 << 3);
        self.twins
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(std::sync::Arc::as_ptr(twin) as usize)
            .or_insert_with(|| twin.clone());
    }

    /// Records the copy of the subresources `sub` of depth texture `depth`
    /// into its colour twin (`colour`) or of the twin's into the depth
    /// texture, the depth texture in the common layout
    /// (`crate::barriers`); the twin from its resting state and back.
    /// False, counted and said once, for a range of a depth texture with a
    /// stencil plane: its planes' twins are copied whole.
    fn twin_copy(
        &self,
        depth: &std::sync::Arc<crate::resource::HostTexture>,
        twin: &std::sync::Arc<crate::resource::Twin>,
        sub: [u32; 6],
        colour: bool,
    ) -> bool {
        const UNORDERED_ACCESS: u32 = 0x8;
        const COPY_DEST: u32 = 0x400;
        const COPY_SOURCE: u32 = 0x800;
        if twin.through.is_some() && sub != crate::barriers::WHOLE {
            #[cfg(feature = "diagnostics")]
            crate::barriers::stats::add(crate::barriers::stats::TWINS_NOT, 1);
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    ?sub,
                    "title barriers: one takes a range of a depth texture with a stencil plane into or out of \
                     unordered access; the planes' twins are copied whole, and this one is not (said once; counted)"
                );
            });
            return false;
        }
        self.holds_twin(twin);
        if !colour {
            self.mark_dirty(1 << 0);
            let mut named = self.named.lock().unwrap_or_else(|e| e.into_inner());
            named
                .entry(std::sync::Arc::as_ptr(depth) as usize)
                .or_insert_with(|| Named::of(depth))
                .write = true;
        }
        crate::cardzones::own(self, "layer: depth textures and their twins");
        self.note_gpu_work();
        self.own_use(&twin.colour, if colour { COPY_DEST } else { COPY_SOURCE });
        record_twin_copy(&self.list, depth, twin, sub, colour);
        self.own_use(&twin.colour, UNORDERED_ACCESS);
        true
    }

    /// Behind a barrier of the title's that takes the subresources `sub`
    /// of depth texture `depth` into UNORDERED_ACCESS: its twin, which the
    /// shaders write and read from here, is given what the texture holds.
    pub(crate) fn twin_in(
        &self,
        depth: &std::sync::Arc<crate::resource::HostTexture>,
        twin: &std::sync::Arc<crate::resource::Twin>,
        sub: [u32; 6],
    ) {
        if self.twin_copy(depth, twin, sub, true) {
            #[cfg(feature = "diagnostics")]
            crate::barriers::stats::add(crate::barriers::stats::TWINS_IN, 1);
        }
    }

    /// Ahead of a barrier of the title's that takes the subresources `sub`
    /// of depth texture `depth` out of UNORDERED_ACCESS: the texture is
    /// given what the shaders wrote to its twin. A depth plane's twin is
    /// drawn into the plane by a pass ([`record_plane_pass`]), outside the
    /// title's occlusion queries, the whole texture taken to
    /// DEPTH_STENCIL_WRITE for it and back; the pass leaves the list with
    /// its own state, which the next draw or dispatch replaces with the
    /// title's before it sets anything ([`HostList::pass_state_left`]).
    pub(crate) fn twin_out(
        &self,
        depth: &std::sync::Arc<crate::resource::HostTexture>,
        twin: &std::sync::Arc<crate::resource::Twin>,
        sub: [u32; 6],
    ) {
        const UNORDERED_ACCESS: u32 = 0x8;
        const PIXEL_SHADER_RESOURCE: u32 = 0x80;
        if !self.twin_copy(depth, twin, sub, false) {
            return;
        }
        #[cfg(feature = "diagnostics")]
        crate::barriers::stats::add(crate::barriers::stats::TWINS_OUT, 1);
        let Some(plane) = &twin.plane else { return };
        crate::query::outside(self, || {
            let [write, back] = crate::barriers::depth_written(depth);
            crate::barriers::record_textures(&self.list, &[write]);
            self.own_use(plane, PIXEL_SHADER_RESOURCE);
            record_plane_pass(&self.list, &depth.texture, &plane.texture);
            self.own_use(plane, UNORDERED_ACCESS);
            crate::barriers::record_textures(&self.list, &[back]);
        });
        self.pass_state.store(true, Ordering::Relaxed);
    }

    /// Before a draw or dispatch sets anything on the list: whether the
    /// list holds the state of the pass that draws a depth plane's twin
    /// into the plane ([`HostList::twin_out`]), which the caller replaces
    /// with the title's.
    pub(crate) fn pass_state_left(&self) -> bool {
        self.pass_state.load(Ordering::Relaxed) && self.pass_state.swap(false, Ordering::Relaxed)
    }

    /// Takes this list's deferred card fills and records their source shadows
    /// in `noted` (`JAXE_FOLD_BARRIER_LISTS=1`).
    fn prelude_fills(&self, noted: &mut PreludeNotes) -> Vec<CardFill> {
        let fills = std::mem::take(&mut *self.card_fills.lock().unwrap_or_else(|e| e.into_inner()));
        if !crate::queues::one() {
            noted.read.extend(
                fills
                    .iter()
                    .map(|(_, _, shadow, _, _)| std::sync::Arc::as_ptr(shadow) as usize),
            );
        }
        fills
    }

    /// At submission: the list that runs just before this one with the
    /// fills done on the card ([`fill_late`]), if it has any. What it
    /// reads goes into `noted`.
    fn prelude(&self, noted: &mut PreludeNotes) -> Option<ID3D12CommandList> {
        let _zone = jaxe_tracy::zone!("list prelude");
        let fills = std::mem::take(&mut *self.card_fills.lock().unwrap_or_else(|e| e.into_inner()));
        if !crate::queues::one() {
            noted.read.extend(
                fills
                    .iter()
                    .map(|(_, _, shadow, _, _)| std::sync::Arc::as_ptr(shadow) as usize),
            );
        }
        if fills.is_empty() {
            return None;
        }
        let Some(list) = self
            .prelude
            .get_or_init(|| host().and_then(|h| h.prelude_list(self.kind)))
            .as_ref()
        else {
            fail(format_args!("no host list for a prelude"));
        };
        // SAFETY: the prelude's last submission has finished (the list's
        // has: a host list is submitted again only after that); the
        // buffers are live.
        let recorded = unsafe {
            self.open_side(LEASE_PRELUDE, list).and_then(|()| {
                crate::cardzones::layer(list, false, "layer: preludes");
                // Behind what the flights' shaders wrote to the copies,
                // into the scratch (a GPU upload heap's buffer, in the
                // common state, taken to the copy state by the copy),
                // which the list's draws then read.
                FILL_LATE[5].fetch_add(1, Ordering::Relaxed);
                list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    ..Default::default()
                }]);
                let mut chunks: Vec<&ID3D12Resource> = Vec::new();
                for (chunk, at, shadow, from, len) in &fills {
                    list.CopyBufferRegion(chunk, *at, &shadow.buffer, *from, *len);
                    if !chunks.iter().any(|c| c.as_raw() == chunk.as_raw()) {
                        chunks.push(chunk);
                    }
                }
                let read: Vec<D3D12_RESOURCE_BARRIER> = chunks
                    .iter()
                    .map(|c| {
                        transition(
                            c,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                            D3D12_RESOURCE_STATE_GENERIC_READ,
                        )
                    })
                    .collect();
                list.ResourceBarrier(&read);
                crate::cardzones::layer_close(list);
                list.Close()
            })
        };
        if let Err(e) = recorded {
            fail(format_args!("a host prelude did not record ({e})"));
        }
        self.closed_side(LEASE_PRELUDE);
        // The copies are held by the list's steps until it is reset.
        drop(fills);
        list.cast().ok()
    }

    /// Notes what the command about to be recorded does, as a marker
    /// command whose text the list keeps (diagnostics, with device-removed
    /// data on): the report pairs the breadcrumbs' marker commands with the
    /// texts in order and names the commands a fault stopped among.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn note_op(&self, what: impl FnOnce() -> String) {
        self.note(what, None);
    }

    /// As [`HostList::note_op`], for a copy that reads the host GPU range
    /// `(address, bytes)`: the report places the faulting address in it.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn note_read(&self, what: impl FnOnce() -> String, range: (u64, u64)) {
        self.note(what, Some(range));
    }

    #[cfg(feature = "diagnostics")]
    fn note(&self, what: impl FnOnce() -> String, range: Option<(u64, u64)>) {
        if !dred_on() {
            crate::capture::op(std::ptr::from_ref(self) as usize, what);
            return;
        }
        {
            let started = std::time::Instant::now();
            let at = self.notes.lock().unwrap_or_else(|e| e.into_inner()).len() as u32;
            if let Some((heap, _)) = self.stamps()
                && at < STAMPS - 1
            {
                // SAFETY: an open list and our query heap.
                unsafe { self.list.EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, at) };
            }
            let what = what();
            crate::capture::op(std::ptr::from_ref(self) as usize, || what.clone());
            self.marker(what, range);
            crate::copystat::add(
                crate::copystat::C::NoteNs,
                started.elapsed().as_nanos() as u64,
            );
        }
    }

    /// In a build without diagnostics, with device-removed data on: notes
    /// the program the title's draw or dispatch about to be recorded runs
    /// (`what`: its kind and the pipeline's name), as [`HostList::note_op`]
    /// notes the whole command in a diagnostics build. Called where that
    /// is, so the report reads the two alike; with nothing else noted, a
    /// command of the layer's own has no marker before it.
    #[cfg(not(feature = "diagnostics"))]
    pub(crate) fn note_program(&self, what: impl FnOnce() -> String) {
        if dred_on() {
            self.marker(what(), None);
        }
    }

    /// A marker command with `what` as its text, and the text kept in the
    /// order recorded: the runtime's history of a list has the marker
    /// commands and not their texts, so the k-th marker is the k-th note.
    fn marker(&self, what: String, range: Option<(u64, u64)>) {
        let text: Vec<u16> = what.encode_utf16().chain([0]).collect();
        const UNICODE: u32 = 0;
        // SAFETY: an open list; the marker is copied when recorded.
        unsafe {
            self.list
                .SetMarker(UNICODE, Some(text.as_ptr().cast()), 2 * text.len() as u32)
        };
        self.mark_dirty(1 << 7);
        self.notes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((what, range));
    }

    /// A submission takes this host list for a title list holding `repeat`.
    pub(crate) fn mark(&self, repeat: Repeat) {
        let bits =
            u8::from(repeat.syncs) | (u8::from(repeat.again) << 1) | (u8::from(repeat.worked) << 2);
        self.repeat.store(bits, Ordering::Relaxed);
    }

    /// What [`HostList::mark`] was told.
    fn repeat(&self) -> Repeat {
        let bits = self.repeat.load(Ordering::Relaxed);
        Repeat {
            syncs: bits & 1 != 0,
            again: bits & 2 != 0,
            worked: bits & 4 != 0,
        }
    }

    /// A hudless copy of the colour without the interface was recorded into the list
    /// (`crate::hudless` `before_target_draw`): its id, taken at the submission.
    pub(crate) fn mark_hudless(&self, id: u64) {
        self.hudless.store(id, Ordering::Relaxed);
    }

    /// The hudless copy the list recorded, if any.
    pub(crate) fn hudless(&self) -> u64 {
        self.hudless.load(Ordering::Relaxed)
    }

    /// As [`HostList::hudless`], taken.
    pub(crate) fn take_hudless(&self) -> u64 {
        self.hudless.swap(0, Ordering::Relaxed)
    }

    fn can_skip_empty(&self, repeat: Repeat, write_mark: bool) -> bool {
        self.gpu_work.load(Ordering::Relaxed) == GPU_TITLE_EMPTY
            && !write_mark
            && !repeat.syncs
            && !repeat.again
            && !repeat.worked
            && self.hudless() == 0
            && self.dirty.load(Ordering::Relaxed) == 0
            && !self.zones.has_timestamps()
    }

    /// Whether nothing recorded since the list was opened does any work:
    /// no draw or dispatch (the first keeps its pipeline), no copy, clear,
    /// upload or resolve (they defer a step or name a texture), no barrier
    /// of a texture, no bottom-of-pipe write. State set on the list does not count.
    pub(crate) fn untouched(&self) -> bool {
        if !self.deferred().untouched() {
            return false;
        }
        self.named
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    /// Notes a pipeline the list binds.
    pub(crate) fn used_pipeline(&self, name: &str) {
        self.mark_dirty(1 << 4);
        let mut pipelines = self.pipelines.lock().unwrap_or_else(|e| e.into_inner());
        if !pipelines.contains(name) {
            pipelines.insert(name.to_owned());
        }
    }

    fn deferred(&self) -> std::sync::MutexGuard<'_, Deferred> {
        self.deferred.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Copies `len` bytes from `src` to `dst` when the list is submitted.
    ///
    /// Each copy is done at submission through the kernel, which reports a
    /// page that is not there instead of faulting (`copy_mapped`), tells
    /// the write watch and the guards, and ends the refreshes gathered so
    /// far: a call into the kernel for some 480 bytes, 14,042 times a frame
    /// in one run (6.8 MB; "moves 19 ms" with the refreshes' own reads).
    pub(crate) fn defer_copy(&self, dst: *mut u8, src: *const u8, len: usize, from: StepFrom) {
        crate::lighting_probe::trace::write(self, "deferred_copy", dst as u64, len as u64, None);
        let mut deferred = self.deferred();
        deferred
            .copies
            .push(Step::Copy(dst as usize, src as usize, len, from));
        deferred.refreshed.clear();
        self.refresh_epoch.fetch_add(1, Ordering::Relaxed);
    }

    /// `len` bytes of the host copy `shadow` from title
    /// address `address`, copied on the card where the list stands into its
    /// device-local constants buffer: the GPU address of the bytes there (on
    /// 256 bytes, for a constant buffer view), or `None` (no buffer, no room).
    ///
    /// A fill of upload memory reads title memory on the CPU at submission,
    /// and a submission whose fill reads what a flight's shaders write waits
    /// for the flight to land (52-80 ms a frame in the world, one table
    /// constant buffer of 512 bytes). Read on the card, behind the flight (on
    /// the same host queue by its order, on the other by a wait for what the
    /// list's copies on the card read, [`meet`]), those bytes are what the
    /// shaders wrote without the wait; title writes to them reach the copy
    /// first, through its refresh.
    pub(crate) fn card_constants(
        &self,
        shadow: &crate::shadow::Shadow,
        address: u64,
        len: u64,
    ) -> Option<u64> {
        let (buffer, at) = self.card_constants_at(shadow, address, len)?;
        // SAFETY: a live buffer.
        Some(unsafe { buffer.GetGPUVirtualAddress() } + at)
    }

    /// [`Self::card_constants`], as the buffer and the byte in it (on 256
    /// bytes) the copy is at: what a raw view of the bytes is made from (a
    /// table's constants, `crate::draw`).
    pub(crate) fn card_constants_at(
        &self,
        shadow: &crate::shadow::Shadow,
        address: u64,
        len: u64,
    ) -> Option<(ID3D12Resource, u64)> {
        const SIZE: u64 = 1 << 20;
        let host = host()?;
        let offset = shadow.offset_in(address)?;
        if len == 0 || shadow.left(address) < len {
            return None;
        }
        let room = len.next_multiple_of(256);
        self.mark_dirty(1 << 6);
        let mut c = self
            .card_constants
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if c.is_none() {
            let buffer = host.uav_buffer(Pool::Bind, SIZE)?;
            name(&buffer, || "list constants on the card".into());
            *c = Some((buffer, 0, false));
        }
        let (buffer, used, readable) = c.as_mut()?;
        let buffer: &ID3D12Resource = buffer;
        if *used + room > SIZE {
            return None;
        }
        let at = *used;
        *used += room;
        // Read as a constant buffer (a root view) and through a raw view (a
        // table's constants): every read state a shader's buffer takes.
        let constants = D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER
            | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
            | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        // SAFETY: an open list; both buffers are live and the ranges inside
        // them (checked above).
        unsafe {
            let mut before = [
                D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    ..Default::default()
                },
                D3D12_RESOURCE_BARRIER::default(),
            ];
            let before_len = if *readable {
                before[1] = transition(buffer, constants, D3D12_RESOURCE_STATE_COPY_DEST);
                2
            } else {
                1
            };
            self.note_gpu_work();
            self.list.ResourceBarrier(&before[..before_len]);
            self.list
                .CopyBufferRegion(buffer, at, &shadow.buffer, offset, len);
            self.list.ResourceBarrier(&[transition(
                buffer,
                D3D12_RESOURCE_STATE_COPY_DEST,
                constants,
            )]);
            *readable = true;
            self.mark_dirty(1 << 5);
            self.card_reads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((
                    std::ptr::from_ref(shadow) as usize,
                    address as usize,
                    (address + len) as usize,
                ));
            Some((buffer.clone(), at))
        }
    }

    #[cfg(test)]
    pub(crate) fn padded_buffer_for_test(&self) -> ID3D12Resource {
        self.deferred().padded_roots.last().unwrap().buffer.clone()
    }

    /// Address-only root views can read beyond a tight copy. Keep the old
    /// 64 KiB zero extension in a list-owned slot for those binds. Copy from
    /// the shadow's start to preserve the low bits of a biased SRV address.
    pub(crate) fn padded_root(&self, shadow: &crate::shadow::Shadow, address: u64, srv: bool) -> Option<u64> {
        let offset = shadow.offset_in(address)?;
        let (start, len) = shadow.span();
        let from = if srv { 0 } else { offset };
        if len >= 1 << 16 {
            return None;
        }
        let mut root = crate::heaps::copies::Root::take()?;
        self.note_gpu_work();
        self.mark_dirty(1 << 5);
        self.card_reads.lock().unwrap_or_else(|e| e.into_inner()).push((
            std::ptr::from_ref(shadow) as usize,
            (start + from) as usize,
            (start + len) as usize,
        ));
        let read = D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER
            | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
            | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        // SAFETY: refresh holds the source. This list exclusively owns
        // the destination and retains it until its last submission lands.
        let gpu = unsafe {
            self.list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                ..Default::default()
            }]);
            self.list.CopyBufferRegion(&root.buffer, 0, &shadow.buffer, from, len - from);
            root.clear_tail(&self.list, len - from);
            self.list.ResourceBarrier(&[transition(&root.buffer, D3D12_RESOURCE_STATE_COPY_DEST, read)]);
            root.buffer.GetGPUVirtualAddress() + (offset - from)
        };
        self.deferred().padded_roots.push(root);
        Some(gpu)
    }

    /// [`copy_late`], at a title buffer copy the submission's plan takes to
    /// the card: both copies' ranges brought up to date, the destination's
    /// declared written by this submission, and the copy recorded for the
    /// list's prelude.
    fn copy_on_card(
        &self,
        source: &std::sync::Arc<crate::shadow::Shadow>,
        dest: &std::sync::Arc<crate::shadow::Shadow>,
        dst: usize,
        src: usize,
        len: usize,
        batch: &mut Batch,
    ) {
        let (Some(from), Some(to)) = (source.offset_in(src as u64), dest.offset_in(dst as u64))
        else {
            return;
        };
        // The source's title bytes around what the flights' shaders write.
        batch.add(source, src, len, Ask::sized(Who::Fill, len as u64));
        // The destination as title memory has it, then declared written:
        // what changes there is found after the flight and put back, as
        // for a shader's write (`Step::GpuWrite`).
        batch.add(dest, dst, len, Ask::sized(Who::Fill, len as u64));
        batch.flush_one(dest);
        {
            let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::Declare);
            dest.writing(dst, len);
        }
        self.card_declared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((dest.clone(), dst, len));
        CARD_COPIES.with(|c| {
            c.borrow_mut().push(CardCopy {
                src: source.clone(),
                from,
                dst: dest.clone(),
                to,
                len: len as u64,
            })
        });
    }

    /// The scratch chunk of this list in a GPU upload heap that holds
    /// `[dst, dst + len)`, and the offset there ([`fill_late`]).
    fn fill_chunk(&self, dst: usize, len: usize) -> Option<(ID3D12Resource, u64)> {
        let s = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        s.chunks
            .iter()
            .find(|(c, size)| c.card && c.data <= dst && dst + len <= c.data + *size as usize)
            .map(|(c, _)| (c.buffer.clone(), (dst - c.data) as u64))
    }

    /// Copies `len` bytes of title memory at `src` into the list's upload
    /// memory at `dst` when the list is submitted.
    /// (Or at the list's close, on the recording thread, for a table's
    /// constant view whose source is in the transient pool:
    /// `crate::fillclose`.)
    pub(crate) fn defer_fill(&self, dst: *mut u8, src: *const u8, len: usize, from: StepFrom) {
        // A piece's address is not memory: its system copy is read
        // (`crate::pieces`).
        let src = crate::pieces::readable(src as u64, len as u64, crate::pieces::Reader::Fill)
            as *const u8;
        let mut deferred = self.deferred();
        if deferred
            .at_close
            .hold(dst as usize, src as usize, len, from)
        {
            return;
        }
        deferred
            .copies
            .push(Step::Fill(dst as usize, src as usize, len, from));
    }

    /// Diagnostics: a bind of `pipeline` names `size` bytes of constants at
    /// title address `address` that the card reads in the heap view
    /// (`crate::constcheck`).
    #[cfg(feature = "diagnostics")]
    pub(crate) fn heap_constants(&self, address: u64, size: u32, pipeline: usize) {
        self.deferred().heap_constants.note(address, size, pipeline);
    }

    /// Diagnostics, with the fed heap's check: a bind reads `len` bytes at
    /// title address `address` of the fed heap (`crate::heapfeed::Reads`).
    #[cfg(feature = "diagnostics")]
    pub(crate) fn fed_read(&self, address: u64, len: u64, ask: crate::askwhy::Ask) {
        self.deferred().fed_reads.note(address, len, ask);
    }

    /// Brings `[address, address + len)` of a buffer's host copy up to date
    /// when the list is submitted (once per range until a title copy
    /// intervenes), keeping the copy alive until the list is reset.
    pub(crate) fn defer_refresh(
        &self,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: usize,
        len: usize,
        ask: Ask,
    ) {
        crate::lighting_probe::trace::write(self, "refresh_requested", address as u64, len as u64, Some(shadow));
        let mut deferred = self.deferred();
        let key = (std::sync::Arc::as_ptr(shadow) as usize, address, len);
        if deferred.refreshed.insert(key) {
            deferred
                .copies
                .push(Step::Refresh(shadow.clone(), address, len, ask));
        }
    }

    /// Brings exactly `[address, address + len)` of a buffer's host copy up
    /// to date when the list is submitted, copied whole (`Step::Exact`),
    /// once per range until a title copy intervenes; keeps the copy alive
    /// until the list is reset.
    pub(crate) fn defer_exact(
        &self,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: usize,
        len: usize,
        ask: Ask,
    ) {
        let mut deferred = self.deferred();
        // Apart from a plain refresh of the same range.
        let key = (
            std::sync::Arc::as_ptr(shadow) as usize,
            address,
            len | 1 << 63,
        );
        if deferred.refreshed.insert(key) {
            deferred
                .copies
                .push(Step::Exact(shadow.clone(), address, len, ask));
        }
    }

    /// Shaders of the list write `[address, address + len)` of a buffer's
    /// host copy: copied back into title memory once the list has run.
    pub(crate) fn defer_gpu_write(
        &self,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: usize,
        len: usize,
    ) {
        let mut deferred = self.deferred();
        let idx = deferred.copies.len();
        deferred
            .copies
            .push(Step::GpuWrite(shadow.clone(), address, len));
        deferred.gpu_writes.push(idx);
    }

    /// A read back: once the list has run, `rows` rows of `row` bytes go
    /// from `buffer` (rows 256-byte pitched, see `PlacedFootprint::host_rows`)
    /// to title memory at `dst`, pitched `pitch`. The buffer lives until
    /// the list is reset.
    pub(crate) fn defer_read_back(
        &self,
        buffer: ID3D12Resource,
        dst: *mut u8,
        [row, rows, pitch]: [usize; 3],
    ) {
        self.deferred()
            .backs
            .push((buffer, dst as usize, [row, rows, pitch]));
    }

    /// For `crate::copyback`: the textures the list moved into a write
    /// state since its reset, by resource, with their host copies.
    pub(crate) fn wrote(&self) -> Vec<(usize, std::sync::Arc<crate::resource::HostTexture>)> {
        self.deferred()
            .wrote
            .iter()
            .map(|(&k, c)| (k, c.clone()))
            .collect()
    }

    /// Whether the list moved a texture into a write state since its reset
    /// that `texture` names (by resource), or declared a range of a
    /// readback object written.
    pub(crate) fn wrote_any(&self, texture: impl Fn(usize) -> bool) -> bool {
        let d = self.deferred();
        !d.readbacks.is_empty() || d.wrote.keys().any(|&k| texture(k))
    }

    /// For `crate::copyback`: records the list that runs behind the
    /// submission this list ends (`record` fills it) and returns it closed.
    /// As for the prelude, the list is not executing: a host list is
    /// submitted again only once its last submission has run.
    pub(crate) fn record_behind(
        &self,
        record: impl FnOnce(&ID3D12GraphicsCommandList),
    ) -> Option<ID3D12CommandList> {
        let list = self
            .behind
            .get_or_init(|| host().and_then(|h| h.prelude_list(self.kind)))
            .as_ref()?;
        // SAFETY: as above; the caller records commands on live objects.
        let recorded = unsafe {
            self.open_side(LEASE_BEHIND, list).and_then(|()| {
                crate::cardzones::layer(list, false, "layer: copies back behind the lists");
                record(list);
                crate::cardzones::layer_close(list);
                list.Close()
            })
        };
        if let Err(e) = recorded {
            fail(format_args!(
                "a host list of texture copies back did not record ({e})"
            ));
        }
        self.closed_side(LEASE_BEHIND);
        list.cast().ok()
    }

    /// For `crate::copyback`: copies into textures' readback buffers
    /// recorded behind this submission of the list, counted once it has run
    /// (`read_backs`).
    pub(crate) fn defer_texture_backs(&self, backs: Vec<crate::copyback::Back>) {
        self.deferred().texture_backs.extend(backs);
    }

    /// For `crate::copyback`: the list declares `[address, address + len)`
    /// of the readback object whose copy is `shadow` written (shader
    /// writes, a copy into it): copied back behind its submission.
    pub(crate) fn note_readback(
        &self,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: usize,
        len: usize,
    ) {
        let end = address.saturating_add(len);
        if address == end {
            return;
        }
        let mut d = self.deferred();
        match d
            .readbacks
            .iter_mut()
            .find(|writes| std::sync::Arc::ptr_eq(&writes.shadow, shadow))
        {
            Some(writes) => writes.insert(address, end),
            None => {
                d.readbacks.push(crate::copyback::readbacks::Writes {
                    shadow: shadow.clone(),
                    ranges: vec![(address, end)],
                });
            }
        }
    }

    /// For `crate::copyback`: the readback objects' ranges the list
    /// declared written since its reset ([`HostList::note_readback`]).
    pub(crate) fn readback_writes(&self) -> Vec<crate::copyback::readbacks::Writes> {
        self.deferred().readbacks.clone()
    }

    /// For `crate::copyback`: copies of readback objects recorded behind
    /// this submission of the list, landed once it has run (`read_backs`).
    pub(crate) fn defer_readback_backs(&self, backs: Vec<crate::copyback::readbacks::Back>) {
        self.deferred().readback_backs.extend(backs);
    }

    #[cfg(test)]
    pub(crate) fn land_readbacks_for_test(&self) {
        read_backs(self);
    }

    /// Stores `what` (`bytes` of it) at `dst` once the list has run.
    pub(crate) fn defer_write(&self, dst: *mut u8, what: crate::queue::Written, bytes: usize) {
        self.deferred().writes.push((dst as usize, what, bytes));
    }

    /// The list ends at a bottom-of-pipe value write a queue may wait for
    /// (`crate::list`'s cut there): its submission signals the host queue's
    /// fence behind it, and the write counts from that signal.
    pub(crate) fn end_at_write(&self) {
        self.deferred().ends_at_write = true;
    }

    /// Whether [`HostList::end_at_write`] was said since the list's reset.
    pub(crate) fn ends_at_write(&self) -> bool {
        self.deferred().ends_at_write
    }

    /// A mapped upload range `(resource, offset_in_resource, data)` alive until
    /// the list is reset: suballocated from pooled write-combined `scratch` chunks
    /// when `size <= SCRATCH_CHUNK`, falling back to a dedicated upload buffer only
    /// for larger copies.
    pub(crate) fn upload_at(
        &self,
        host: &Host,
        size: u64,
    ) -> Option<(ID3D12Resource, u64, *mut u8)> {
        if size <= SCRATCH_CHUNK
            && let Some((buffer, offset, _, data)) = self.scratch_view(size)
        {
            return Some((buffer.to_owned(), offset, data));
        }
        let (buffer, data) = host.upload_buffer(Pool::Upload, size)?;
        name(&buffer, || format!("list upload {size:#x}"));
        self.deferred().hold_upload(buffer.clone(), size);
        Some((buffer, 0, data))
    }

    /// `len` bytes of upload memory (256-byte aligned) until the list is
    /// reset: the host GPU address and the CPU pointer.
    pub(crate) fn scratch(&self, len: u64) -> Option<(u64, *mut u8)> {
        self.scratch_at(len, false)
            .map(|(_, gpu, data)| (gpu, data))
    }

    /// As [`Self::scratch`], for a view of the bytes: the buffer they are
    /// in and their offset there, the host GPU address and the CPU pointer.
    ///
    /// The buffer is lent, not counted (no AddRef, and no Release when the
    /// caller is done: a count every recording thread's binds changed
    /// under vkd3d-proton). The list holds it until it is reset or released
    /// (`HostList::clear`: its chunks given back, its uploads let go), and
    /// that is done only with the list closed after its submissions ran,
    /// never while a recording call holds the list: within the caller's
    /// recording call the buffer lives. A caller that keeps it past that
    /// takes a count of its own (`InterfaceRef::to_owned`).
    #[allow(clippy::type_complexity)]
    pub(crate) fn scratch_view(
        &self,
        len: u64,
    ) -> Option<(
        windows::core::InterfaceRef<'_, ID3D12Resource>,
        u64,
        u64,
        *mut u8,
    )> {
        let (place, gpu, data) = self.scratch_at(len, true)?;
        let (buffer, offset) = place?;
        Some((buffer, offset, gpu, data))
    }

    /// [`Self::scratch`]; with `place`, also the buffer, lent as
    /// [`Self::scratch_view`] says, and the offset in it.
    #[allow(clippy::type_complexity)]
    fn scratch_at(
        &self,
        len: u64,
        place: bool,
    ) -> Option<(
        Option<(windows::core::InterfaceRef<'_, ID3D12Resource>, u64)>,
        u64,
        *mut u8,
    )> {
        // SAFETY: a buffer the list holds until its reset or release, which
        // a recording call that borrows the list does not see happen
        // ([`Self::scratch_view`]).
        let lent = |buffer: &ID3D12Resource| unsafe {
            windows::core::InterfaceRef::from_raw(std::ptr::NonNull::new_unchecked(buffer.as_raw()))
        };
        let host = host()?;
        let mut s = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        let len = len.max(1).next_multiple_of(256);
        if len > SCRATCH_CHUNK {
            let (buffer, data) = scratch_buffer(host, len)?;
            name(&buffer, || format!("list scratch {len:#x}"));
            // SAFETY: a live buffer.
            let gpu = unsafe { buffer.GetGPUVirtualAddress() };
            let place = place.then(|| (lent(&buffer), 0));
            self.deferred().hold_upload(buffer, len);
            return Some((place, gpu, data));
        }
        // The chunk in use while `len` fits in what is left of it, else the
        // next one (a list's first chunk may be a small one).
        while s.current < s.chunks.len() && s.used + len > s.chunks[s.current].1 {
            (s.current, s.used) = (s.current + 1, 0);
        }
        if s.current == s.chunks.len() {
            let size = if s.chunks.is_empty() && len <= SCRATCH_FIRST {
                SCRATCH_FIRST
            } else {
                SCRATCH_CHUNK
            };
            let chunk = take_chunk(host, size)?;
            s.chunks.push((chunk, size));
            s.used = 0;
        }
        let (data, gpu) = (s.chunks[s.current].0.data, s.chunks[s.current].0.gpu);
        let at = s.used;
        s.used += len;
        let place = place.then(|| (lent(&s.chunks[s.current].0.buffer), at));
        Some((place, gpu + at, (data + at as usize) as *mut u8))
    }

    /// The bytes of scratch chunks the list holds now (after a reset:
    /// none).
    #[allow(dead_code)]
    pub(crate) fn scratch_kept(&self) -> u64 {
        let scratch = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        scratch.chunks.iter().map(|c| c.1).sum()
    }

    /// The host address of the list's indirect-work budget, zeroed at each
    /// submission of the list from the first use after a reset on.
    pub(crate) fn budget(&self) -> Option<u64> {
        let (buffer, data) = self
            .budget
            .get_or_init(|| {
                let (b, d) = host()?.shared_buffer(Pool::Bind, 256)?;
                Some((b, d as usize))
            })
            .as_ref()?;
        let card = self
            .card_budget
            .get_or_init(|| self.make_card_budget(host()?.immediate_writes))
            .as_ref();
        let mut deferred = self.deferred();
        if !deferred.budget_zeroed {
            deferred.budget_zeroed = true;
            let at = *data;
            // SAFETY: the list's own mapped words, written before it runs.
            // The words after the budget hold what the clamp noted about the
            // list's last run (mesh dispatches: the largest group count
            // asked for, the groups asked in all; with the card's copy, as
            // the list's end copied them here): taken, then zeroed.
            deferred.copies.push(Step::Host(Box::new(move || unsafe {
                let words = at as *mut u32;
                let (largest, all) = (words.add(1).read_volatile(), words.add(2).read_volatile());
                MESH_GROUPS[0].fetch_max(u64::from(largest), Ordering::Relaxed);
                MESH_GROUPS[1].fetch_add(u64::from(all), Ordering::Relaxed);
                // Words 10..21 belong only to the mesh guard. The general
                // clamp totals below include split compute and budget cuts.
                if crate::indirect::mesh_guard_enabled() {
                    for (k, note) in MESH_GUARD.iter().enumerate() {
                        let n = words.add(BASE_BUDGET_WORDS + k).read_volatile();
                        if n != 0 {
                            note.fetch_add(u64::from(n), Ordering::Relaxed);
                        }
                    }
                }
                // Word 0: the budget the last run spent (with the card's
                // copy, as the list's end copied it here).
                let spent = u64::from(words.read_volatile());
                BUDGET_SPENT[0].fetch_max(spent, Ordering::Relaxed);
                if spent >= 1 << 29 {
                    BUDGET_SPENT[1].fetch_add(1, Ordering::Relaxed);
                }
                for (k, note) in CLAMP_NOTES.iter().enumerate() {
                    note.fetch_add(
                        u64::from(words.add(5 + k).read_volatile()),
                        Ordering::Relaxed,
                    );
                }
                // Words 7 and 8: the check of records executed as made
                // (`crate::indirect::record_check`).
                #[cfg(feature = "diagnostics")]
                {
                    let asked = &crate::indirect::EXEMPT_ASKED;
                    asked[0].fetch_add(u64::from(words.add(7).read_volatile()), Ordering::Relaxed);
                    asked[1].fetch_max(u64::from(words.add(8).read_volatile()), Ordering::Relaxed);
                    asked[2].fetch_max(u64::from(words.add(9).read_volatile()), Ordering::Relaxed);
                }
                for k in 0..budget_words() {
                    words.add(k).write_volatile(0);
                }
            })));
            drop(deferred);
            if let Some(card) = card {
                self.zero_card_budget(card);
            }
        }
        // SAFETY: a live buffer.
        Some(unsafe { card.unwrap_or(buffer).GetGPUVirtualAddress() })
    }

    /// The budget's words in the card's own memory, if the list can zero
    /// them itself (`WriteBufferImmediate`). The clamp charges them with
    /// atomics, at least two in a row for every clamp; in mapped memory on
    /// a card of its own each of them crosses the bus.
    fn make_card_budget(&self, flags: D3D12_COMMAND_LIST_SUPPORT_FLAGS) -> Option<ID3D12Resource> {
        // The interface alone does not guarantee support on this list.
        // None keeps the CPU-zeroed shared budget, including its clamps.
        if !supports_immediate(flags, self.kind) {
            return None;
        }
        if !draw_fast() {
            self.list.cast::<ID3D12GraphicsCommandList2>().ok()?;
        }
        let buffer = host()?.uav_buffer(Pool::Bind, 256)?;
        name(&buffer, || "indirect budget".to_owned());
        Some(buffer)
    }

    /// Records, before the list's first clamp, the zeroing of the card's
    /// copy of the budget: common, written as a copy, then left for
    /// unordered access until the list closes ([`HostList::card_budget_out`]).
    fn zero_card_budget(&self, card: &ID3D12Resource) {
        // SAFETY: a live buffer.
        let at = unsafe { card.GetGPUVirtualAddress() };
        let zeros = std::array::from_fn::<_, { BASE_BUDGET_WORDS + MESH_GUARD_WORDS }, _>(|i| {
            D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
                Dest: at + 4 * i as u64,
                Value: 0,
            }
        });
        let zeros = &zeros[..budget_words()];
        if draw_fast() {
            self.note_gpu_work();
            // SAFETY: an open `ID3D12GraphicsCommandList7` (inherits List2);
            // the buffer is the list's own and starts in the common state.
            unsafe {
                self.list.ResourceBarrier(&[transition(
                    card,
                    D3D12_RESOURCE_STATE_COMMON,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                )]);
                self.list7
                    .WriteBufferImmediate(zeros.len() as u32, zeros.as_ptr(), None);
                self.list.ResourceBarrier(&[transition(
                    card,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                )]);
            }
            return;
        }
        let Ok(list2) = self.list.cast::<ID3D12GraphicsCommandList2>() else {
            return;
        };
        self.note_gpu_work();
        // SAFETY: an open list; the buffer is the list's own and in the
        // common state at the start of every recording.
        unsafe {
            self.list.ResourceBarrier(&[transition(
                card,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )]);
            list2.WriteBufferImmediate(zeros.len() as u32, zeros.as_ptr(), None);
            self.list.ResourceBarrier(&[transition(
                card,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            )]);
        }
    }

    /// Before the list closes, if this recording charged the card's copy
    /// of the budget: its notes on mesh records go to the mapped words
    /// (read at the next submission), and it goes back to common.
    fn card_budget_out(&self) {
        if !self.deferred().budget_zeroed {
            return;
        }
        let (Some(Some(card)), Some(Some((mapped, _)))) =
            (self.card_budget.get(), self.budget.get())
        else {
            return;
        };
        self.note_gpu_work();
        // SAFETY: an open list; both buffers are the list's own. The
        // mapped one is promoted from common to the copy destination.
        unsafe {
            self.list.ResourceBarrier(&[transition(
                card,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            // The budget spent too, for the frame line (`BUDGET_SPENT`).
            self.list
                .CopyBufferRegion(mapped, 0, card, 0, 4 * budget_words() as u64);
            self.list.ResourceBarrier(&[transition(
                card,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_COMMON,
            )]);
        }
    }

    /// A device-local unordered-access buffer of at least `size` bytes for
    /// clamped indirect arguments, reused across executions and resets of the
    /// list. Smaller buffers replaced mid-list stay alive until
    /// [`HostList::reset`].
    pub(crate) fn indirect_scratch(&self, size: u64) -> Option<ID3D12Resource> {
        let needed = size.max(64 << 10);
        let mut slot = self.indirect_args.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((buffer, cap)) = &*slot
            && *cap >= needed
        {
            return Some(buffer.clone());
        }
        let prev = slot.as_ref().map_or(0, |(_, cap)| *cap);
        let alloc = prev
            .saturating_mul(2)
            .max(needed)
            .next_multiple_of(64 << 10);
        // A piece of a heap of ours (`crate::heaps`): a clamp writes a place
        // of it before the execution it is for fetches there.
        let host = host()?;
        let buffer = crate::heaps::buffer(
            &host.device,
            crate::heaps::Kind::Card,
            Pool::Bind,
            alloc,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        )
        .or_else(|| host.uav_buffer(Pool::Bind, alloc))?;
        name(&buffer, || format!("indirect arguments {alloc:#x}"));
        let old = slot.replace((buffer.clone(), alloc));
        drop(slot);
        if let Some((old_buf, _)) = old {
            self.keep(&old_buf);
        }
        Some(buffer)
    }

    /// A place of `size` bytes in the list's indirect scratch buffer
    /// ([`HostList::indirect_scratch`]) that no earlier clamp of this
    /// recording wrote: from where the last one's ended, in a bigger buffer
    /// when the one in use is full (nothing of this recording read that
    /// one). A clamp's write is ordered after nothing, so it must not land
    /// where an earlier execution of the list fetches. The buffer and the
    /// offset.
    pub(crate) fn indirect_slot(&self, size: u64) -> Option<(ID3D12Resource, u64)> {
        let at = self.deferred().indirect_used;
        let buffer = self.indirect_scratch(at.checked_add(size)?)?;
        self.deferred().indirect_used = at + size;
        Some((buffer, at))
    }

    /// The list uses the buffer object `object` (`crate::bufobj`) while a
    /// write lock on it is open: noted once per object, and counted.
    /// Whether this was the list's first such use of it.
    pub(crate) fn note_open_use(&self, object: &std::sync::Arc<crate::bufobj::Object>) -> bool {
        let mut d = self.deferred();
        if d.open_uses
            .iter()
            .any(|o| std::sync::Arc::ptr_eq(o, object))
        {
            return false;
        }
        d.open_uses.push(object.clone());
        drop(d);
        #[cfg(feature = "diagnostics")]
        crate::bufobj::used_open(object);
        true
    }

    /// Diagnostics (the repeat check): whether the list noted a use of
    /// `object` under an open write lock ([`HostList::note_open_use`]) not
    /// yet taken.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn noted_open_use(&self, object: &std::sync::Arc<crate::bufobj::Object>) -> bool {
        self.deferred()
            .open_uses
            .iter()
            .any(|o| std::sync::Arc::ptr_eq(o, object))
    }

    /// The buffer objects noted by [`HostList::note_open_use`] since the
    /// reset, taken (at the list's submission).
    pub(crate) fn take_open_uses(&self) -> Vec<std::sync::Arc<crate::bufobj::Object>> {
        std::mem::take(&mut self.deferred().open_uses)
    }

    /// What the list's refreshes are at: its number and how often
    /// `refreshed` was emptied since. While the key is the same, a refresh
    /// the list asked for is in `refreshed`.
    pub(crate) fn refresh_key(&self) -> (u64, u64) {
        (self.id(), self.refresh_epoch.load(Ordering::Relaxed))
    }

    /// Diagnostics (the repeat check): whether the list asked a refresh of
    /// `len` bytes at `address` of `shadow` since `refreshed` was last
    /// emptied.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn refresh_asked(
        &self,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: usize,
        len: usize,
    ) -> bool {
        self.deferred()
            .refreshed
            .contains(&(std::sync::Arc::as_ptr(shadow) as usize, address, len))
    }

    /// Holds host copy `shadow` (one whose card buffer is the layer's,
    /// `crate::shadow::Shadow::only_held`) until the list is reset, once
    /// however often it is asked: the copy holds its buffer, and the
    /// submission's plan counts it as read by the list. Whether this was
    /// the list's first hold of it. A copy asked again while it is at its
    /// place in `held_lately` takes no lock (a table's entries ask once per
    /// list and view, `crate::draw`'s `Seen`; root views, vertex buffers
    /// and the heap pass ask at their every use).
    pub(crate) fn hold_copy(&self, shadow: &std::sync::Arc<crate::shadow::Shadow>) -> bool {
        let copy = std::sync::Arc::as_ptr(shadow) as usize;
        // (A copy is its own line of memory at least: the bits above 6.)
        let lately = &self.held_lately[(copy >> 6) % HELD_LATELY];
        let first = if lately.load(Ordering::Relaxed) == copy {
            false
        } else {
            let mut deferred = self.deferred();
            let first = match deferred.copies_held.entry(copy) {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(shadow.clone());
                    true
                }
                std::collections::hash_map::Entry::Occupied(_) => false,
            };
            lately.store(copy, Ordering::Relaxed);
            first
        };
        #[cfg(feature = "diagnostics")]
        {
            use crate::descriptor::host::drawstat;
            drawstat::add(
                if first {
                    drawstat::COPIES_HELD
                } else {
                    drawstat::COPIES_HELD_AGAIN
                },
                1,
            );
        }
        first
    }

    /// The list's commands write `shadow`, a copy it holds
    /// ([`HostList::hold_copy`]): an upload into its buffer goes behind them
    /// ([`Host::copies_behind_writers`]).
    pub(crate) fn writes_copy(&self, shadow: &crate::shadow::Shadow) {
        self.deferred()
            .copies_written
            .insert(shadow.buffer.as_raw() as usize);
    }

    /// [`Shadow::owned_use`](crate::shadow::Shadow::owned_use) of every copy
    /// of `batch` over its span, by `who`, with the list's lock taken once:
    /// the batch is held until the list is reset (once however often it is
    /// asked).
    pub(crate) fn hold_owned_batch(
        &self,
        batch: &std::sync::Arc<OwnedBatch>,
        who: crate::askwhy::Who,
    ) {
        if batch.is_empty() {
            return;
        }
        let mut d = self.deferred();
        // Once per list: the batch is held once however often it is asked.
        if !d
            .held_batches
            .iter()
            .any(|b| std::sync::Arc::ptr_eq(b, batch))
        {
            d.held_batches.push(std::sync::Arc::clone(batch));
        }
        // The copies of the batch that the list already holds one by one are
        // not added again (they are held twice: once in the batch, once in
        // `copies_held`), but they are counted here so the diagnostics see
        // the same number as before.
        #[cfg(feature = "diagnostics")]
        {
            use crate::descriptor::host::drawstat;
            let first = batch
                .keys()
                .iter()
                .filter(|&&k| {
                    !d.copies_held.contains_key(&k)
                        && !d.held_batches.iter().any(|b| b.contains_key(k))
                })
                .count() as u64;
            if first != 0 {
                drawstat::add(drawstat::COPIES_HELD, first);
            }
            let again = batch.len() as u64 - first;
            if again != 0 {
                drawstat::add(drawstat::COPIES_HELD_AGAIN, again);
            }
            let _ = who;
        }
        #[cfg(not(feature = "diagnostics"))]
        let _ = who;
    }

    /// Diagnostics (the repeat check): whether the list holds `shadow`.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn holds_copy(&self, shadow: &std::sync::Arc<crate::shadow::Shadow>) -> bool {
        let key = std::sync::Arc::as_ptr(shadow) as usize;
        let d = self.deferred();
        d.copies_held.contains_key(&key) || d.held_batches.iter().any(|b| b.contains_key(key))
    }

    /// Transfer the scratch lease back to the pool only when the list is reset.
    pub(crate) fn hold_rt_scratch(&self, bytes: u64, resource: ID3D12Resource) {
        self.deferred().rt_scratch.push((bytes, resource));
    }

    /// Notes what this recording left for the reset to empty (`dirty`'s bits): written at the
    /// first of a kind only, as draws ask over and over.
    #[inline]
    fn mark_dirty(&self, bits: u16) {
        if self.dirty.load(Ordering::Relaxed) & bits != bits {
            self.dirty.fetch_or(bits, Ordering::Relaxed);
        }
    }

    /// Keeps `object` alive until the list is reset.
    pub(crate) fn keep(&self, object: &impl Interface) {
        let mut deferred = self.deferred();
        // Once per list: a pipeline and its root signature are named at
        // every change of pipeline, and one hold keeps them.
        if deferred.kept_ids.insert(object.as_raw() as usize) {
            deferred.kept.push(held(object));
        }
    }

    /// Keeps two objects alive until the list is reset under a single lock
    /// acquisition, avoiding back-to-back deferred mutex locks on pipeline binds.
    pub(crate) fn keep_pair(&self, first: &impl Interface, second: &impl Interface) {
        let mut deferred = self.deferred();
        if deferred.kept_ids.insert(first.as_raw() as usize) {
            deferred.kept.push(held(first));
        }
        if deferred.kept_ids.insert(second.as_raw() as usize) {
            deferred.kept.push(held(second));
        }
    }

    #[cfg(test)]
    pub(crate) fn kept_for_test(&self, object: &impl Interface) -> bool {
        self.deferred()
            .kept_ids
            .contains(&(object.as_raw() as usize))
    }

    /// Whether this is the list's first sight of `id` since its reset: the
    /// address of a thing alive that the list then holds as one
    /// ([`HostList::hold`]), among the objects' own ([`HostList::keep`]).
    pub(crate) fn first(&self, id: usize) -> bool {
        self.deferred().kept_ids.insert(id)
    }

    pub(crate) fn irradiance_call(&self, selector: Option<u32>, id: u64, offset: u64) -> bool {
        self.deferred().irradiance_pair.observe(selector, id, offset)
    }

    pub(crate) fn lighting_op(&self, label: String) {
        let mut d = self.deferred();
        if d.lighting_ops.len() < 256 {
            d.lighting_ops.push(label);
        } else if d.lighting_ops.len() == 256 {
            d.lighting_ops.push("overflow".to_owned());
        }
    }

    pub(crate) fn lighting_probe(&self, sample: crate::lighting_probe::Probe) {
        self.deferred().probes.push(sample);
    }

    /// Keeps `thing` until the list is reset (after it has run, or without
    /// running).
    pub(crate) fn hold(&self, thing: Box<dyn std::any::Any + Send>) {
        self.deferred().held.push(thing);
    }

    /// The title's occlusion queries on the list (`crate::query`).
    pub(crate) fn queries(&self) -> &crate::query::OnList {
        &self.queries
    }

    /// The list's number since its last reset ([`HostList::id`]).
    pub(crate) fn id(&self) -> u64 {
        self.id.load(Ordering::Relaxed)
    }

    /// What `crate::barriers` keeps of the list's draws and barrier calls.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn barrier_marks(&self) -> std::sync::MutexGuard<'_, crate::barriers::Marks> {
        self.barrier_marks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether this is the first time since the reset that the list asks
    /// about `key` (a texture to bring up to date).
    pub(crate) fn first_use(&self, key: usize) -> bool {
        self.deferred().textures.insert(key)
    }

    /// Runs `work` when the list is submitted, in order with its copies.
    /// `work` may write title memory (refreshes after it copy again).
    pub(crate) fn defer(&self, work: impl Fn() + Send + 'static) {
        let mut deferred = self.deferred();
        deferred.copies.push(Step::Run(Box::new(work)));
        deferred.refreshed.clear();
        self.refresh_epoch.fetch_add(1, Ordering::Relaxed);
    }

    /// As [`HostList::defer`], for work that writes only host memory.
    pub(crate) fn defer_host(&self, work: impl Fn() + Send + 'static) {
        self.deferred().copies.push(Step::Host(Box::new(work)));
    }

    /// As [`HostList::defer_host`], recording the title-memory range
    /// `[src, src + len)` read by `work` so late-wait / relay waits for
    /// in-flight writes to that range.
    pub(crate) fn defer_host_read(
        &self,
        src: *const u8,
        len: usize,
        work: impl Fn() + Send + 'static,
    ) {
        self.deferred()
            .copies
            .push(Step::HostRead(src as usize, len, Box::new(work)));
    }

    /// Runs the list's submission-time steps; refreshes go into `batch`
    /// (the title's big buffers, a 174 MB one among them, are read by most
    /// lists of a submission, through many ranges).
    fn run_deferred(&self, batch: &mut Batch, planned: &FastMap<usize, Planned>,
                    queue: usize, submission: u64, index: usize) {
        #[cfg(feature = "diagnostics")]
        use crate::copystat::{C, add};
        let _zone = jaxe_tracy::zone!("steps of a list");
        #[cfg(feature = "diagnostics")]
        crate::texlevels::submitted(std::ptr::from_ref(self) as usize, started());
        {
            let mut deferred = self.deferred();
            if !deferred.probes.is_empty() || !deferred.lighting_ops.is_empty() {
                let frame = crate::queue::presented() + 1;
                for probe in &mut deferred.probes { probe.submitted(frame); }
                crate::lighting_probe::trace::submitted(
                    frame, queue, submission, index, self.id(), &deferred.lighting_ops,
                );
            }
            // Fills held for a close that did not come; with the check,
            // those done at the close against their sources now.
            deferred.at_close.run(false);
            #[cfg(feature = "diagnostics")]
            deferred.at_close.check();
            // Diagnostics: the constants read in the heap view, as a fill
            // done now would copy them.
            #[cfg(feature = "diagnostics")]
            deferred.heap_constants.take();
            // Diagnostics, with the fed heap's check: what the list reads in
            // the fed heap against what went up, before this submission's
            // copies are sent.
            #[cfg(feature = "diagnostics")]
            deferred.fed_reads.check();
        }
        self.local_shadow.submitted();
        // Diagnostics: the pass recorder's executions on the list get their
        // submission (`crate::passrec`).
        #[cfg(feature = "diagnostics")]
        crate::passrec::submitted(self);
        self.card_declared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.card_closed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        for step in &self.deferred().copies {
            // The profiler's zone of the step, by kind (fine zones).
            let _zone = if jaxe_tracy::fine() {
                use jaxe_tracy::location as at;
                jaxe_tracy::Zone::at(match step {
                    Step::Copy(..) => at!("step: title buffer copy"),
                    Step::Fill(..) => at!("step: fill of upload memory"),
                    Step::Refresh(..) => at!("step: refresh"),
                    Step::Exact(..) => at!("step: exact refresh"),
                    Step::Run(_) => at!("step: work that may write title memory"),
                    Step::Host(_) | Step::HostRead(..) => at!("step: host work"),
                    Step::GpuWrite(..) => at!("step: shader writes declared"),
                })
            } else {
                jaxe_tracy::Zone::off()
            };
            // Timed only where it is counted (the CPU's copies, fills and
            // steps of ours): most steps are refreshes and shader-write
            // declarations, 14,000 a frame, and a clock read each was part
            // of a run's 2.3% of the submitting thread in the clock.
            let started = matches!(
                step,
                Step::Copy(..) | Step::Fill(..) | Step::Run(_) | Step::Host(_) | Step::HostRead(..)
            )
            .then(std::time::Instant::now);
            let since = || started.map_or(0, |s| s.elapsed().as_micros() as u64);
            let copied = match step {
                &Step::Copy(dst, src, len, made) => {
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::Copies, 1);
                        add(C::CopyBytes, len as u64);
                    }
                    #[cfg(not(feature = "diagnostics"))]
                    let _ = made;
                    // On the card, behind the flights ([`copy_late`]).
                    if let Some((source, dest, extra)) = (!planned.is_empty())
                        .then(|| match planned.get(&(step as *const Step as usize)) {
                            Some(Planned::Copy(a, b, _, _, extra)) => {
                                Some((a.clone(), b.clone(), extra.clone()))
                            }
                            _ => None,
                        })
                        .flatten()
                    {
                        self.copy_on_card(&source, &dest, dst, src, len, batch);
                        CARD_ORDER[0].fetch_add(1, Ordering::Relaxed);
                        CARD_ORDER[1].fetch_add(len as u64, Ordering::Relaxed);
                        // Other copies over the destination's bytes that the
                        // submission refreshes after the copy: the same.
                        for (other, a, b) in &extra {
                            self.copy_on_card(&source, other, *a, src + (a - dst), b - a, batch);
                            CARD_ORDER[8].fetch_add(1, Ordering::Relaxed);
                        }
                        #[cfg(feature = "diagnostics")]
                        crate::safecopy::count_step(made, crate::safecopy::how::CARD, len);
                        continue;
                    }
                    batch.writing(dst, len);
                    let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::Steps);
                    let read = crate::safecopy::step();
                    copy_mapped(dst as *mut u8, src as *const u8, len, true);
                    #[cfg(feature = "diagnostics")]
                    crate::safecopy::count_step(made, read.how(), len);
                    drop(read);
                    // With the submission's one asking: the journal learns it.
                    crate::watch::wrote(dst, len);
                    len
                }
                &Step::Fill(dst, src, len, made) => {
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::Copies, 1);
                        add(C::CopyBytes, len as u64);
                    }
                    #[cfg(not(feature = "diagnostics"))]
                    let _ = made;
                    // On the card, in the list's prelude ([`fill_late`]).
                    if let Some((shadow, chunk, at, from)) = (!planned.is_empty())
                        .then(|| match planned.get(&(step as *const Step as usize)) {
                            Some(Planned::Fill(shadow, chunk, at, from, ..)) => {
                                Some((shadow.clone(), chunk.clone(), *at, *from))
                            }
                            _ => None,
                        })
                        .flatten()
                    {
                        // The title's bytes there first (the refresh leaves
                        // what the shaders are writing alone); they go up
                        // ahead of the lists.
                        batch.add(&shadow, src, len, Ask::sized(Who::Fill, len as u64));
                        self.card_fills
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push((chunk, at, shadow, from, len as u64));
                        FILL_LATE[0].fetch_add(1, Ordering::Relaxed);
                        FILL_LATE[4].fetch_add(len as u64, Ordering::Relaxed);
                        #[cfg(feature = "diagnostics")]
                        crate::safecopy::count_step(made, crate::safecopy::how::CARD, len);
                        continue;
                    }
                    let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::Steps);
                    // Its source in place where views the runtime mapped
                    // show it (`crate::safecopy::read`).
                    let read = crate::safecopy::step();
                    copy_mapped(dst as *mut u8, src as *const u8, len, false);
                    #[cfg(feature = "diagnostics")]
                    crate::safecopy::count_step(made, read.how(), len);
                    drop(read);
                    len
                }
                Step::Refresh(shadow, address, len, ask) => {
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::Refreshes, 1);
                        add(C::RefreshBytes, *len as u64);
                    }
                    // What other copies' shaders write there, from them on
                    // the card behind the flights ([`refresh_late`]): those
                    // bytes closed to this copy's refreshes first (the
                    // refresh leaves them as they are), until this flight
                    // lands.
                    if !planned.is_empty()
                        && let Some(Planned::Refresh(pieces)) =
                            planned.get(&(step as *const Step as usize))
                    {
                        for (source, a, b) in pieces {
                            if let (Some(from), Some(to)) =
                                (source.offset_in(*a as u64), shadow.offset_in(*a as u64))
                            {
                                {
                                    let _phase =
                                        crate::vmcalls::enter(crate::vmcalls::Phase::Declare);
                                    shadow.closing(*a, b - a);
                                }
                                self.card_closed
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .push((shadow.clone(), *a, b - a, source.clone()));
                                CARD_COPIES.with(|c| {
                                    c.borrow_mut().push(CardCopy {
                                        src: source.clone(),
                                        from,
                                        dst: shadow.clone(),
                                        to,
                                        len: (b - a) as u64,
                                    })
                                });
                                CARD_ORDER[4].fetch_add((b - a) as u64, Ordering::Relaxed);
                            }
                        }
                        CARD_ORDER[3].fetch_add(1, Ordering::Relaxed);
                        if !shadow.carded() {
                            CARD_ORDER[9].fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    batch.add(shadow, *address, *len, *ask);
                    continue;
                }
                Step::Exact(shadow, address, len, ask) => {
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::Refreshes, 1);
                        add(C::RefreshBytes, *len as u64);
                    }
                    batch.add_exact(shadow, *address, *len, *ask);
                    continue;
                }
                Step::Run(work) | Step::Host(work) | Step::HostRead(_, _, work) => {
                    if matches!(step, Step::Run(_)) {
                        batch.title_written();
                    }
                    let phase = crate::vmcalls::enter(crate::vmcalls::Phase::Steps);
                    work();
                    drop(phase);
                    // It wrote title memory, where is not known here: the
                    // submission's one asking ends, later refreshes ask anew.
                    if matches!(step, Step::Run(_)) {
                        crate::watch::ask_once_end();
                    }
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::Runs, 1);
                        add(C::RunUs, since());
                    }
                    continue;
                }
                Step::GpuWrite(shadow, address, len) => {
                    // The shaders start from the title's data: this copy's
                    // pending refresh first. The other copies' wait for
                    // the next flush of all (flushing all of them at every
                    // range a dispatch writes made thousands of write-watch
                    // askings a frame).
                    if batch.has(shadow) {
                        let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::RefreshOne);
                        batch.flush_one(shadow);
                    }
                    #[cfg(feature = "diagnostics")]
                    let snapshot = std::time::Instant::now();
                    let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::Declare);
                    shadow.writing(*address, *len);
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::GpuWrites, 1);
                        add(C::SnapshotUs, snapshot.elapsed().as_micros() as u64);
                    }
                    continue;
                }
            };
            PREPARING[0].fetch_add(since(), Ordering::Relaxed);
            PREPARING[1].fetch_add(copied as u64, Ordering::Relaxed);
        }
    }
}

/// A submission's refreshes of host copies run on several threads, a copy
/// to a thread, when a flush holds four or more.
///
/// A submission brings some sixty copies up to date: for each, the pages
/// the title wrote are asked for and read through the kernel into the
/// copy. One after the other on the submitting thread that was the frame
/// line's "copies", 45-50 ms a frame, and the copies have nothing to do
/// with one another: each refresh writes its own copy and its own notes,
/// and reads title memory. So the copies of a flush are spread over the
/// threads kept for the snapshots (`crate::shadow::wide`). The write-watch
/// journal and the guards are behind their own locks, as they are for the
/// title's threads.
const WIDE_FROM: usize = 4;

/// Since the last frame-rate line: flushes spread
/// over threads, their wall time (us), their jobs (a copy each), the jobs'
/// summed time, the longest job of each flush summed, and the time the
/// submitting thread spent in jobs itself.
static WIDE_REFRESH: [std::sync::atomic::AtomicU64; 6] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 6];

/// A submission's refreshes not done yet, merged per buffer copy into the
/// range that covers them: done before a step that writes title memory or
/// gives a range to shaders, and before the lists run.
///
/// Also the textures brought up to date in the submission so far: most
/// lists of a world submission sample the same textures, and a texture in
/// physical-page memory is hashed whole each time it is checked. Checked
/// once, it is checked again only after a step that writes title memory.
#[derive(Default)]
struct Batch {
    pages: Option<RefreshPages>,
    refreshes: Vec<Gathered>,
    /// Where each copy (by address) is in `refreshes`: the list that makes
    /// the heap's buffers ready adds some 4,100 copies, and searching them
    /// for every refresh of a submission was tens of millions of
    /// comparisons a frame.
    index: FastMap<usize, usize>,
}

/// What a batch has gathered for one copy.
struct Gathered {
    shadow: std::sync::Arc<crate::shadow::Shadow>,
    /// The span that covers its plain refreshes (`Step::Refresh`; `from >
    /// to`: none).
    from: usize,
    to: usize,
    /// The ranges to bring up to date exactly (`Step::Exact`).
    exact: Vec<(usize, usize)>,
    /// With `JAXE_ASK_WHY=1`: the plain refreshes (address, bytes, who
    /// asked) and the exact ones (`crate::askwhy`), in order.
    #[cfg(feature = "diagnostics")]
    members: Vec<(usize, usize, Ask)>,
    #[cfg(feature = "diagnostics")]
    exact_members: Vec<(usize, usize, Ask)>,
}

#[derive(Default)]
struct RefreshPages {
    by_page: FastMap<usize, Vec<usize>>,
    count: usize,
}

impl RefreshPages {
    fn insert(&mut self, key: usize, from: usize, to: usize) -> bool {
        if from >= to {
            return true;
        }
        let first = from >> 16;
        let last = (to - 1) >> 16;
        self.count += last - first + 1;
        if self.count > 16384 || last - first >= 256 {
            return false;
        }
        for page in first..=last {
            self.by_page.entry(page).or_default().push(key);
        }
        true
    }
    fn build(items: &[Gathered]) -> Option<Self> {
        let mut pages = Self::default();
        for r in items {
            let key = std::sync::Arc::as_ptr(&r.shadow) as usize;
            if !pages.insert(key, r.from, r.to)
                || !r.exact.iter().all(|&(a, b)| pages.insert(key, a, b))
            {
                return None;
            }
        }
        Some(pages)
    }
}

#[test]
fn refresh_pages_span_boundaries_and_refuse_wide_ranges() {
    let mut p = RefreshPages::default();
    assert!(p.insert(7, 65535, 65537));
    assert!(p.insert(8, 65536, 131072));
    assert_eq!(p.by_page[&0], vec![7]);
    assert_eq!(p.by_page[&1], vec![7, 8]);
    assert!(!p.by_page.contains_key(&2));
    assert!(!p.insert(9, 0, 257 << 16));
}

impl Batch {
    /// The copy's entry, made if it has none.
    fn entry(&mut self, shadow: &std::sync::Arc<crate::shadow::Shadow>) -> &mut Gathered {
        self.pages = None;
        let key = std::sync::Arc::as_ptr(shadow) as usize;
        let at = match self.index.get(&key) {
            Some(&at) => at,
            None => {
                self.index.insert(key, self.refreshes.len());
                self.refreshes.push(Gathered {
                    shadow: shadow.clone(),
                    from: usize::MAX,
                    to: 0,
                    exact: Vec::new(),
                    #[cfg(feature = "diagnostics")]
                    members: Vec::new(),
                    #[cfg(feature = "diagnostics")]
                    exact_members: Vec::new(),
                });
                self.refreshes.len() - 1
            }
        };
        &mut self.refreshes[at]
    }

    fn add(
        &mut self,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: usize,
        len: usize,
        ask: Ask,
    ) {
        let end = address + len;
        let r = self.entry(shadow);
        (r.from, r.to) = (r.from.min(address), r.to.max(end));
        #[cfg(feature = "diagnostics")]
        if crate::askwhy::on() {
            r.members.push((address, len, ask));
        }
        #[cfg(not(feature = "diagnostics"))]
        let _ = ask;
    }

    /// A range of `shadow`'s copy to bring up to date exactly
    /// (`Step::Exact`).
    fn add_exact(
        &mut self,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: usize,
        len: usize,
        ask: Ask,
    ) {
        let r = self.entry(shadow);
        r.exact.push((address, address + len));
        #[cfg(feature = "diagnostics")]
        if crate::askwhy::on() {
            r.exact_members.push((address, len, ask));
        }
        #[cfg(not(feature = "diagnostics"))]
        let _ = ask;
    }

    /// Whether a refresh of `shadow`'s copy is gathered.
    fn has(&self, shadow: &std::sync::Arc<crate::shadow::Shadow>) -> bool {
        self.index
            .contains_key(&(std::sync::Arc::as_ptr(shadow) as usize))
    }

    /// Before shaders are given a range of `shadow`'s copy: its pending
    /// refresh is done, the others stay pending.
    fn flush_one(&mut self, shadow: &std::sync::Arc<crate::shadow::Shadow>) {
        let Some(at) = self
            .index
            .remove(&(std::sync::Arc::as_ptr(shadow) as usize))
        else {
            return;
        };
        let gathered = self.refreshes.swap_remove(at);
        // The last entry took its place.
        if let Some(moved) = self.refreshes.get(at) {
            self.index
                .insert(std::sync::Arc::as_ptr(&moved.shadow) as usize, at);
        }
        Self::update(gathered);
    }

    /// Brings what was gathered for a copy up to date, timed.
    fn update(gathered: Gathered) {
        let Gathered {
            shadow, from, to, ..
        } = &gathered;
        // (Plain refreshes there were: `from` is their lowest address.)
        if from <= to {
            // Why it asks (`crate::askwhy`).
            #[cfg(feature = "diagnostics")]
            let why = !gathered.members.is_empty();
            #[cfg(feature = "diagnostics")]
            if why {
                crate::askwhy::begin();
            }
            let started = std::time::Instant::now();
            let copied = shadow.update(*from, to - from);
            let us = started.elapsed().as_micros() as u64;
            #[cfg(feature = "diagnostics")]
            if why {
                crate::askwhy::end(
                    shadow,
                    *from,
                    *to,
                    &gathered.members,
                    crate::askwhy::Unit::Update,
                );
            }
            #[cfg(feature = "diagnostics")]
            crate::copystat::range(*from, to - from, us, 0);
            PREPARING[0].fetch_add(us, Ordering::Relaxed);
            PREPARING[1].fetch_add(copied as u64, Ordering::Relaxed);
        }
        if !gathered.exact.is_empty() {
            let started = std::time::Instant::now();
            let (ranges, copied, busy) = shadow.take_exact(&gathered.exact);
            let us = started.elapsed().as_micros() as u64;
            #[cfg(feature = "diagnostics")]
            crate::rootsize::taken_exact(ranges, copied as u64, busy as u64, us);
            #[cfg(not(feature = "diagnostics"))]
            let _ = (ranges, busy);
            #[cfg(feature = "diagnostics")]
            if !gathered.exact_members.is_empty() {
                let low = gathered.exact.iter().map(|r| r.0).min().unwrap_or(0);
                let high = gathered.exact.iter().map(|r| r.1).max().unwrap_or(0);
                crate::askwhy::end(
                    shadow,
                    low,
                    high,
                    &gathered.exact_members,
                    crate::askwhy::Unit::Exact,
                );
            }
            PREPARING[0].fetch_add(us, Ordering::Relaxed);
            PREPARING[1].fetch_add(copied as u64, Ordering::Relaxed);
        }
    }

    // A mapped destination might alias an unrelated virtual address. Only
    // filter private, narrow writes. Unknown callbacks still flush everything.
    fn writing(&mut self, dst: usize, len: usize) {
        if self.refreshes.is_empty() || len == 0 {
            return;
        }
        let first = dst >> 16;
        let last = dst.saturating_add(len - 1) >> 16;
        if !crate::perf_flags::refresh_pages()
            || last - first >= 64
            || last >= usize::MAX >> 16
            || !crate::regions::pool_pages(first << 16, (last + 1) << 16)
                .is_some_and(|p| p.is_empty())
        {
            self.flush();
            return;
        }
        if self.pages.is_none() {
            self.pages = RefreshPages::build(&self.refreshes);
        }
        let Some(pages) = self.pages.as_ref() else {
            self.flush();
            return;
        };
        let keys: Vec<_> = (first..=last)
            .filter_map(|p| pages.by_page.get(&p))
            .flatten()
            .copied()
            .collect();
        for key in keys {
            if let Some(&idx) = self.index.get(&key) {
                let shadow = self.refreshes[idx].shadow.clone();
                self.flush_one(&shadow);
            }
        }
        crate::work::DEFERRED.fetch_add(self.refreshes.len() as u64, Ordering::Relaxed);
    }

    /// Before a step that writes title memory: pending refreshes are done
    /// first.
    fn title_written(&mut self) {
        self.flush();
    }

    fn flush(&mut self) {
        self.pages = None;
        let _zone = jaxe_tracy::zone!("flush: refreshes");
        self.index.clear();
        let _phase = crate::vmcalls::enter(if self.refreshes.len() >= WIDE_FROM {
            crate::vmcalls::Phase::RefreshWide
        } else {
            crate::vmcalls::Phase::RefreshSmall
        });
        // One write-watch asking for the copies that lie close together,
        // not one per copy.
        let ahead = self.refreshes.len() > 1;
        if ahead {
            let started = std::time::Instant::now();
            let ranges: Vec<(usize, usize)> = self
                .refreshes
                .iter()
                .filter(|r| r.from <= r.to && !r.shadow.unwatched())
                .map(|r| (r.from, r.to))
                .collect();
            crate::watch::ask_ahead(&ranges);
            PREPARING[0].fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        }
        let total_bytes: usize = self
            .refreshes
            .iter()
            .map(|r| {
                r.to.saturating_sub(r.from)
                    + r.exact
                        .iter()
                        .map(|&(a, b)| b.saturating_sub(a))
                        .sum::<usize>()
            })
            .sum();
        if self.refreshes.len() >= WIDE_FROM
            && (total_bytes >= (256 << 10) || self.refreshes.len() >= 16)
        {
            // Each copy on its own, several at a time: a copy's refresh
            // writes that copy and reads title memory, nothing of another's.
            // The time counted is the time it took, not the threads' sum.
            let started = std::time::Instant::now();
            let before = PREPARING[0].load(Ordering::Relaxed);
            // Diagnostics ([`WIDE_REFRESH`]): each job's time, the longest,
            // and the submitting thread's own share.
            let me = std::thread::current().id();
            let times = std::sync::Arc::new([const { std::sync::atomic::AtomicU64::new(0) }; 3]);
            let n = self.refreshes.len() as u64;
            let jobs: Vec<Box<dyn FnOnce() + Send>> = self
                .refreshes
                .drain(..)
                .map(|gathered| {
                    let times = times.clone();
                    Box::new(move || {
                        let at = std::time::Instant::now();
                        Self::update(gathered);
                        let us = at.elapsed().as_micros() as u64;
                        times[0].fetch_add(us, Ordering::Relaxed);
                        times[1].fetch_max(us, Ordering::Relaxed);
                        if std::thread::current().id() == me {
                            times[2].fetch_add(us, Ordering::Relaxed);
                        }
                    }) as Box<dyn FnOnce() + Send>
                })
                .collect();
            crate::shadow::wide_run(jobs);
            let wall = started.elapsed().as_micros() as u64;
            for (i, v) in [
                1,
                wall,
                n,
                times[0].load(Ordering::Relaxed),
                times[1].load(Ordering::Relaxed),
                times[2].load(Ordering::Relaxed),
            ]
            .into_iter()
            .enumerate()
            {
                WIDE_REFRESH[i].fetch_add(v, Ordering::Relaxed);
            }
            let summed = PREPARING[0].load(Ordering::Relaxed).saturating_sub(before);
            PREPARING[0].fetch_sub(
                summed.saturating_sub(started.elapsed().as_micros() as u64),
                Ordering::Relaxed,
            );
        } else {
            for gathered in self.refreshes.drain(..) {
                Self::update(gathered);
            }
        }
        if ahead {
            crate::watch::ask_ahead_done();
        }
    }
}

/// Copies title memory at submission. The ranges were checked against their
/// resources when recorded, but the title may since have unmapped pages of
/// them (tiled memory, page mappings), which read as zeros here; a title
/// destination (`title_dst`) that is not all mapped is left alone.
///
/// The source is read through the kernel (`ReadProcessMemory`), which
/// reports an unmapped page instead of faulting. Asking `VirtualQuery` first
/// cost about 2 ms per copy in the title's big pools (it walks the page
/// tables to the region's end), which made copies run at 100-200 MB/s.
#[track_caller]
pub(crate) fn copy_mapped(dst: *mut u8, src: *const u8, len: usize, title_dst: bool) {
    let _zone = jaxe_tracy::zone_fine!("copy of title memory");
    // A title copy to or from a piece's address (`crate::pieces`) is made
    // on the card (`crate::list` `copy_owned`); here it is refused.
    if title_dst
        && (crate::pieces::holds(dst as u64, len as u64)
            || crate::pieces::holds(src as u64, len as u64))
    {
        crate::pieces::refused(crate::pieces::Refused::TitleCopy, dst as u64, len as u64);
        return;
    }
    // Into a live piece's system copy: the piece does not see it (counted).
    #[cfg(feature = "diagnostics")]
    if title_dst {
        crate::pieces::ours(dst as usize, len, crate::pieces::Ours::TitleCopy);
    }
    // A source in a buffer the GPU owns (`crate::wcheap`): its bytes there
    // are not the GPU's; counted by reader.
    if crate::regions::touches_taken(src as usize, len) {
        crate::regions::stale_read(src as usize, len, std::panic::Location::caller());
    }
    copy_mapped_bytes(dst, src, len, title_dst);
}

/// Refresh only the CPU-owned slices of a mirror. The range walker holds
/// the ownership read lock, so do not call copy_mapped's lookup again.
pub(super) fn refresh_mirror(
    dst: *mut u8,
    from: usize,
    to: usize,
    mut changed: impl FnMut(usize, usize),
) -> usize {
    let _zone = jaxe_tracy::zone_fine!("refresh of title memory");
    crate::regions::refresh_mirror(from, to, |a, b| {
        #[cfg(feature = "diagnostics")]
        crate::regions::read(a, b);
        copy_mapped_bytes(dst.wrapping_add(a - from), a as *const u8, b - a, false);
        changed(a, b);
    })
}

fn copy_mapped_bytes(dst: *mut u8, src: *const u8, len: usize, title_dst: bool) {
    if len == 0 {
        return;
    }
    #[cfg(feature = "diagnostics")]
    crate::regions::read_any(src as usize, len);
    #[cfg(feature = "diagnostics")]
    if title_dst {
        crate::regions::into(dst as usize, len);
    }
    // A title destination that is not all mapped is left alone. Asking
    // Windows first (`VirtualQuery`) walks the page tables to the end of
    // the destination's region: in the title's big blocks that is
    // milliseconds a copy, and it was a seventh of the submitting thread's
    // time in gameplay (one run: 71 of 500 looks). The kernel's copy below
    // says the same when it fails, so the question is only asked then.
    // The kernel writes the destination: it must not be guarded. Its
    // consumers are told when this is dropped, at the function's end,
    // whichever way below the bytes went in.
    let _written = title_dst.then(|| {
        // A title copy carried out in title memory: buffer objects of
        // `crate::bufobj`'s class there leave it.
        crate::bufobj::layer_writes(dst as usize, len);
        crate::watch::writing(dst as usize, len)
    });
    #[cfg(feature = "diagnostics")]
    let moved = std::time::Instant::now();
    // Into title memory: through the kernel (its protection is the
    // title's, or ours just given back; `crate::safecopy` reads in place
    // only into memory of ours).
    let whole = read_to(src, dst, len, !title_dst);
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(
        crate::copystat::C::MoveUs,
        moved.elapsed().as_micros() as u64,
    );
    if whole {
        return;
    }
    // The copy failed: a source page is not there, or the destination is
    // not all mapped. Then the destination stays as it is (the kernel may
    // have written its first pages).
    if title_dst && !crate::texture::committed(dst, len) {
        return;
    }
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(crate::copystat::C::Fallbacks, 1);
    #[cfg(feature = "diagnostics")]
    let sparse = std::time::Instant::now();
    if !title_dst && len >= 64 << 10 {
        read_sparse(src, dst, len);
    } else {
        read_pieces(src, dst, len, !title_dst);
    }
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(
        crate::copystat::C::SparseUs,
        sparse.elapsed().as_micros() as u64,
    );
}

/// After a failed bulk read into host memory, skip contiguous holes. Never
/// cache the query across copies: the title may remap the same address.
fn read_sparse(src: *const u8, dst: *mut u8, len: usize) {
    let _zone = jaxe_tracy::zone!("read around unmapped pages");
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, VirtualQuery,
    };
    let mut offset = 0;
    while offset < len {
        let at = src.wrapping_add(offset);
        let to = dst.wrapping_add(offset);
        let remaining = len - offset;
        // SAFETY: the query inspects an address and fills a local structure.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let size = unsafe { VirtualQuery(at.cast(), &mut info, size_of_val(&info)) };
        let n = (info.BaseAddress as usize)
            .saturating_add(info.RegionSize)
            .saturating_sub(at as usize)
            .min(remaining);
        if size != size_of_val(&info) || n == 0 {
            read_pieces(at, to, remaining, true);
            break;
        }
        // Diagnostics: a guard page in a copy's range (a thread's stack
        // beside title memory), said once per region.
        #[cfg(feature = "diagnostics")]
        if info.State == MEM_COMMIT
            && info.Protect & windows_sys::Win32::System::Memory::PAGE_GUARD != 0
        {
            static SAID: Mutex<Vec<usize>> = Mutex::new(Vec::new());
            let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
            if said.len() < 64 && !said.contains(&(info.AllocationBase as usize)) {
                said.push(info.AllocationBase as usize);
                tracing::debug!(
                    copy = format_args!("{:#x}+{:#x}", src as usize, len),
                    region =
                        format_args!("{:#x}+{:#x}", info.BaseAddress as usize, info.RegionSize),
                    allocation = format_args!("{:#x}", info.AllocationBase as usize),
                    "title memory copies: a copy spans a guard page, read as zeros (said once per region, the first 64)"
                );
            }
        }
        // A guard page (a thread's stack beside title memory)
        // holds nothing of the title's GPU data: zeros, without touching it
        // (reading it takes the guard off, or overflows a stack). Two runs
        // found copies of title memory reaching ten guard pages at
        // the bottom of thread stacks (a window at 0, windows in the low
        // heaps), each read through the kernel.
        let guard = info.Protect & windows_sys::Win32::System::Memory::PAGE_GUARD != 0;
        if info.State != MEM_COMMIT || info.Protect == PAGE_NOACCESS || guard {
            #[cfg(feature = "diagnostics")]
            crate::copystat::add(crate::copystat::C::Unmapped, n as u64);
            // SAFETY: this path is only used with a writable host destination.
            unsafe { to.write_bytes(0, n) };
        } else if !read(at, to, n) {
            // A mapping may change between query and read.
            read_pieces(at, to, n, true);
        }
        offset += n;
    }
}

fn read_pieces(src: *const u8, dst: *mut u8, len: usize, in_place: bool) {
    // Something is unmapped: page by page (64 KiB, then 4 KiB in a piece
    // that fails), zeros for what cannot be read.
    for_pieces(src as usize, len, 64 << 10, |at, n| {
        let to = dst.wrapping_add(at - src as usize);
        if !read_to(at as *const u8, to, n, in_place) {
            for_pieces(at, n, 4 << 10, |at, n| {
                let to = dst.wrapping_add(at - src as usize);
                if !read_to(at as *const u8, to, n, in_place) {
                    #[cfg(feature = "diagnostics")]
                    crate::copystat::add(crate::copystat::C::Unmapped, n as u64);
                    // SAFETY: inside the destination, which is mapped.
                    unsafe { to.write_bytes(0, n) };
                }
            });
        }
    });
}

/// The stall watcher must be able to dump stacks even if a driver call
/// holds the line lock. Never call into D3D12 from this path.
pub(crate) fn relay_report() -> String {
    relay_report_for(&LINE)
}

fn relay_report_for(line: &Mutex<Line>) -> String {
    let Ok(line) = line.try_lock() else {
        return "relay: submission line unavailable".into();
    };
    let lists = line.lists;
    let settling = line.settling;
    let targets = line.landing_targets;
    let completed = line.landing_completed;
    let mut pending = 0;
    let mut first = [None; 2];
    for item in &line.line {
        if let Late::Run(flight) = item {
            pending += 1;
            first[flight.queue].get_or_insert(flight.fence);
        }
    }
    drop(line);
    let mut report = format!(
        "relay: {lists} lists (limit {LATE_MOST}), landing in progress {settling}, {pending} queued flights, first queued fences graphics {:?}, compute {:?}",
        first[crate::queues::GRAPHICS],
        first[crate::queues::COMPUTE]
    );
    if settling {
        // D3D12 returns UINT64_MAX on removal. Do not describe that value
        // as normal progress, or guess an HRESULT from it.
        let [graphics, compute] =
            targets.map(|f| f.map_or_else(|| "none".into(), |v| v.to_string()));
        let [g, c] = completed.map(|v| match v {
            u64::MAX => "UINT64_MAX (removal signal)".into(),
            _ => v.to_string(),
        });
        report.push_str(&format!(
            ", landing targets graphics {graphics}, compute {compute}, completed before landing graphics {g}, compute {c}"
        ));
    }
    report
}

#[test]
fn card_event_distinguishes_timeout_from_completion() {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::SetEvent;
    // SAFETY: this test owns the auto-reset event until close.
    unsafe {
        let event = CreateEventW(None, false, false, None).unwrap();
        assert!(!card_event_ready(event, 0, "test"));
        SetEvent(event).unwrap();
        assert!(card_event_ready(event, 0, "test"));
        assert!(!card_event_ready(event, 0, "test"));
        CloseHandle(event).unwrap();
    }
}

/// The flights in `line`, oldest first.
fn flights_of(line: &Line) -> Vec<&Flight> {
    line.line
        .iter()
        .filter_map(|l| match l {
            Late::Run(flight) => Some(flight),
            _ => None,
        })
        .collect()
}

/// Says `flights` (oldest first, the order they land in; each host queue
/// runs its own in that order): their numbers, then each one's lists in
/// the order they run, each with its
/// pipelines (the title's programs it binds, and of the layer's own passes
/// the host ray-tracing builds and position copies) and, for the
/// first `noted` flights in a diagnostics build, the commands it noted
/// (`JAXE_D3D12_DRED`). `what` heads every line; `error` says them as
/// errors, else as warnings.
fn say_flights(flights: &[&Flight], what: &str, noted: usize, error: bool) {
    macro_rules! say {
        ($($t:tt)*) => {
            if error { tracing::error!($($t)*) } else { tracing::warn!($($t)*) }
        };
    }
    let numbers: Vec<u64> = flights.iter().map(|f| f.number).collect();
    say!(
        "{what}: {} flights, oldest first (the order they land in): submissions {numbers:?}",
        flights.len()
    );
    for (i, f) in flights.iter().enumerate() {
        #[cfg(not(feature = "diagnostics"))]
        let _ = (i, noted);
        for (k, &n) in f.order.iter().enumerate() {
            let Some(list) = f.lists.get(n).map(crate::list::Detached::host) else {
                continue;
            };
            let pipelines = list
                .pipelines
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            #[cfg(feature = "diagnostics")]
            let notes = list.notes.lock().unwrap_or_else(|e| e.into_inner());
            #[cfg(feature = "diagnostics")]
            let count = format!("{} commands noted, ", notes.len());
            #[cfg(not(feature = "diagnostics"))]
            let count = "";
            say!(
                "{what}, submission {} ({} queue, fence {}), list {n} ({} of {} as they run): {count}pipelines {pipelines:?}",
                f.number,
                crate::queues::name(f.queue),
                f.fence,
                k + 1,
                f.order.len()
            );
            #[cfg(feature = "diagnostics")]
            if i < noted {
                for note in notes.iter().take(400) {
                    say!(
                        "{what}, submission {}, list {n} command: {}",
                        f.number,
                        note.0.chars().take(6000).collect::<String>()
                    );
                }
            }
        }
    }
}

/// Diagnostics: the flights the card has not finished, as the line holds
/// them now, each with its lists' pipelines and host queue, and the first
/// one's noted commands (each host queue runs its flights in order, so the
/// card stands in that one or in the first of the other queue's). Said
/// when a wait for the card does not end ([`wait_card`]).
#[cfg(feature = "diagnostics")]
fn unfinished_flights() {
    let Ok(line) = LINE.try_lock() else {
        tracing::warn!("unfinished: submission line unavailable");
        return;
    };
    let flights = flights_of(&line);
    if flights.is_empty() {
        tracing::warn!("unfinished: no flight in the line");
        return;
    }
    say_flights(&flights, "unfinished", 1, false);
}

/// A failed OS wait must never authorize reading GPU-owned memory.
fn card_event_ready(event: HANDLE, timeout_ms: u32, what: &str) -> bool {
    use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    // SAFETY: the caller keeps the event alive for the entire wait.
    match unsafe { WaitForSingleObject(event, timeout_ms) } {
        WAIT_OBJECT_0 => true,
        WAIT_TIMEOUT => false,
        status => {
            let error = std::io::Error::last_os_error();
            fail(format_args!(
                "GPU event wait failed for {what} ({status:?}, {error})"
            ))
        }
    }
}

/// Diagnostics: the rest of a wait for the card that already took long, in
/// 1 s slices; a removed host device ends the run here. With vkd3d-proton's
/// fault report or breadcrumbs on (`VKD3D_CONFIG=fault`, `breadcrumbs`) a
/// removed device's fences stay where they were (its `command.c`,
/// `d3d12_device_removed_unblocks_fences`), so the wait would never end.
#[cfg(feature = "diagnostics")]
fn wait_long(event: HANDLE, what: &str) {
    loop {
        if card_event_ready(event, 1000, what) {
            return;
        }
        if let Some(host) = host() {
            check_wait_device(host, what);
        }
    }
}

fn check_wait_device(host: &Host, what: &str) {
    // SAFETY: a plain query.
    if let Err(reason) = unsafe { host.device.GetDeviceRemovedReason() } {
        fail_with_reason(
            format_args!("host GPU device removed while {what} waited for the card"),
            Some(reason),
        );
    }
}

/// Waits for `event`, which the card sets at a fence value. With the
/// debugging aids, a wait of more than 10 s is said (once per wait, and
/// again when it ends): a title that stops making frames with no other
/// line then shows whether the card is what it waits for (a shader that
/// does not end, a fence nothing signals) or not; a removed device found
/// after that ends the run ([`wait_long`]).
fn wait_card(event: HANDLE, what: &'static str) {
    // Includes relay and synchronous submission waits. A slow GPU alone
    // cannot identify paging. The controller also requires memory pressure.
    let start = crate::cardmem::auto::enabled().then(std::time::Instant::now);
    wait_card_inner(event, what);
    if start.is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(100)) {
        crate::cardmem::auto::stall();
    }
}

fn wait_card_inner(event: HANDLE, what: &'static str) {
    #[cfg(feature = "diagnostics")]
    {
        let started = std::time::Instant::now();
        if card_event_ready(event, 10_000, what) {
            return;
        }
        tracing::warn!(what, "card wait: not ended after 10 s");
        let hang_said = host().is_some_and(|host| say_hang(host, what));
        unfinished_flights();
        wait_long(event, what);
        let ms = started.elapsed().as_millis() as u64;
        tracing::warn!(what, ms, "card wait: ended after all");
        if hang_said {
            say_answered(what, ms);
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    {
        // Release builds wait in 1 s slices so a removed host device ends immediately with a clear
        // reason in the log instead of hanging indefinitely (ported from upstream, GPL-3.0-or-later).
        let started = std::time::Instant::now();
        let mut said = false;
        let mut hang_said = false;
        loop {
            if card_event_ready(event, 1000, what) {
                if said {
                    let ms = started.elapsed().as_millis() as u64;
                    tracing::warn!(what, ms, "card wait: ended after all");
                    if hang_said {
                        say_answered(what, ms);
                    }
                }
                return;
            }
            let Some(host) = host() else {
                continue;
            };
            if !said && started.elapsed() >= std::time::Duration::from_secs(10) {
                said = true;
                // SAFETY: plain queries.
                let done = host
                    .fences
                    .each_ref()
                    .map(|f| unsafe { f.GetCompletedValue() });
                let sent = [
                    host.signalled[0].load(Ordering::Acquire),
                    host.signalled[1].load(Ordering::Acquire),
                ];
                tracing::warn!(
                    what,
                    graphics_done = done[0],
                    compute_done = done[1],
                    graphics_signalled = sent[0],
                    compute_signalled = sent[1],
                    "card wait: not ended after 10 s"
                );
                hang_said = say_hang(host, what);
            }
            check_wait_device(host, what);
        }
    }
}

/// Reads title memory at `src` into `dst`; false if a page of it is not
/// readable.
#[track_caller]
pub(crate) fn read_into(src: *const u8, dst: &mut [u8]) -> bool {
    // In a buffer the GPU owns (`crate::wcheap`): counted by reader.
    if crate::regions::touches_taken(src as usize, dst.len()) {
        crate::regions::stale_read(src as usize, dst.len(), std::panic::Location::caller());
    }
    read_title(src, dst)
}

/// [`read_into`] with no count of reads inside buffers the GPU owns: for
/// the one reader that is meant to read them, the upload of a taken
/// buffer's bytes to its copy on the card (`crate::shadow`).
pub(crate) fn read_title(src: *const u8, dst: &mut [u8]) -> bool {
    #[cfg(feature = "diagnostics")]
    crate::regions::read_any(src as usize, dst.len());
    read(src, dst.as_mut_ptr(), dst.len())
}

/// Copies `len` bytes from `src` to `dst` unless a source page is not
/// readable.
fn read(src: *const u8, dst: *mut u8, len: usize) -> bool {
    read_to(src, dst, len, true)
}

/// [`read`]; in place ([`crate::safecopy`]) only with `in_place` (the
/// destination is memory of ours) and where the source is known readable.
fn read_to(src: *const u8, dst: *mut u8, len: usize, in_place: bool) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // In place, with no call into the system (`crate::safecopy`), where
    // the source is known readable; else the kernel, as before.
    if in_place && crate::safecopy::read(src, dst, len) {
        return true;
    }
    if !in_place {
        crate::safecopy::not_in_place(0, len);
        crate::safecopy::step_read(crate::safecopy::how::TITLE_DST);
    }
    let mut done = 0;
    // SAFETY: the destination is mapped writable memory of `len` bytes; the
    // kernel checks the source.
    // (timed with `crate::vmcalls` in diagnostics builds)
    crate::vmcalls::timed(
        || unsafe {
            ReadProcessMemory(GetCurrentProcess(), src.cast(), dst.cast(), len, &mut done)
        },
        |_| crate::vmcalls::Vm::Read,
    ) != 0
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    /// The kernel's write into a process's memory, `(process, address,
    /// bytes, length, written out)`: an NTSTATUS, negative when a page of
    /// the range is not there or not writable. It changes no protection.
    fn NtWriteVirtualMemory(
        process: *mut std::ffi::c_void,
        base: *mut std::ffi::c_void,
        buffer: *const std::ffi::c_void,
        size: usize,
        written: *mut usize,
    ) -> i32;
}

/// Whether we run under Wine (ntdll exports `wine_get_version`).
pub(crate) fn on_wine() -> bool {
    static WINE: OnceLock<bool> = OnceLock::new();
    *WINE.get_or_init(|| {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        // SAFETY: plain lookups in ntdll, always loaded.
        unsafe {
            let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
            !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some()
        }
    })
}

/// Copies host memory into title memory after a submission (what shaders
/// wrote), leaving pages that are not mapped alone.
pub(crate) fn write_mapped(dst: *mut u8, src: *const u8, len: usize) {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // Under Wine, writes into our own process (`NtWriteVirtualMemory`,
    // `WriteProcessMemory`) are wineserver requests, thousands a second
    // in gameplay behind one busy server thread; a read of our own process
    // is copied in place, and checks that its destination is writable
    // first. So there the write is a read from the host copy into the
    // title page.
    let wine = on_wine();
    let write = |at: usize, n: usize| {
        let from = src.wrapping_add(at - dst as usize);
        let mut done = 0;
        if wine {
            // SAFETY: the source is our mapped host copy; Wine checks the
            // destination before it copies.
            return unsafe {
                ReadProcessMemory(GetCurrentProcess(), from.cast(), at as _, n, &mut done) != 0
            };
        }
        // Elsewhere with the kernel's own call (`NtWriteVirtualMemory`) and
        // not `WriteProcessMemory`, which first asks what the pages are (as
        // `VirtualQuery` does: about 2 ms a call in the title's big pools,
        // see [`copy_mapped`]): putting back what shaders wrote cost
        // 1.2-1.9 s a frame for 430-800 pieces, 2 ms each whatever their
        // size.
        // SAFETY: the source is our mapped host copy; the kernel checks the
        // destination and writes nothing it cannot (the caller opened its
        // guards: `crate::watch::writing`).
        unsafe {
            NtWriteVirtualMemory(GetCurrentProcess(), at as _, from.cast(), n, &mut done) >= 0
        }
    };
    // (timed with `crate::vmcalls` in diagnostics builds)
    let write =
        |at: usize, n: usize| crate::vmcalls::timed(|| write(at, n), |_| crate::vmcalls::Vm::Write);
    if len == 0 || write(dst as usize, len) {
        return;
    }
    for_pieces(dst as usize, len, 64 << 10, |at, n| {
        if !write(at, n) {
            for_pieces(at, n, 4 << 10, |at, n| {
                if !write(at, n) {
                    crate::shadow::race(7, || {
                        format!("our write into title memory at {at:#x}+{n:#x} failed")
                    });
                }
            });
        }
    });
}

/// Calls `f` with the pieces of `[start, start + len)` cut at multiples of
/// `step`.
fn for_pieces(start: usize, len: usize, step: usize, mut f: impl FnMut(usize, usize)) {
    let end = start + len;
    let mut at = start;
    while at < end {
        let next = ((at / step + 1) * step).min(end);
        f(at, next - at);
        at = next;
    }
}

impl Host {
    /// A buffer of `size` bytes the card writes and we read (a read back),
    /// in the state copies into it need, counted in `pool`
    /// (`crate::hostmem`).
    #[track_caller]
    pub(crate) fn read_back_buffer(&self, pool: Pool, size: u64) -> Option<ID3D12Resource> {
        // A piece of a heap of ours (`crate::heaps`): a copy fills what is
        // read from it.
        if let Some(buffer) = crate::heaps::buffer(
            &self.device,
            crate::heaps::Kind::ReadBack,
            pool,
            size,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_FLAG_NONE,
        ) {
            note_buffer("read-back", &buffer, size);
            return Some(buffer);
        }
        crate::made::at("read-back buffer", size);
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size.max(1),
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
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a read-back buffer.
        let made = unsafe {
            self.device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut buffer,
            )
        };
        match made {
            Ok(()) => buffer.inspect(|b| {
                crate::hostmem::committed(pool, &heap, b);
                crate::residency::set_resource(&self.device, b, crate::residency::Priority::Low);
                note_buffer("read-back", b, size);
            }),
            Err(e) => {
                tracing::warn!(error = %e, size, "host buffers: no read-back buffer");
                None
            }
        }
    }

    /// A buffer in the upload heap, mapped for writing, counted in `pool`
    /// (`crate::hostmem`).
    #[track_caller]
    pub(crate) fn upload_buffer(&self, pool: Pool, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
        MADE[0].fetch_add(1, Ordering::Relaxed);
        MADE[1].fetch_add(size, Ordering::Relaxed);
        // A piece of a heap of ours (`crate::heaps`): the CPU fills what it
        // sends, so what the piece held before does not matter.
        if let Some(buffer) = crate::heaps::buffer(
            &self.device,
            crate::heaps::Kind::Upload,
            pool,
            size,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            D3D12_RESOURCE_FLAG_NONE,
        ) {
            let mut data = std::ptr::null_mut();
            // SAFETY: a live upload buffer, mapped whole.
            if unsafe { buffer.Map(0, None, Some(&mut data)) }.is_ok() {
                note_buffer("upload", &buffer, size);
                return Some((buffer, data.cast()));
            }
        }
        crate::made::at("upload buffer", size);
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_UPLOAD,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size.max(1),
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
        let mut buffer: Option<ID3D12Resource> = None;
        let mut data = std::ptr::null_mut();
        // SAFETY: plain creation and mapping of an upload buffer.
        let made = unsafe {
            self.device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                    None,
                    &mut buffer,
                )
                .and_then(|()| {
                    let b = buffer.as_ref().ok_or_else(windows::core::Error::empty)?;
                    b.Map(0, None, Some(&mut data))
                })
        };
        match made {
            Ok(()) => Some((
                buffer.inspect(|b| {
                    crate::hostmem::committed(pool, &heap, b);
                    crate::residency::set_resource(
                        &self.device,
                        b,
                        crate::residency::Priority::Low,
                    );
                    note_buffer("upload", b, size);
                })?,
                data.cast(),
            )),
            Err(e) => {
                tracing::warn!(error = %e, size, "host buffers: no upload buffer");
                None
            }
        }
    }
}

/// The swap chain formats a presented texture can be copied into: its own
/// family's.
pub(crate) fn swap_format(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format.0 {
        27..=32 => DXGI_FORMAT_R8G8B8A8_UNORM,
        87 | 90 | 91 => DXGI_FORMAT_B8G8R8A8_UNORM,
        23..=25 => DXGI_FORMAT_R10G10B10A2_UNORM,
        9..=14 => DXGI_FORMAT_R16G16B16A16_FLOAT,
        _ => return None,
    })
}

const BUFFERS: u32 = 3;

/// Whether the swap chain was made to present without waiting for the
/// screen's refresh and with tearing allowed (the system says it can:
/// `DXGI_FEATURE_PRESENT_ALLOW_TEARING`). A present that names it goes to the
/// screen when it is made, which a screen of variable refresh follows
/// (G-SYNC, FreeSync); one that does not is held to the fixed refresh, in a
/// window as on the whole screen. Set where the swap chain is made.
static TEARING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The swap chain's flags, at its making and at every resize (which must
/// name them again).
fn swap_chain_flags() -> DXGI_SWAP_CHAIN_FLAG {
    if TEARING.load(Ordering::Relaxed) {
        DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING
    } else {
        DXGI_SWAP_CHAIN_FLAG(0)
    }
}

/// `JAXE_VSYNC=1`: every present waits for the screen's refresh (interval 1,
/// no tearing). Off by default: presents go out at once and tear on a screen
/// without variable refresh (FreeSync / G-SYNC), whatever the title's own
/// v-sync setting says, which only paces its frames.
pub(crate) fn vsync() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_VSYNC").is_ok_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true")
        });
        if on {
            tracing::info!("present: waits for the screen's refresh (JAXE_VSYNC)");
        }
        on
    })
}

/// The sync interval of a present: 1 with [`vsync`], else 0.
pub(crate) fn present_interval() -> u32 {
    u32::from(vsync())
}

/// The flags of a present ([`TEARING`]; none at interval 1, where the flag
/// is not allowed).
pub(crate) fn present_flags() -> DXGI_PRESENT {
    if TEARING.load(Ordering::Relaxed) && !vsync() {
        DXGI_PRESENT_ALLOW_TEARING
    } else {
        DXGI_PRESENT(0)
    }
}

fn frames_in_flight(v: Option<&str>) -> u32 {
    v.and_then(|s| s.parse::<u32>().ok())
        .filter(|n| (1..=3).contains(n))
        .unwrap_or(2)
}

#[test]
fn latency_range_keeps_a_bounded_default() {
    assert_eq!(frames_in_flight(Some("1")), 1);
    assert_eq!(frames_in_flight(Some("3")), 3);
    for v in [None, Some("0"), Some("4"), Some("invalid")] {
        assert_eq!(frames_in_flight(v), 2)
    }
}

struct Latency(HANDLE);
impl Drop for Latency {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the handle returned by DXGI.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
    }
}
impl Latency {
    fn new(chain: &IDXGISwapChain3) -> Option<Self> {
        let depth = frames_in_flight(std::env::var("JAXE_FRAMES_IN_FLIGHT").ok().as_deref());
        // SAFETY: called only for a native waitable swap chain.
        unsafe {
            chain.SetMaximumFrameLatency(depth).ok()?;
            let event = chain.GetFrameLatencyWaitableObject();
            if event.is_invalid() {
                return None;
            }
            tracing::info!(depth, "DXGI frame latency limit");
            Some(Self(event))
        }
    }
}

struct Presenter {
    schedule: frame_schedule::Schedule,
    latency: Option<Latency>,
    flags: DXGI_SWAP_CHAIN_FLAG,
    swap_chain: IDXGISwapChain3,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    copy: HostList,
    /// With presents sent ahead ([`late`]): a list for each
    /// present in the air, and the submission it last flew as (it is used
    /// again once that one has finished).
    ahead: Vec<(HostList, u64)>,
    // Same retirement index as the base copy. Both lists execute on DIRECT.
    panels: Vec<HostList>,
    hwnd: HWND,
    meter: Meter,
    /// The display the window is on, followed across presents.
    follow: crate::hdr::Follow,
}

/// The profiler's plots (`jaxe_tracy`), at each present: the frame's
/// time and its share of counters, some of which the lines below take
/// every second (`Second`) or every five (`Lines`, diagnostics builds).
/// Each is read at every present and the difference plotted; a counter
/// taken by a line counts from 0 again.
struct Plots {
    at: Option<std::time::Instant>,
    last: [u64; PLOTTED],
}

/// [`Plots::read`]'s figures, and those of them the one-second lines take.
const PLOTTED: usize = 17;
const TAKEN_EACH_SECOND: [usize; 7] = [2, 4, 5, 6, 7, 8, 9];
#[cfg(feature = "diagnostics")]
const TAKEN_BY_LINES: [usize; 7] = [10, 11, 12, 13, 14, 15, 16];

impl Plots {
    fn new() -> Plots {
        Plots {
            at: None,
            last: Plots::read(),
        }
    }

    fn read() -> [u64; PLOTTED] {
        let mut v = [0; PLOTTED];
        if !jaxe_tracy::ON {
            return v;
        }
        v[0] = crate::draw::drawn();
        v[1] = crate::draw::dispatched();
        v[2] = crate::draw::dropped_now();
        v[3] = STARTED.load(Ordering::Relaxed);
        v[4] = SUBMISSION_US[0].load(Ordering::Relaxed);
        v[5] = SUBMISSION_US[1].load(Ordering::Relaxed);
        for i in 0..2 {
            v[6 + i] = PREPARING[i].load(Ordering::Relaxed);
        }
        v[8] = COPY_BACK[0].load(Ordering::Relaxed);
        v[9] = COPY_BACK[1].load(Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        {
            use crate::copystat::{C, count};
            for (i, c) in [
                C::Copies,
                C::CopyBytes,
                C::Refreshes,
                C::RefreshBytes,
                C::RecordCalls,
                C::RecordNs,
                C::WatchUs,
            ]
            .into_iter()
            .enumerate()
            {
                v[10 + i] = count(c);
            }
        }
        v
    }

    /// A frame was presented: its plots.
    fn frame(&mut self) {
        if !jaxe_tracy::ON {
            return;
        }
        let now = Plots::read();
        let d: [f64; PLOTTED] = std::array::from_fn(|i| now[i].saturating_sub(self.last[i]) as f64);
        self.last = now;
        let at = std::time::Instant::now();
        if let Some(before) = self.at.replace(at) {
            jaxe_tracy::plot!("frame ms", (at - before).as_secs_f64() * 1e3);
        }
        jaxe_tracy::plot!("draws", d[0]);
        jaxe_tracy::plot!("dispatches", d[1]);
        jaxe_tracy::plot!("draws dropped", d[2]);
        jaxe_tracy::plot!("pipelines being made", crate::pipeline::making() as f64);
        jaxe_tracy::plot!("submissions", d[3]);
        jaxe_tracy::plot!("submissions: preparing ms", d[4] / 1e3);
        jaxe_tracy::plot!("submissions: waiting for the card ms", d[5] / 1e3);
        jaxe_tracy::plot!("copies ms", d[6] / 1e3);
        jaxe_tracy::plot!("copies MB", d[7] / 1e6);
        jaxe_tracy::plot!("copying back ms", d[8] / 1e3);
        jaxe_tracy::plot!("copying back MB", d[9] / 1e6);
        #[cfg(feature = "diagnostics")]
        {
            jaxe_tracy::plot!("title copies", d[10]);
            jaxe_tracy::plot!("title copies MB", d[11] / 1e6);
            jaxe_tracy::plot!("refreshes", d[12]);
            jaxe_tracy::plot!("refreshes MB", d[13] / 1e6);
            jaxe_tracy::plot!("list calls", d[14]);
            jaxe_tracy::plot!("list calls ms", d[15] / 1e6);
            jaxe_tracy::plot!("write-watch askings ms", d[16] / 1e3);
        }
    }

    /// The counters `which` were taken (set to 0) by a line.
    fn taken(&mut self, which: &[usize]) {
        for &i in which {
            self.last[i] = 0;
        }
    }
}

#[test]
fn game_window_keeps_jaxe_name_when_frame_stats_refresh() {
    // SAFETY: this thread owns the hidden window and pumps the caption worker's messages.
    unsafe {
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Guest"),
            WS_POPUP,
            0,
            0,
            100,
            100,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let read = || {
            let mut buf = [0u16; 128];
            let n = GetWindowTextW(hwnd, &mut buf);
            String::from_utf16_lossy(&buf[..n as usize])
        };
        let previous = TITLE_WINDOW.load(Ordering::Acquire);
        note_title_window(hwnd.0);
        let initial = read();
        TITLE_WINDOW.store(previous, Ordering::Release);
        SetWindowTextW(hwnd, w!("Changed")).unwrap();
        let mut meter = Meter::new();
        meter.since -= std::time::Duration::from_secs(2);
        meter.frame(hwnd);
        let start = std::time::Instant::now();
        let mut msg = MSG::default();
        while !read().contains(" fps ") && start.elapsed().as_secs() < 3 {
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let updated = read();
        DestroyWindow(hwnd).unwrap();
        assert_eq!(initial, "Jaxe", "after refresh: {updated}");
        assert!(
            updated.starts_with("Jaxe | ") && updated.ends_with(" draws/frame"),
            "{updated}"
        );
    }
}

/// The frame rate, shown in the window's caption every second and logged
/// every few seconds.
struct Meter {
    trace: Option<Box<crate::frame_trace::Trace>>,
    since: std::time::Instant,
    frames: u32,
    #[cfg(feature = "diagnostics")]
    copy_stats_frames: u64,
    drawn: u64,
    logged: std::time::Instant,
    /// When the frame before was presented, and the times between
    /// presents since the last logged line, in microseconds
    /// ([`Meter::intervals_line`]).
    presented: Option<std::time::Instant>,
    intervals: Vec<u32>,
    hitches: hitches::Tracker,
    last_hitches: Option<(u32, u32)>,
    sampled_gpu: bool,
    plots: Plots,
}

pub(crate) fn report_hitches() {
    let (ge100_ms, ge500_ms) = hitches::TOTALS.read();
    tracing::info!(ge100_ms, ge500_ms, "hitch totals");
}

impl Meter {
    fn new() -> Self {
        let now = std::time::Instant::now();
        Meter {
            trace: crate::frame_trace::Trace::open(),
            since: now,
            frames: 0,
            #[cfg(feature = "diagnostics")]
            copy_stats_frames: 0,
            drawn: crate::draw::drawn(),
            logged: now,
            presented: None,
            intervals: Vec::new(),
            hitches: hitches::Tracker::default(),
            last_hitches: None,
            sampled_gpu: false,
            plots: Plots::new(),
        }
    }

    /// The line of the times between the title's presents since the last
    /// such line, each taken where the present call returned: how even
    /// the frames reach the screen, which the frame line's average does
    /// not say. The title moves its world by the time its frame before took,
    /// so what shows as uneven motion is the change from
    /// one time to the next.
    fn intervals_line(&mut self) {
        let mut times = std::mem::take(&mut self.intervals);
        if times.len() >= 2 {
            let mut steps: Vec<u32> = times.windows(2).map(|w| w[0].abs_diff(w[1])).collect();
            times.sort_unstable();
            steps.sort_unstable();
            let at = |sorted: &[u32], share: f64| {
                f64::from(sorted[((sorted.len() - 1) as f64 * share).round() as usize]) / 1e3
            };
            tracing::info!(
                "times between presents over {} frames: shortest {:.1} ms, median {:.1}, 95th percentile {:.1}, 99th \
                 {:.1}, longest {:.1}; change from one to the next: median {:.1} ms, 95th percentile {:.1}, largest {:.1}",
                times.len(),
                at(&times, 0.0),
                at(&times, 0.5),
                at(&times, 0.95),
                at(&times, 0.99),
                at(&times, 1.0),
                at(&steps, 0.5),
                at(&steps, 0.95),
                at(&steps, 1.0),
            );
        }
        times.clear();
        self.intervals = times;
    }

    /// Counts a presented frame.
    fn frame(&mut self, hwnd: HWND) {
        if crate::stream_work::reclaim() {
            crate::resource::reclaim_frame(crate::frame::current());
        }
        let now = std::time::Instant::now();
        if let Some(before) = self.presented.replace(now) {
            let us = (now - before).as_micros().min(u128::from(u32::MAX)) as u32;
            crate::frame_lab::frame(us);
            self.intervals.push(us);
            hitches::TOTALS.count(us);
            let pipeline = crate::pipeline::take_longest_wait();
            let (gpu, spike) = self
                .hitches
                .frame(us, SUBMISSION_US[1].load(Ordering::Relaxed), pipeline);
            if let Some(trace) = &mut self.trace {
                trace.record(us, now, SUBMISSION_US[0].load(Ordering::Relaxed), gpu, pipeline, spike);
            }
        } else {
            if let Some(trace) = &mut self.trace {
                trace.baseline(SUBMISSION_US[0].load(Ordering::Relaxed));
                self.hitches
                    .baseline(SUBMISSION_US[1].load(Ordering::Relaxed));
            }
            // Discard any pipeline work before the first present.
            crate::pipeline::take_longest_wait();
            crate::overlay::threads::tick(None);
        }
        #[cfg(feature = "diagnostics")]
        tracing::trace!(target: "jaxe_gpu::frame", token = crate::frame::current(), "present: counted");
        #[cfg(feature = "diagnostics")]
        crate::copystat::presented();
        self.frames += 1;
        #[cfg(feature = "diagnostics")]
        {
            self.copy_stats_frames += 1;
        }
        self.plots.frame();
        crate::overlay::perf::frame();
        crate::cardzones::frame();
        let elapsed = self.since.elapsed();
        if elapsed < std::time::Duration::from_secs(1) {
            return;
        }
        // The individual events are sampled. Report exact cumulative counts
        // on the existing maintenance tick, including non-power-of-two totals.
        static GUARD_TICKS: AtomicU32 = AtomicU32::new(0);
        if GUARD_TICKS.fetch_add(1, Ordering::Relaxed) % 30 == 29 {
            let (sweep_overlaps, refused_nulls) = crate::draw::guard_totals();
            tracing::info!(sweep_overlaps, refused_nulls, "descriptor guard: session totals");
        }
        let drawn = crate::draw::drawn();
        // The five-second history is cleared only just after a whole-second
        // report. Only the very first frame lacks a preceding interval.
        let start = self.intervals.len().saturating_sub(self.frames as usize);
        let frames = f64::from(self.frames);
        let prof_elapsed_us = elapsed.as_micros() as u64;
        static PROF_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        static PROF_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        PROF_FRAMES.fetch_add(self.frames, Ordering::Relaxed);
        PROF_US.fetch_add(prof_elapsed_us, Ordering::Relaxed);
        let fps = frames / elapsed.as_secs_f64();
        let ms = elapsed.as_secs_f64() * 1000.0 / frames;
        let draws = (drawn - self.drawn) as f64 / frames;
        (self.since, self.frames, self.drawn) = (std::time::Instant::now(), 0, drawn);
        // Of a frame, ms preparing submissions and ms waiting for the GPU.
        let submission = SUBMISSION_US.each_ref().map(|t| t.swap(0, Ordering::Relaxed));
        if let Some(trace) = &mut self.trace {
            trace.reset_preparing(submission[0]);
        }
        crate::overlay::threads::tick(self.hitches.second(now, submission[1]));
        let totals = hitches::TOTALS.read();
        if self.last_hitches != Some(totals) {
            report_hitches();
            self.last_hitches = Some(totals);
        }
        let [cpu, gpu] = submission.map(|us| us as f64 / 1000.0 / frames);
        let [copy_ms, copy_mb] = [0, 1].map(|i| {
            let scale = if i % 2 == 0 { 1e3 } else { 1e6 };
            PREPARING[i].swap(0, Ordering::Relaxed) as f64 / scale / frames
        });
        let [back_ms, back_mb] =
            [0, 1].map(|i| COPY_BACK[i].swap(0, Ordering::Relaxed) as f64 / [1e3, 1e6][i] / frames);
        crate::lighting::report();
        crate::flash::report();
        let dropped = crate::draw::take_dropped() as f64 / frames;
        self.plots.taken(&TAKEN_EACH_SECOND);
        let indirect = crate::list::take_indirect() as f64 / frames;
        let mesh_largest = MESH_GROUPS[0].swap(0, Ordering::Relaxed);
        let mesh_groups = MESH_GROUPS[1].swap(0, Ordering::Relaxed) as f64 / frames;
        if crate::shader_replace::verify_gather() {
            crate::rt::report_gather_counts(crate::frame::current());
        }
        if crate::indirect::mesh_guard_enabled() {
            let totals = MESH_GUARD.each_ref().map(|n| n.load(Ordering::Relaxed));
            let [checked, invalid, dropped, pair_checked, pair_invalid, pair_dropped, ..] = totals;
            for probe in &crate::mesh_report::PROBES {
                if probe.active(&totals) {
                    tracing::info!("{}", probe.summary(&totals));
                }
            }
            if checked != 0 {
                tracing::info!(
                    frame = crate::frame::current(),
                    "indirect mesh guard totals: checked={checked} invalid_dimensions={invalid} budget_drops={dropped} \
                     pair_checked={pair_checked} pair_invalid={pair_invalid} pair_budget_drops={pair_dropped}"
                );
            }
        }
        let [spent, full] = [0, 1].map(|i| BUDGET_SPENT[i].swap(0, Ordering::Relaxed));
        tracing::debug!(
            "indirect mesh dispatches: the largest group count asked for {mesh_largest} (run: at most 65535), {mesh_groups:.0} groups asked per frame \
             by records clamped for their own draw (alone or replayed); the most of a list's indirect budget one run spent {:.2}%, \
             {full} runs spent all of it (their later records ran empty)",
            spent as f64 * 100.0 / f64::from(1u32 << 27),
        );
        {
            let n = CLAMP_NOTES
                .each_ref()
                .map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
            tracing::debug!(
                "indirect records the clamp bounded per frame: for their own execution {:.1}, the counts of {:.2} of them \
                 changed (bounds or budget)",
                n[1],
                n[0],
            );
        }
        {
            let m = |i: usize| crate::shadow::MAPPED[i].load(Ordering::Relaxed);
            let c = |i: usize| SCRATCH_ON_CARD[i].load(Ordering::Relaxed);
            tracing::debug!(
                "buffers in the card's memory that the CPU maps (GPU upload heaps), since the start: windows outside buffers \
                 {} MB alive ({} made, {} left in the PC's memory for room), {} declarations of \
                 shader writes to them (the CPU reads those over the bus); list scratch {} chunks {} MB",
                m(0) >> 20,
                m(1),
                m(2),
                m(3),
                c(0),
                c(1) >> 20
            );
            let r = crate::shadow::MAPPED_READ
                .each_ref()
                .map(|r| r.swap(0, Ordering::Relaxed) as f64 / 1e6 / frames);
            tracing::debug!(
                "  read by the CPU from copies mapped in the card's memory (write-combined, over the bus; each megabyte \
                 costs some tens of milliseconds), MB per frame: snapshots of declared ranges {:.3}, the compare after \
                 the card {:.3}, the landing's merges {:.3}, diagnostics {:.3}",
                r[0],
                r[1],
                r[3],
                r[4],
            );
        }
        {
            let r = crate::shadow::RACE
                .each_ref()
                .map(|r| r.swap(0, Ordering::Relaxed));
            tracing::debug!(
                "  shader-written bytes at risk since the last line (each kind warned the first 8 times): declared ranges \
                 released while a flight in the air still declared them {} (diagnostics builds), released twice by one \
                 landing {}, snapshots given back with parts not yet taken {}, compares or merges that \
                 found no snapshot {}, merges left with title memory not there {}; snapshot parts taken {}; \
                 4 KiB pieces of our writes into title memory that failed {}",
                r[0],
                r[1],
                r[2],
                r[4],
                r[5],
                r[6],
                r[7],
            );
        }
        if group_barrier_lists() {
            let inputs = GROUPED_INPUT.swap(0, Ordering::Relaxed);
            let outputs = GROUPED_OUTPUT.swap(0, Ordering::Relaxed);
            tracing::info!(inputs, outputs, "folded barrier lists and resulting barrier preludes");
        }
        late_line(frames);
        crate::submitahead::line(frames);
        crate::list::noted::line(frames);
        crate::list::native::report();
        let paging = crate::paging::async_counts();
        if paging != [0; 4] {
            tracing::info!(
                ?paging,
                "texture paging since startup [queued, refused, views waited, queue waits]"
            );
        }
        #[cfg(feature = "diagnostics")]
        crate::queues::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::safecopy::steps_line(frames);
        #[cfg(feature = "diagnostics")]
        crate::fillclose::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::constcheck::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::passrec::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::descriptor::host::drawstat::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::descriptor::stage::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::list::dispatch_x_line(frames);
        #[cfg(feature = "diagnostics")]
        crate::skinstat::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::nullviews::line(frames);
        let (busy, idle_us) = card_clock_line(frames, ms, &mut self.sampled_gpu);
        if let Some(trace) = &mut self.trace {
            trace.idle_taken += idle_us;
        }
        crate::overlay::perf::second(busy, ms);
        crate::hostmem::second();
        crate::heapfeed::line(frames);
        copy_line(frames);
        presents_ahead_line();
        crate::shadow::back_line(frames);
        crate::shadow::object_direct_line(frames);
        {
            let [passes, pieces, compares] =
                [0, 1, 2].map(|i| CARD_PASSES[i].swap(0, Ordering::Relaxed) as f64 / frames);
            if passes + compares > 0.0 {
                tracing::debug!(
                    "our passes over copies in the card's memory per frame: {passes:.0} hash passes over {pieces:.0} pieces after \
                     ranges were sent up, {compares:.0} compare passes"
                );
            }
        }
        {
            #[cfg(feature = "diagnostics")]
            crate::texture::unfed_line(frames);
            let [changes, waiting, under_way] = [0, 1, 2].map(|i| {
                crate::watch::REMAPS[i].swap(0, Ordering::Relaxed) as f64
                    / [1.0, 1e3, 1e3][i]
                    / frames
            });
            if changes > 0.0 {
                let [
                    maps,
                    mapped,
                    unmaps,
                    unmapped,
                    cuts,
                    again,
                    faults,
                    late,
                    section,
                    place,
                    singly,
                    joined,
                ] = crate::watch::VIEW_CALLS
                    .each_ref()
                    .map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
                tracing::debug!(
                    "changes of title memory's mapping per frame: {changes:.0}, {waiting:.1} ms of them waiting for reads in place, \
                     {under_way:.1} ms under way (each holds the bytes it changes); views mapped {maps:.1} showing {mapped:.1} \
                     pages, taken away {unmaps:.1} showing {unmapped:.1} pages, of them {cuts:.1} for a part only ({again:.1} \
                     pages mapped again) and {joined:.1} to be mapped again as part of a longer view; views that \
                     ended short of the pages asked for: {section:.1} at a page of another section, {place:.1} at a page not at the next place of the section, {singly:.1} pages \
                     mapped one by one over placeholders that would not join; title threads' faults in such a gap: \
                     {faults:.2} waited out, {late:.2} that found the address mapped again; views alive now {}",
                    crate::watch::VIEWS_ALIVE.load(Ordering::Relaxed)
                );
            }
            // The layer's allocator makes no such changes: its own line.
            crate::pager::line(frames);
            crate::mips::line(frames);
            crate::slotfree::line(frames);
            #[cfg(feature = "diagnostics")]
            crate::shows::line();
            #[cfg(feature = "diagnostics")]
            crate::tableslots::line(frames);
        }
        streaming::report();
        // Passes over the heap's buffer views for shaders that pick them by index.
        let picked = crate::draw::HEAP_BUFFER_PASSES.swap(0, Ordering::Relaxed) as f64 / frames;
        let picked_ms =
            crate::draw::HEAP_BUFFER_MICROS.swap(0, Ordering::Relaxed) as f64 / 1e3 / frames;
        let [picked_views, picked_copies] = [0, 1]
            .map(|i| crate::draw::HEAP_PASS_VIEWS[i].swap(0, Ordering::Relaxed) as f64 / frames);
        // Copies between depth textures and their colour twins, each way.
        let [twin_to_depth, twin_to_colour] =
            [2, 3].map(|i| crate::resource::TWINS[i].swap(0, Ordering::Relaxed) as f64 / frames);
        // Depth planes drawn from their twins.
        let planes = crate::resource::PLANES[0].swap(0, Ordering::Relaxed) as f64 / frames;
        // Copies in the card's memory (`crate::shadow::cards`).
        let card = crate::shadow::card_stats();
        #[cfg(feature = "diagnostics")]
        let slow = crate::watch::slow_asks();
        // Over the same frames as the counts above.
        #[cfg(feature = "diagnostics")]
        let drops = crate::pipeline::take_drops();
        crate::perflog::second(&crate::perflog::Second {
            intervals: &self.intervals[start..],
            fps,
            ms,
            preparing: cpu,
            gpu_wait: gpu,
            copy_ms,
            copy_mb,
            back_ms,
            back_mb,
            draws,
            dropped,
            indirect,
        });
        if self.logged.elapsed() >= std::time::Duration::from_secs(5) {
            self.logged = std::time::Instant::now();
            self.intervals_line();
            crate::reflex::line();
            #[cfg(feature = "diagnostics")]
            crate::descriptor::makings_line();
            #[cfg(feature = "diagnostics")]
            tracing::debug!(
                "write-watch askings of a millisecond or more: {:.1} a frame, {:.1} ms a frame; the longest asking {:.1} ms",
                slow[0] as f64 / frames,
                slow[1] as f64 / 1e3 / frames,
                slow[2] as f64 / 1e3
            );
            {
                use crate::shadow::SMALL;
                let taken: [f64; 2] = std::array::from_fn(|i| {
                    SMALL[1 + i].swap(0, Ordering::Relaxed) as f64 / frames
                });
                let merge: [f64; 4] = std::array::from_fn(|i| {
                    crate::shadow::MERGE_SETTLES[i].swap(0, Ordering::Relaxed) as f64 / frames
                });
                tracing::debug!(
                    "small title buffers' copies (under the least size of a copy in the card's memory) alive: {} in the \
                     PC's memory; per frame: {:.0} asked for in the card's memory, {:.0} in the PC's memory only; \
                     settles asked by the merge of title bytes under flights' writes, per frame, by why: not \
                     write-watched {:.2}, the journal could not say {:.2}, no snapshot {:.2}, too many changed runs for \
                     copies in the card's memory {:.2}",
                    SMALL[0].load(Ordering::Relaxed),
                    taken[0],
                    taken[1],
                    merge[0],
                    merge[1],
                    merge[2],
                    merge[3],
                );
            }
            {
                let per_frame = |i: usize| card[i] as f64 / frames;
                tracing::debug!(
                    "host copies in the card's memory: {} copies {} MB, their bytes from before {} MB; per frame: \
                     {:.1} MB sent up in {:.0} ranges, {:.0} pieces compared on the card, {:.0} of them fetched \
                     ({:.1} MB) with {:.1} more waits for the card ({:.1} ms)",
                    card[7],
                    card[8] >> 20,
                    card[9] >> 20,
                    per_frame(0) / 1e6,
                    per_frame(1),
                    per_frame(2),
                    per_frame(3),
                    per_frame(4) / 1e6,
                    per_frame(5),
                    per_frame(6) / 1e3
                );
            }
            crate::made::log(frames);
            crate::allocators::log(frames);
            {
                let why = [0, 1, 2, 3, 4].map(|i| {
                    crate::draw::HEAP_PASS_WHY[i].swap(0, Ordering::Relaxed) as f64 / frames
                });
                let freed = [0, 1].map(|i| {
                    crate::descriptor::host::FREED_SLOTS[i].swap(0, Ordering::Relaxed) as f64
                        / frames
                });
                // The sweep is a diagnostics build's (`crate::draw`'s pass).
                #[cfg(feature = "diagnostics")]
                let sweep = {
                    let found = [0, 1, 2, 3, 4]
                        .map(|i| crate::draw::HEAP_SWEEP_FOUND[i].load(Ordering::Relaxed));
                    format!(
                        "{:.0} as the sweep's share; slots the sweep found changed that none of those had named, so far: {} \
                         whose view had ended, {} whose memory has no copy any more, {} with a copy where there was none, {} \
                         with another copy, {} reading another range of the same copy",
                        why[4], found[0], found[1], found[2], found[3], found[4],
                    )
                };
                #[cfg(not(feature = "diagnostics"))]
                let sweep = "no sweep in this build";
                tracing::debug!(
                    "buffer views picked by index, looked at per frame by what named them: {:.0} written, {:.0} whose \
                     view a release ended, {:.0} whose memory's host copies changed, {:.0} in a pass over all of them, \
                     {sweep}; view slots the title freed per frame: {:.0}, {:.0} of them holding a buffer view (named as \
                     written)",
                    why[0],
                    why[1],
                    why[2],
                    why[3],
                    freed[0],
                    freed[1],
                );
            }
            tracing::debug!(
                "heap buffer views picked by index per frame: {picked:.1} passes, {picked_ms:.1} ms, {picked_views:.0} \
                 buffer views looked at, {picked_copies:.0} host copies refreshed; texture slots written so far: {placed} \
                 placed, {objects} of objects; buffer views left null as the host would refuse them, so far: {refused}",
                placed = crate::descriptor::host::PLACED_TEXTURE_SLOTS.load(Ordering::Relaxed),
                objects = crate::descriptor::host::OBJECT_TEXTURE_SLOTS.load(Ordering::Relaxed),
                refused = crate::descriptor::host::REFUSED_VIEWS.load(Ordering::Relaxed),
            );
            tracing::debug!(
                "depth textures with unordered access, so far: {du0} made, bound as depth {du1} times, cleared as depth \
                 {du2} times, unordered views refused {du3} times; depth twins: {} alive, {} depth textures left without \
                 one; per frame: twin copies {twin_to_depth:.1} into depth textures and {twin_to_colour:.1} into twins, \
                 depth planes drawn from their twins {planes:.1}; depth planes not given back to a twin, so far: {}",
                crate::resource::TWINS[0].load(Ordering::Relaxed),
                crate::resource::TWINS[1].load(Ordering::Relaxed),
                crate::resource::PLANES[1].load(Ordering::Relaxed),
                du0 = crate::resource::DEPTH_UNORDERED[0].load(Ordering::Relaxed),
                du1 = crate::resource::DEPTH_UNORDERED[1].load(Ordering::Relaxed),
                du2 = crate::resource::DEPTH_UNORDERED[2].load(Ordering::Relaxed),
                du3 = crate::resource::DEPTH_UNORDERED[3].load(Ordering::Relaxed),
            );
            tracing::info!(
                "{fps:.1} fps, {ms:.1} ms/frame ({cpu:.1} ms preparing: copies {copy_ms:.1} ms {copy_mb:.1} MB; {gpu:.1} ms \
                 waiting for the GPU; {back_ms:.1} ms copying back {back_mb:.1} MB), {draws:.0} draws/frame; dropped per frame: \
                 {dropped:.0} without a host pipeline ({making} being made), {indirect:.0} indirect executions",
                making = crate::pipeline::making(),
            );
            {
                static PREV_TSC: std::sync::atomic::AtomicU64 =
                    std::sync::atomic::AtomicU64::new(0);
                let tsc_now = {
                    #[cfg(target_arch = "x86_64")]
                    unsafe {
                        std::arch::x86_64::_rdtsc()
                    }
                    #[cfg(not(target_arch = "x86_64"))]
                    0u64
                };
                let prev_tsc = PREV_TSC.swap(tsc_now, Ordering::Relaxed);
                let prof_frames = f64::from(PROF_FRAMES.swap(0, Ordering::Relaxed).max(1));
                let prof_us = PROF_US.swap(0, Ordering::Relaxed) as f64;
                let tsc_per_us = if prev_tsc != 0 && prof_us > 1000.0 && tsc_now > prev_tsc {
                    (tsc_now - prev_tsc) as f64 / prof_us
                } else {
                    3500.0
                };
                let (rec_lock_tsc, rec_body_tsc, rec_calls) = crate::list::take_state_profile();
                let p = crate::submitzones::take_profile();
                let pf = |idx: usize| p[idx] as f64 / 1000.0 / prof_frames;
                let rec_lock_ms = rec_lock_tsc as f64 / tsc_per_us / 1000.0 / prof_frames;
                let rec_body_ms = rec_body_tsc as f64 / tsc_per_us / 1000.0 / prof_frames;
                let rec_calls_f = rec_calls as f64 / prof_frames;
                tracing::info!(
                    "cpu profile ms/frame: rec {rec_body_ms:.1} (lock {rec_lock_ms:.2}, {rec_calls_f:.0} calls) | \
                     sub lock {:.2} blocked/sweep {:.1} ask {:.1} steps {:.1} preludes {:.1} flush {:.1} \
                     snap {:.2} pieces {:.2} tex {:.2} small {:.2} card {:.2} exec {:.1} after/sync {:.1} | \
                     queue {:.1} join/most {:.1} land {:.1} present {:.1} wait/sig {:.1} frame_wait {:.1}",
                    pf(0),
                    pf(1) + pf(2) + pf(3) + pf(4),
                    pf(5),
                    pf(6),
                    pf(7),
                    pf(8),
                    pf(9),
                    pf(10),
                    pf(11),
                    pf(12),
                    pf(13),
                    pf(14),
                    pf(15) + pf(16),
                    pf(17),
                    pf(18) + pf(19),
                    pf(20),
                    pf(22),
                    pf(23) + pf(24),
                    pf(25),
                );
                let sp = [0, 1, 2].map(|i| {
                    SMALL_PARTS[i].swap(0, Ordering::Relaxed) as f64 / 1000.0 / prof_frames
                });
                let tp = [0, 1, 2, 3]
                    .map(|i| TEX_PARTS[i].swap(0, Ordering::Relaxed) as f64 / 1000.0 / prof_frames);
                let lp = crate::list::take_land_profile().map(|v| v as f64 / 1000.0 / prof_frames);
                let rp = crate::draw::take_rec_profile()
                    .map(|v| v as f64 / tsc_per_us / 1000.0 / prof_frames);
                tracing::info!(
                    "cpu profile2 ms/frame: small(owned {:.2} heap {:.2} sparse {:.2}) | \
                     tex(mips {:.2} take {:.2} drain {:.2} slots {:.2}) | \
                     land(clear {:.2} uploads {:.2} rel {:.2} other {:.2}) | \
                     rec(bind {:.1} tables {:.1} in_tgt {:.1} set_tgt {:.1})",
                    sp[0],
                    sp[1],
                    sp[2],
                    tp[0],
                    tp[1],
                    tp[2],
                    tp[3],
                    lp[0],
                    lp[1],
                    lp[2],
                    lp[3],
                    rp[0],
                    rp[1],
                    rp[2],
                    rp[3],
                );
                let hs = crate::heapfeed::take_send_profile();
                let joined = JOINT_UPLOADS.swap(0, Ordering::Relaxed);
                if joined != 0 {
                    tracing::info!(joined, "staged heap batches sharing a buffer submission");
                }
                let cs =
                    [0, 1, 2, 3, 4, 5, 6, 7, 8].map(|i| COPY_STATS[i].swap(0, Ordering::Relaxed));
                let ms = [0, 1, 2, 3, 4, 5, 6].map(|i| MIPS_STATS[i].swap(0, Ordering::Relaxed));
                let dd = crate::draw::take_draw_diag();
                let to_ms = |tsc: u64| tsc as f64 / tsc_per_us / 1000.0 / prof_frames;
                tracing::info!(
                    "cpu profile3 /frame: heapfeed(calls {:.1} q {:.0} {:.2}MB lock {:.2}ms) | \
                     copy(calls {:.1}/one {:.1} in {:.0}->kept {:.0} runs {:.1} MB {:.2} runs {:.2}ms rec {:.2}ms exec {:.2}ms) | \
                     mips(ops {:.1} new {:.1} bar {:.1} find {:.2}ms rec {:.2}ms exec {:.2}ms post {:.2}ms) | \
                     bind_sub(hdr {:.1} user {:.1} roots {:.1} samp {:.1}) | \
                     stage_sub(s_bld {:.1} s_wrk {:.1} misc {:.1}) | \
                     rec_sub(stand {:.1} viewed {:.1} put {:.1} rest {:.1})",
                    hs[0] as f64 / prof_frames,
                    hs[1] as f64 / prof_frames,
                    hs[2] as f64 / (1024.0 * 1024.0) / prof_frames,
                    hs[3] as f64 / 1000.0 / prof_frames,
                    cs[0] as f64 / prof_frames,
                    cs[1] as f64 / prof_frames,
                    (cs[1] + cs[2]) as f64 / prof_frames,
                    cs[3] as f64 / prof_frames,
                    cs[4] as f64 / prof_frames,
                    cs[8] as f64 / (1024.0 * 1024.0) / prof_frames,
                    cs[5] as f64 / 1000.0 / prof_frames,
                    cs[6] as f64 / 1000.0 / prof_frames,
                    cs[7] as f64 / 1000.0 / prof_frames,
                    ms[0] as f64 / prof_frames,
                    ms[1] as f64 / prof_frames,
                    ms[2] as f64 / prof_frames,
                    ms[3] as f64 / 1000.0 / prof_frames,
                    ms[4] as f64 / 1000.0 / prof_frames,
                    ms[5] as f64 / 1000.0 / prof_frames,
                    ms[6] as f64 / 1000.0 / prof_frames,
                    to_ms(dd[0]),
                    to_ms(dd[1]),
                    to_ms(dd[2]),
                    to_ms(dd[3]),
                    to_ms(dd[4]),
                    to_ms(dd[5]),
                    to_ms(dd[6]),
                    to_ms(dd[7]),
                    to_ms(dd[8]),
                    to_ms(dd[9]),
                    to_ms(dd[10]),
                );
            }
            crate::cardzones::report();
            crate::shadow::memory_line();
            run_every_report();
            crate::frame_work::report();
            #[cfg(feature = "diagnostics")]
            {
                crate::copystat::log(std::mem::take(&mut self.copy_stats_frames) as f64);
                let reports = ON_REPORT.lock().unwrap_or_else(|e| e.into_inner()).clone();
                for report in reports {
                    report();
                }
                self.plots.taken(&TAKEN_BY_LINES);
                for (why, n) in drops.iter().take(40) {
                    tracing::debug!(
                        "draws dropped without a host pipeline: {:.1} a frame, {why}",
                        *n as f64 / frames
                    );
                }
            }
        }
        let text = format!("Jaxe | {fps:.0} fps {ms:.1} ms/frame {draws:.0} draws/frame");
        let mut text: Vec<u16> = text.encode_utf16().collect();
        text.push(0);
        // Setting the text waits for the window's thread (a title thread,
        // which may not pump for a while), so a thread of ours does it and
        // presenting never waits; it takes the newest text when free.
        static PENDING: Mutex<Option<(usize, Vec<u16>)>> = Mutex::new(None);
        static SETTER: std::sync::Once = std::sync::Once::new();
        *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some((hwnd.0 as usize, text));
        SETTER.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("jaxe-caption".into())
                .spawn(|| {
                    loop {
                        let next = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take();
                        match next {
                            // SAFETY: a window handle and a NUL-terminated text.
                            Some((hwnd, text)) => unsafe {
                                let _ = SetWindowTextW(HWND(hwnd as *mut _), PCWSTR(text.as_ptr()));
                            },
                            None => std::thread::sleep(std::time::Duration::from_millis(100)),
                        }
                    }
                });
        });
    }
}

impl Host {
    /// Shows `shown`, a title texture's host copy, as frame `frame` (saved
    /// if captures are on), with the planes `over` laid over it in their
    /// order (`crate::planes`); the window's picture has the size of the
    /// largest of them. `spaces` are the `DXGI_COLOR_SPACE_TYPE` words the
    /// title stated for the first two planes (`crate::hdr::UNKNOWN_SPACE`
    /// when it gave none); HDR presentation reads them, swaps a scene that
    /// the title presents second under its SDR interface, and converts both
    /// into the swap chain's space. The title has handed them to the display,
    /// which on the host is the common layout (`crate::barriers`): the copy
    /// and the draws read them there, bracketed like any of the layer's own
    /// at a submission if they are not. `None` if nothing was shown; else,
    /// in diagnostics builds, whether the frame was black.
    pub(crate) fn present(
        &self,
        shown: &crate::resource::HostTexture,
        over: &[std::sync::Arc<crate::resource::HostTexture>],
        spaces: [u32; 2],
        frame: u64,
    ) -> Option<bool> {
        let _zone = jaxe_tracy::zone!("present: copy and Present");
        // SAFETY: a live resource.
        let desc = unsafe { shown.texture.GetDesc() };
        let Some(viewed) = swap_format(desc.Format) else {
            tracing::warn!(
                format = desc.Format.0,
                "present: a picture of this format cannot be presented"
            );
            return None;
        };
        let told_hdr = crate::hdr::display_info().is_some();
        // The picture (the base plane) and the planes laid over it, each
        // with its native format, the format it is read in, its size and
        // how the title says it is encoded.
        let base_space = crate::hdr::plane_space(spaces[0], desc.Format, told_hdr);
        let mut base = (
            shown,
            desc.Format,
            viewed,
            desc.Width as u32,
            desc.Height,
            base_space,
        );
        let mut over: Vec<(
            &crate::resource::HostTexture,
            DXGI_FORMAT,
            DXGI_FORMAT,
            u32,
            u32,
            crate::hdr::Space,
        )> = over
            .iter()
            .enumerate()
            .filter_map(|(i, plane)| {
                // SAFETY: a live resource.
                let of = unsafe { plane.texture.GetDesc() };
                let Some(viewed) = swap_format(of.Format) else {
                    static ONCE: std::sync::atomic::AtomicBool =
                        std::sync::atomic::AtomicBool::new(false);
                    if !ONCE.swap(true, Ordering::Relaxed) {
                        tracing::warn!(
                            format = of.Format.0,
                            "present: a plane of this format is not shown (said once)"
                        );
                    }
                    return None;
                };
                let word = spaces
                    .get(i + 1)
                    .copied()
                    .unwrap_or(crate::hdr::UNKNOWN_SPACE);
                let space = crate::hdr::plane_space(word, of.Format, told_hdr);
                Some((
                    &**plane,
                    of.Format,
                    viewed,
                    of.Width as u32,
                    of.Height,
                    space,
                ))
            })
            .collect();
        if told_hdr {
            static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                tracing::info!(
                    planes = 1 + over.len(),
                    base_space = ?base.5,
                    base_format = desc.Format.0,
                    over_spaces = ?over.iter().map(|plane| plane.5).collect::<Vec<_>>(),
                    over_formats = ?over.iter().map(|plane| plane.1.0).collect::<Vec<_>>(),
                    "HDR: the title presents these planes and colour spaces"
                );
            }
        }
        // Told HDR, the title can present its SDR interface first and its HDR
        // scene after it. The HDR plane has to be the base: otherwise it is
        // read as SDR and the interface is covered. Pick the first HDR plane
        // among all of them, keeping the others in their order.
        if told_hdr {
            let mut all = Vec::with_capacity(1 + over.len());
            all.push(base);
            all.extend(over.drain(..));
            let base_at = all
                .iter()
                .position(|plane| crate::hdr::is_hdr_plane(plane.5))
                .unwrap_or(0);
            if base_at != 0 {
                static SAID: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !SAID.swap(true, Ordering::Relaxed) {
                    tracing::info!(
                        planes = all.len(),
                        base = base_at,
                        base_space = ?all[base_at].5,
                        base_format = all[base_at].1.0,
                        first_space = ?all[0].5,
                        first_format = all[0].1.0,
                        "HDR: the title's HDR plane is the base; the planes before it go over it"
                    );
                }
            }
            base = all.remove(base_at);
            over = all;
        }
        if told_hdr && over.len() > 1 {
            static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                tracing::debug!(
                    planes = over.len() + 1,
                    "present: HDR compositing reads the base and the first plane over it only"
                );
            }
        }
        let own = (base.3, base.4);
        let (width, height) = over
            .iter()
            .fold(own, |(w, h), plane| (w.max(plane.3), h.max(plane.4)));
        let (width, height) = present_cap(width, height, frame);
        let hdr_planes = crate::hdr::is_hdr_plane(base.5)
            || over.iter().any(|plane| crate::hdr::is_hdr_plane(plane.5));
        // HDR output is HDR10 on 10-bit buffers. Told HDR when the display
        // is (the only way we tell it so), so that is the format to ask for
        // even when the title hands us a float scRGB scene: the plane pass
        // converts it. Without HDR10 the title's SDR picture is placed at
        // paper white, and a title that renders HDR is converted down into
        // the same 10-bit chain.
        let format = if told_hdr {
            DXGI_FORMAT_R10G10B10A2_UNORM
        } else {
            match swap_format(base.1) {
                Some(format) => format,
                None => {
                    tracing::warn!(
                        format = (base.1).0,
                        "present: a picture of this format cannot be presented"
                    );
                    return None;
                }
            }
        };
        if !over.is_empty() {
            static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !ONCE.swap(true, Ordering::Relaxed) {
                tracing::debug!(
                    first = ?own,
                    over = ?over.iter().map(|plane| (plane.3, plane.4)).collect::<Vec<_>>(),
                    picture = ?(width, height),
                    frame,
                    "present: the title presents more than one plane; the later ones are blended over the first"
                );
            }
        }
        let mut presenter = self.presenter.lock().unwrap_or_else(|e| e.into_inner());
        if presenter.is_none() {
            *presenter = match self.presenter(width, height, format) {
                Ok(p) => Some(p),
                Err(e) => {
                    tracing::warn!(error = %e, "swap chain: not made");
                    return None;
                }
            };
        }
        let p = presenter.as_mut()?;
        p.schedule.begin();
        if (p.width, p.height, p.format) != (width, height, format) {
            // Presents sent ahead hold back buffers until they have run.
            settle_now(WHY_SYNC);
            if !crate::fsrfg::proxy_off() {
                return None;
            }
            crate::dlssfg::before_resize();
            // SAFETY: no back buffer is held; every submission was waited for.
            let resized = unsafe {
                p.swap_chain
                    .ResizeBuffers(BUFFERS, width, height, format, p.flags)
            };
            match resized {
                Ok(()) => {
                    (p.width, p.height, p.format) = (width, height, format);
                    match p.follow.current() {
                        Some((hdr10, display)) => {
                            crate::hdr::set_swap_chain(&p.swap_chain, hdr10, format, Some(display));
                        }
                        None => crate::hdr::apply_swap_chain(&p.swap_chain, format),
                    }
                    tracing::info!(
                        width,
                        height,
                        format = format.0,
                        frame,
                        "swap chain: buffers made again for another size or format"
                    );
                    self.log_video_memory("right after the swap chain's buffers were made again");
                }
                Err(e) => {
                    tracing::warn!(error = %e, width, height, "swap chain: not resized");
                    return None;
                }
            }
        }
        // Follow the display the window is actually on: Windows HDR may have
        // been switched, or the window moved to another monitor.
        if let Some((hdr10, display)) = p.follow.check(p.hwnd)
            && told_hdr
        {
            // Presents sent ahead hold back buffers made for the old colour
            // space: let them run before the chain changes under them.
            settle_now(WHY_SYNC);
            crate::hdr::set_swap_chain(&p.swap_chain, hdr10, p.format, Some(display));
        }
        // What the plane pass writes. The swap chain's own answer decides,
        // not what was asked for: a chain that refused HDR10 converts the
        // title's HDR light down instead of showing its PQ codes as SDR.
        let out = if crate::hdr::hdr_active() {
            Some(crate::hdr::Out::Pq)
        } else if told_hdr && hdr_planes {
            Some(crate::hdr::Out::Sdr)
        } else {
            None
        };
        // A single PQ 10-bit plane on an HDR10 chain is copied untouched;
        // anything else is converted or composited in linear light.
        let composed = match out {
            Some(crate::hdr::Out::Pq) => {
                !over.is_empty()
                    || !crate::hdr::passthrough(base.5, base.1)
                    || crate::planes::exposure_active()
            }
            Some(crate::hdr::Out::Sdr) => true,
            None => false,
        };
        // Frame generation shows the frame itself, behind the frames it
        // generates before it, unless the frame is read back at once. An
        // HDR10 chain is supported; the SDR way down from a refused HDR10
        // chain is not.
        let read_now = crate::capture::wanted(frame) || crate::capture::listed(frame);
        let laid: Vec<crate::dlssfg::Over> = over
            .iter()
            .map(|plane| (plane.0, plane.2, plane.5))
            .collect();
        // The frame's colour without the interface: consumed once per present
        // whether FSR/DLSS FG or XeSS FG uses it (never carried to a later frame).
        let hudless = crate::hudless::presented(&base.0.texture);
        let plain = read_now || out == Some(crate::hdr::Out::Sdr);
        if crate::dlssfg::present(
            self,
            &p.swap_chain,
            base.0,
            base.2,
            base.5,
            out,
            &laid,
            [own.0, own.1],
            [width, height],
            format,
            plain,
            hudless.clone(),
        ) {
            p.meter.frame(p.hwnd);
            return Some(false);
        }
        // Not generated this frame: AMD's swap chain (if any) presents plainly.
        if !crate::fsrfg::proxy_off() {
            return None;
        }
        // Proxies and generated presents own their own pacing. Do not retain
        // a failed wait across a display transition or an occluded window.
        if let Some(event) = p.latency.as_ref() {
            // SAFETY: the presenter owns the event through this wait.
            if unsafe { WaitForSingleObject(event.0, 50) }
                == windows::Win32::Foundation::WAIT_OBJECT_0
            {
                crate::work::WAITABLE.fetch_add(1, Ordering::Relaxed);
            } else {
                tracing::warn!("frame latency wait did not complete, resuming ordinary present");
                p.latency = None;
            }
        }
        // The base plane is copied where it has the picture's size and no
        // adjustment or conversion is active; otherwise it is drawn.
        // Frame warp draws the scene plane (it turns it); the plain copy cannot.
        let warp = crate::framewarp::wanted();
        let whole = !warp
            && !composed
            && base.2 == format
            && own == (width, height)
            && !crate::planes::exposure_active()
            && crate::planes::aspect_viewport([width, height]).is_none();
        let mut turn = None;
        // SAFETY: our swap chain, list and a live source texture.
        unsafe {
            let index = p.swap_chain.GetCurrentBackBufferIndex();
            let Ok(back) = p.swap_chain.GetBuffer::<ID3D12Resource>(index) else {
                return None;
            };
            // Sent ahead ([`late`]) unless the frame is to be
            // read back at once (a saved or listed frame): then a list of
            // its own, one whose last flight has finished or a new one.
            let mut air = 0;
            let slot = if late() && !read_now {
                let finished = FINISHED.load(Ordering::Acquire);
                air = p
                    .ahead
                    .iter()
                    .filter(|(_, flown)| *flown > finished)
                    .count() as u64;
                p.ahead
                    .iter()
                    .position(|(_, flown)| *flown <= finished)
                    .or_else(|| {
                        let list = self.new_list().ok()?;
                        list.close();
                        p.ahead.push((list, 0));
                        Some(p.ahead.len() - 1)
                    })
            } else {
                None
            };
            let prepared = if crate::frame_lab::policy("overlay", crate::stream_work::overlay())
                && slot.is_some()
                && whole
                && !read_now
                && !warp
                && crate::overlay::shown()
                && p.schedule.native()
            {
                crate::overlay::prepare(&back, format, width, height)
            } else {
                None
            };
            if prepared.is_some() { crate::frame_lab::activated("overlay"); }
            let panel = slot.filter(|_| prepared.is_some() && crate::stream_work::split_present())
                .and_then(|i| {
                    while p.panels.len() <= i {
                        let panel = self.new_list().ok()?;
                        panel.close();
                        p.panels.push(panel);
                    }
                    p.panels.get(i)
                });
            let copy = match slot {
                Some(i) => &p.ahead[i].0,
                None => &p.copy,
            };
            copy.reset();
            let list = &copy.list;
            // Its card time under its own name; it goes with the
            // submission made of it below (`crate::cardzones::layer`).
            crate::cardzones::layer(list, false, "layer: the present's copy");
            let reads = if whole {
                crate::barriers::ACCESS_COPY_SOURCE
            } else {
                crate::barriers::ACCESS_SHADER_RESOURCE
            };
            let (mut read, mut unread) = crate::barriers::bracket(base.0, reads);
            for plane in &over {
                let (there, from) =
                    crate::barriers::bracket(plane.0, crate::barriers::ACCESS_SHADER_RESOURCE);
                read.extend(there);
                unread.extend(from);
            }
            crate::barriers::record_textures(list, &read);
            // Intel's swap chain wants the whole HUD-less picture in exact COPY_SOURCE layout, and a
            // legacy barrier from a layout the texture is not in is undefined on AMD (upstream PR #639).
            let exact: Vec<[crate::barriers::Texture; 2]> = if whole && crate::xefg::presents() {
                base.0
                    .layouts()
                    .into_iter()
                    .filter(|&(_, layout)| {
                        layout != crate::barriers::LAYOUT_COPY_SOURCE
                            && crate::barriers::holds(layout, crate::barriers::ACCESS_COPY_SOURCE)
                    })
                    .map(|(sub, layout)| {
                        crate::barriers::around(
                            &base.0.texture,
                            sub,
                            layout,
                            crate::barriers::ACCESS_COPY_SOURCE,
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            };
            if !exact.is_empty() {
                let to_copy_source: Vec<_> = exact.iter().map(|b| b[0]).collect();
                crate::barriers::record_textures(list, &to_copy_source);
                unread.extend(exact.into_iter().map(|b| b[1]));
            }
            // XeSS frame generation: prefer the captured HUD-less colour (before the
            // title's interface composite draw) when present and matching the back
            // buffer size, so the HUD/minimap/reticle never ghost in generated frames.
            if whole {
                let xefg_hudless = if crate::xefg::presents()
                    && over.is_empty()
                    && out != Some(crate::hdr::Out::Pq)
                {
                    hudless.as_ref().filter(|h| {
                        let d = h.GetDesc();
                        d.Width as u32 == width && d.Height == height
                    })
                } else {
                    None
                };
                if let Some(h) = xefg_hudless {
                    list.ResourceBarrier(&[transition(
                        h,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                    )]);
                    if let Some(inputs) = crate::xefg::tag(
                        list,
                        Some((h, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)),
                        [width, height],
                    ) {
                        copy.hold(Box::new((inputs, h.clone())));
                    }
                    list.ResourceBarrier(&[transition(
                        h,
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                } else if let Some(inputs) = crate::xefg::tag(
                    list,
                    Some((&base.0.texture, D3D12_RESOURCE_STATE_COPY_SOURCE)),
                    [width, height],
                ) {
                    copy.hold(Box::new(inputs));
                }
            }
            // The picture: the first plane, then the others over it. With
            // planes drawn, a saved frame is read from the picture.
            let drawn = !whole || !over.is_empty();
            let mut state = D3D12_RESOURCE_STATE_PRESENT;
            let to = |state: &mut D3D12_RESOURCE_STATES, next: D3D12_RESOURCE_STATES| {
                list.ResourceBarrier(&[transition(&back, *state, next)]);
                *state = next;
            };
            if whole {
                to(&mut state, D3D12_RESOURCE_STATE_COPY_DEST);
                list.CopyResource(&back, &base.0.texture);
            }
            if drawn {
                to(&mut state, D3D12_RESOURCE_STATE_RENDER_TARGET);
                if !whole {
                    let size = [width, height];
                    let sample = crate::framewarp::sample(warp, size);
                    let hud_free = hudless
                        .as_ref()
                        .filter(|_| sample.is_some() && over.is_empty());
                    if let Some(h) = hud_free {
                        list.ResourceBarrier(&[transition(
                            h,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                        )]);
                        copy.keep(h);
                    }

                    let overlay = over
                        .first()
                        .filter(|_| composed)
                        .map(|plane| (&plane.0.texture, plane.2, plane.5));
                    let picture = crate::planes::Scene::new(
                        (&base.0.texture, base.2, base.5),
                        overlay,
                        out.filter(|_| composed),
                        Some(size),
                        sample.as_ref().map(|s| s.draw(hud_free)),
                    );
                    let displayed = picture.record(self, list, &back, size, format);
                    if displayed {
                        turn = sample.as_ref().map(|s| s.turn);
                    }
                    if crate::xefg::presents() {
                        let scene = if displayed
                            && crate::xefg::active()
                            && out != Some(crate::hdr::Out::Sdr)
                        {
                            crate::xefg::hudless_like(&self.device, &back)
                        } else {
                            None
                        };
                        let mut ready = false;
                        if let Some(target) = &scene {
                            // SDR interface planes are drawn later. If the interface is already
                            // in the back buffer, draw just the scene instead of copying the HUD.
                            if let Some(bare) = picture.without_interface() {
                                list.ResourceBarrier(&[transition(
                                    target,
                                    crate::xefg::HUDLESS_REST,
                                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                                )]);
                                ready = bare.record(self, list, target, size, format);
                                list.ResourceBarrier(&[transition(
                                    target,
                                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                                    crate::xefg::HUDLESS_REST,
                                )]);
                            } else {
                                to(&mut state, D3D12_RESOURCE_STATE_COPY_SOURCE);
                                list.ResourceBarrier(&[transition(
                                    target,
                                    crate::xefg::HUDLESS_REST,
                                    D3D12_RESOURCE_STATE_COPY_DEST,
                                )]);
                                list.CopyResource(target, &back);
                                list.ResourceBarrier(&[transition(
                                    target,
                                    D3D12_RESOURCE_STATE_COPY_DEST,
                                    crate::xefg::HUDLESS_REST,
                                )]);
                                to(&mut state, D3D12_RESOURCE_STATE_RENDER_TARGET);
                                ready = true;
                            }
                            copy.keep(target);
                        }
                        let tagged = scene
                            .as_ref()
                            .filter(|_| ready)
                            .map(|t| (t, crate::xefg::HUDLESS_REST));
                        if let Some(inputs) = crate::xefg::tag(list, tagged, size) {
                            copy.hold(Box::new(inputs));
                        }
                    }
                    if let Some(h) = hud_free {
                        list.ResourceBarrier(&[transition(
                            h,
                            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                        )]);
                    }
                }
                if !composed {
                    for plane in &over {
                        crate::planes::record(
                            self,
                            list,
                            &back,
                            [width, height],
                            format,
                            &plane.0.texture,
                            plane.2,
                            true,
                        );
                    }
                }
            }
            let capture = crate::capture::wanted(frame)
                .then(|| {
                    if drawn {
                        to(&mut state, D3D12_RESOURCE_STATE_COPY_SOURCE);
                        crate::capture::read_back(&self.device, list, &back)
                    } else {
                        crate::capture::read_back(&self.device, list, &base.0.texture)
                    }
                })
                .flatten();
            // Sample the rendered frame before the performance overlay. The
            // composited path reads the base as an SRV, so copy the back buffer.
            let rows = if crate::flash::enabled() {
                if drawn {
                    if state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                        to(&mut state, D3D12_RESOURCE_STATE_COPY_SOURCE);
                    }
                    crate::flash::rows(list, &back, frame)
                } else {
                    crate::flash::rows(list, &base.0.texture, frame)
                }
            } else {
                false
            };
            let rolling = if crate::screenshot::rolling_enabled() {
                if state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                    to(&mut state, D3D12_RESOURCE_STATE_COPY_SOURCE);
                }
                crate::screenshot::record(true, &self.device, list, &back)
                    .map(|s| s.rolling(frame as u64))
            } else {
                None
            };
            // Submit the copy before waiting for panel preparation. Only
            // the final list transitions the back buffer to PRESENT. DIRECT
            // FIFO ordering makes its fence cover both command allocators.
            let (copy, list) = if let Some(panel) = panel {
                if state != D3D12_RESOURCE_STATE_COPY_DEST {
                    to(&mut state, D3D12_RESOURCE_STATE_COPY_DEST);
                }
                crate::barriers::record_textures(list, &unread);
                unread.clear();
                crate::cardzones::layer_close(list);
                copy.close();
                if self.execute_own(copy) == 0 {
                    fail(format_args!("present copy submission failed"));
                }
                crate::frame_lab::activated("present");
                panel.reset();
                crate::cardzones::layer(&panel.list, false, "layer: present overlay");
                (panel, &panel.list)
            } else {
                (copy, list)
            };
            let to = |state: &mut D3D12_RESOURCE_STATES, next: D3D12_RESOURCE_STATES| {
                list.ResourceBarrier(&[transition(&back, *state, next)]);
                *state = next;
            };
            drop(prepared);
            let show_overlay = crate::overlay::shown();
            if show_overlay && state != D3D12_RESOURCE_STATE_COPY_DEST {
                to(&mut state, D3D12_RESOURCE_STATE_COPY_DEST);
            }
            // The layer's panel over the frame, if one shows.
            let overlay = if show_overlay {
                crate::overlay::record(self, list, &back, format, width, height)
            } else {
                None
            };
            // Clipboard screenshot (Shift+2): recorded after the overlay copy so
            // any visible panel (such as the F3 performance overlay) is included.
            let shot = crate::screenshot::take()
                .map(|file| {
                    if state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                        to(&mut state, D3D12_RESOURCE_STATE_COPY_SOURCE);
                    }
                    crate::screenshot::record(file, &self.device, list, &back)
                })
                .flatten();
            #[cfg(feature = "diagnostics")]
            let probe = if slot.is_some() {
                None
            } else {
                crate::capture::probe(&self.device, list, &base.0.texture)
            };
            crate::barriers::record_textures(list, &unread);
            if state != D3D12_RESOURCE_STATE_PRESENT {
                to(&mut state, D3D12_RESOURCE_STATE_PRESENT);
            }
            crate::cardzones::layer_close(list);
            copy.close();
            let flown = match slot {
                Some(i) => {
                    let flown = self.execute_own(copy);
                    if panel.is_some() && flown == 0 {
                        fail(format_args!("present overlay submission failed"));
                    }
                    LAST_PRESENT.store(flown, Ordering::Relaxed);
                    p.ahead[i].1 = flown;
                    flown
                }
                None => {
                    self.execute(&[copy]);
                    0
                }
            };
            crate::flash::rows_sent(rows, flown);
            if let Some(s) = rolling {
                if flown != 0 {
                    retire(s.arm())
                } else {
                    s.finish()
                }
            }
            if let Some(panel) = overlay {
                // Until the list that copies from it has run.
                retire(panel);
            }
            if let Some(shot) = shot {
                if flown != 0 {
                    // Handed off to a background worker once the host retires this flight.
                    retire(shot.arm());
                } else {
                    shot.finish();
                }
            }
            if let Some((buffer, footprint)) = capture {
                crate::capture::save_read_back(frame, &buffer, &footprint);
            }
            {
                let _zone = jaxe_tracy::zone!("swap chain Present");
                let called = std::time::Instant::now();
                p.schedule.signal(self);
                p.schedule
                    .pace(warp || turn.is_some() || crate::xefg::presents());
                crate::frame_lab::note(crate::frame_lab::Op::Present);
                if !warp
                    && !read_now
                    && turn.is_none()
                    && p.schedule.defer(&p.swap_chain, flown, air)
                {
                    p.meter.frame(p.hwnd);
                    return Some(false);
                }
                crate::xefg::before_present();
                let at = std::time::Instant::now();
                let result = p.swap_chain.Present(present_interval(), present_flags());
                presented(result, true, at);
                if result.0 == 0 {
                    crate::framewarp::presented(turn, at);
                }
                crate::xefg::after_present();
                if flown != 0 {
                    present_ahead(flown, air, called.elapsed());
                }
            }
            p.meter.frame(p.hwnd);
            #[cfg(feature = "diagnostics")]
            return Some(probe.is_some_and(|b| crate::capture::black(&b)));
            #[cfg(not(feature = "diagnostics"))]
            Some(false)
        }
    }

    fn presenter(
        &self,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
    ) -> windows::core::Result<Presenter> {
        let hwnd = match noted_title_window().or_else(title_window) {
            Some(hwnd) => hwnd,
            None => window(width, height)?,
        };
        self.log_video_memory("right before the swap chain is made");
        // SAFETY: plain object creation for our window.
        unsafe {
            let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            // Presents that the screen's refresh does not hold, where the
            // system has them ([`TEARING`]).
            let mut tearing = windows::core::BOOL(0);
            let asked = factory.cast::<IDXGIFactory5>().and_then(|f| {
                f.CheckFeatureSupport(
                    DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                    std::ptr::from_mut(&mut tearing).cast(),
                    std::mem::size_of::<windows::core::BOOL>() as u32,
                )
            });
            let no_tearing = std::env::var("JAXE_NO_TEARING").ok().is_some_and(|v| {
                matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true")
            });
            // JAXE_NO_TEARING=1 only: for 240Hz+ DSC monitors that show "No Signal" on Alt+Enter. Turning it off
            // on its own whenever the swap chain was larger than the monitor (07.1) did so for nearly everyone
            // (the title's 4K picture on 1080p/1440p screens): composed presents, less smooth at the same fps.
            TEARING.store(
                !no_tearing && asked.is_ok() && tearing.as_bool(),
                Ordering::Relaxed,
            );
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: BUFFERS,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Flags: swap_chain_flags().0 as u32,
                ..Default::default()
            };
            // XeSS frame generation's proxy swap chain where it is asked for and can be made.
            let mut flags = swap_chain_flags();
            let mut native = false;
            let swap_chain = match crate::xefg::swap_chain(
                &factory,
                &self.device,
                &self.queues[crate::queues::GRAPHICS],
                hwnd,
                &desc,
            ) {
                Some(chain) => chain,
                None => match (self.is_amd() && crate::fsrfg::proxy_requested())
                    .then(|| crate::fsrfg::make_proxy(&factory, &self.queues[crate::queues::GRAPHICS], hwnd, &desc))
                    .flatten()
                {
                    Some(chain) => chain,
                    None => {
                        native = true;
                        let create = |d: &DXGI_SWAP_CHAIN_DESC1| {
                            factory.CreateSwapChainForHwnd(
                                &self.queues[crate::queues::GRAPHICS],
                                hwnd,
                                d,
                                None,
                                None,
                            )
                        };
                        let mut native = desc;
                        let wait = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;
                        native.Flags |= wait.0 as u32;
                        let chain = if std::env::var("JAXE_WAITABLE_PRESENT").as_deref() != Ok("0")
                        {
                            match create(&native) {
                                Ok(c) => {
                                    flags.0 |= wait.0;
                                    c
                                }
                                Err(e) => {
                                    tracing::info!(%e,"native waitable chain unavailable");
                                    create(&desc)?
                                }
                            }
                        } else {
                            create(&desc)?
                        };
                        chain.cast::<IDXGISwapChain3>()?
                    }
                },
            };
            crate::hdr::apply_swap_chain(&swap_chain, format);
            // DXGI's own Alt+Enter puts the swap chain into its full-screen
            // state, where a flip-model swap chain presents nothing until
            // its buffers are made again for the screen; ours follow the
            // title's picture. The layer takes the key itself
            // ([`alt_enter`]). On the factory the swap chain names as its
            // parent, which is the one whose association counts.
            let associated = swap_chain
                .GetParent::<IDXGIFactory1>()
                .and_then(|parent| parent.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER));
            if let Err(e) = associated {
                tracing::warn!(error = %e, "window: DXGI still handles Alt+Enter (its full-screen state shows nothing)");
            }
            SHOWN_IN.store(hwnd.0 as usize, Ordering::Release);
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(hwnd),
                crate::display_awake::WM_APP_DISPLAY_AWAKE,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
            // Apply startup display mode (`JAXE_DISPLAY_MODE=borderless|fullscreen|windowed`)
            // asynchronously via PostMessageW to the window thread so we never deadlock the
            // Win32 message loop from the render thread (Issue #31 & Wine PR #23).
            let display_mode = std::env::var("JAXE_DISPLAY_MODE")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            match display_mode.as_str() {
                "borderless"
                | "borderless-fullscreen"
                | "borderless_fullscreen"
                | "fullscreen"
                | "exclusive" => {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(hwnd),
                        WM_APP_BORDERLESS,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                    tracing::info!(
                        mode = %display_mode,
                        "display mode: borderless fullscreen queued on window thread"
                    );
                }
                _ => {}
            }
            let copy = self.new_list()?;
            copy.close();
            tracing::info!(
                width,
                height,
                format = format.0,
                tearing = TEARING.load(Ordering::Relaxed),
                "swap chain: presenting to a window"
            );
            self.log_video_memory("right after the swap chain is made");
            Ok(Presenter {
                schedule: frame_schedule::Schedule::new(self, native),
                latency: if flags.0 & DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 != 0 {
                    Latency::new(&swap_chain)
                } else {
                    None
                },
                flags,
                swap_chain,
                width,
                height,
                format,
                copy,
                ahead: Vec::new(),
                panels: Vec::new(),
                hwnd,
                meter: Meter::new(),
                follow: crate::hdr::Follow::new(),
            })
        }
    }
}

/// The title's top-level window, as `jaxe-hle` hooked it at its creation ([`note_title_window`]); 0 before.
static TITLE_WINDOW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// From `jaxe-hle`'s hook of the title's `CreateWindowEx`: the title's own top-level window, whose procedure ours
/// runs in front of. The picture is shown there: the map's and menus' mouse (the wheel's zoom, drags, hover,
/// clicks) is handled by that procedure only, and a window of ours passes none of it on.
pub fn note_title_window(hwnd: *mut std::ffi::c_void) {
    // Set the caption on the creating thread before the presenter can show the window.
    // SAFETY: the window hook just created this window on this thread.
    unsafe {
        let _ = SetWindowTextW(HWND(hwnd), w!("Jaxe"));
    }
    TITLE_WINDOW.store(hwnd as usize, Ordering::Release);
}

/// [`TITLE_WINDOW`] if it is still a window, shown if the title left it hidden: the title shows its window with a
/// show command a console never acts on (zero: hidden), so [`title_window`], which takes visible windows only, found
/// none and the picture went to a window of ours.
fn noted_title_window() -> Option<HWND> {
    let hwnd = HWND(TITLE_WINDOW.load(Ordering::Acquire) as *mut _);
    if hwnd.0.is_null() {
        return None;
    }
    // SAFETY: plain queries of a window handle, and an asynchronous show (the window's thread is the title's, which
    // may be waiting on us).
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return None;
        }
        if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_SHOW);
        }
    }
    Some(hwnd)
}

/// A visible top-level window of this process: the one the title made, if
/// it made one.
fn title_window() -> Option<HWND> {
    extern "system" fn visit(hwnd: HWND, found: LPARAM) -> windows::core::BOOL {
        let mut process = 0;
        // SAFETY: a window handle from the enumeration; `found` is ours.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut process));
            if process == windows::Win32::System::Threading::GetCurrentProcessId()
                && IsWindowVisible(hwnd).as_bool()
            {
                *(found.0 as *mut Option<HWND>) = Some(hwnd);
                return false.into();
            }
        }
        true.into()
    }
    let mut found: Option<HWND> = None;
    // SAFETY: the callback only writes `found`, which outlives the call.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut found as isize)) };
    found
}

/// The window the swap chain shows the picture in; 0 before there is one.
static SHOWN_IN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Client-area dimensions (`[width, height]`) of the window the swap chain presents into.
/// `JAXE_PRESENT_CAP=1`: the swap chain no bigger than the monitor it shows on. The console's interface
/// plane is 4K whatever the output, so without this every PC presents 3840x2160 and Windows scales it
/// down to the monitor; on an 8 GB card the 4K back buffers (and frame generation's buffers, made at
/// their size) push card memory over its budget. Each plane is stretched over the whole target by
/// UV (`crate::planes`), so the picture and interface land where they did; the aspect is kept, so
/// letterboxing is unchanged. Only shrinks. Monitor looked up again every 240 frames.
fn present_cap(width: u32, height: u32, frame: u64) -> (u32, u32) {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| {
        let on = std::env::var("JAXE_PRESENT_CAP").is_ok_and(|v| v.trim() == "1");
        tracing::info!(on, "present: swap chain capped at the monitor's size (JAXE_PRESENT_CAP)");
        on
    }) {
        return (width, height);
    }
    static MONITOR: Mutex<(u64, [u32; 2])> = Mutex::new((u64::MAX, [0, 0]));
    let monitor = {
        let mut m = MONITOR.lock().unwrap_or_else(|e| e.into_inner());
        if m.0 == u64::MAX || frame.wrapping_sub(m.0) >= 240 {
            *m = (frame, monitor_pixels().unwrap_or([0, 0]));
        }
        m.1
    };
    capped_to(width, height, monitor)
}

/// `width` x `height` scaled down (aspect kept) to fit `monitor`; as is when it fits or the monitor is unknown.
fn capped_to(width: u32, height: u32, monitor: [u32; 2]) -> (u32, u32) {
    let [mw, mh] = monitor;
    if mw == 0 || mh == 0 || width == 0 || height == 0 || (width <= mw && height <= mh) {
        return (width, height);
    }
    let s = (f64::from(mw) / f64::from(width)).min(f64::from(mh) / f64::from(height));
    (((f64::from(width) * s).round() as u32).max(1), ((f64::from(height) * s).round() as u32).max(1))
}

#[cfg(test)]
#[test]
fn present_cap_shrinks_to_the_monitor_keeping_aspect() {
    assert_eq!(capped_to(3840, 2160, [1920, 1080]), (1920, 1080));
    assert_eq!(capped_to(3840, 2160, [2560, 1440]), (2560, 1440));
    assert_eq!(capped_to(3840, 2160, [3440, 1440]), (2560, 1440));
    assert_eq!(capped_to(3840, 2160, [1920, 1200]), (1920, 1080));
    assert_eq!(capped_to(3840, 2160, [3840, 2160]), (3840, 2160));
    assert_eq!(capped_to(1920, 1080, [2560, 1440]), (1920, 1080));
    assert_eq!(capped_to(3840, 2160, [0, 0]), (3840, 2160));
}

/// The physical size of the monitor the picture's window is on (the primary one before the window
/// exists), asked per-monitor DPI aware so a scaled desktop still gives pixels.
fn monitor_pixels() -> Option<[u32; 2]> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
        MonitorFromPoint, MonitorFromWindow,
    };
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetThreadDpiAwarenessContext(context: isize) -> isize;
    }
    /// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`.
    const PER_MONITOR: isize = -4;
    let hwnd = HWND(SHOWN_IN.load(Ordering::Acquire) as *mut _);
    // SAFETY: plain queries; the thread's DPI context is put back as it was.
    unsafe {
        let was = SetThreadDpiAwarenessContext(PER_MONITOR);
        let monitor = if hwnd.0.is_null() {
            MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
        } else {
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
        };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let ok = GetMonitorInfoW(monitor, &mut info).as_bool();
        if was != 0 {
            SetThreadDpiAwarenessContext(was);
        }
        let r = info.rcMonitor;
        let (w, h) = ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32);
        (ok && w > 0 && h > 0).then_some([w, h])
    }
}

pub(crate) fn shown_client_size() -> Option<[u32; 2]> {
    let hwnd = HWND(SHOWN_IN.load(Ordering::Acquire) as *mut _);
    if hwnd.0.is_null() {
        return None;
    }
    let mut rc = RECT::default();
    // SAFETY: plain client-rect query on the presentation window.
    if unsafe { GetClientRect(hwnd, &mut rc) }.is_err() {
        return None;
    }
    let w = (rc.right - rc.left).max(0) as u32;
    let h = (rc.bottom - rc.top).max(0) as u32;
    (w > 0 && h > 0).then_some([w, h])
}

/// The DPI of the monitor the picture's window is on, and the height of the
/// window's client area in that monitor's pixels: for the size of what the
/// layer draws over the picture (`crate::overlay`). Asked as a thread that
/// knows each monitor's DPI, whatever the process declared of itself (one
/// that declared nothing is told 96 and a client area scaled to match).
pub(crate) fn shown_dpi() -> Option<(u32, u32)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetThreadDpiAwarenessContext(context: isize) -> isize;
    }
    #[link(name = "shcore")]
    unsafe extern "system" {
        fn GetDpiForMonitor(
            monitor: *mut std::ffi::c_void,
            kind: u32,
            x: *mut u32,
            y: *mut u32,
        ) -> i32;
    }
    /// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`.
    const PER_MONITOR: isize = -4;
    /// `MDT_EFFECTIVE_DPI`.
    const EFFECTIVE: u32 = 0;
    let hwnd = HWND(SHOWN_IN.load(Ordering::Acquire) as *mut _);
    if hwnd.0.is_null() {
        return None;
    }
    // SAFETY: plain queries of a window of this process; the thread's
    // context is put back as it was.
    unsafe {
        let was = SetThreadDpiAwarenessContext(PER_MONITOR);
        let (mut x, mut y) = (0u32, 0u32);
        let asked = GetDpiForMonitor(
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST).0,
            EFFECTIVE,
            &mut x,
            &mut y,
        );
        let mut client = RECT::default();
        let sized = GetClientRect(hwnd, &mut client);
        if was != 0 {
            SetThreadDpiAwarenessContext(was);
        }
        (asked >= 0 && y > 0 && sized.is_ok() && client.bottom > client.top)
            .then(|| (y, (client.bottom - client.top) as u32))
    }
}

/// The result of a swap chain's Present: one other than plain success is
/// said once for each result, since a swap chain that shows nothing says
/// why only there.
pub(crate) fn presented(result: windows::core::HRESULT, base: bool, at: std::time::Instant) {
    completed_present(result, base, at.elapsed());
}

fn completed_present(result: windows::core::HRESULT, base: bool, elapsed: std::time::Duration) {
    crate::overlay::perf::presented();
    if base {
        crate::frame_trace::present(elapsed, result.0);
        if result.0 == 0 {
            crate::dlssfg::drive_present();
            crate::session::presented();
        }
    }
    if result.0 == 0 {
        return;
    }
    static SAID: Mutex<Vec<i32>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.contains(&result.0) {
        said.push(result.0);
        tracing::warn!(
            result = format_args!("{:#010x}", result.0 as u32),
            message = %result.message(),
            "swap chain: Present did not plainly succeed (said once per result)"
        );
    }
}

/// What a list notes as its last use of a texture for every use that
/// reads it ([`use_class`]): by shaders through a view (both shader read
/// states), by a depth view that writes no plane (the depth read state),
/// as a copy's or resolve's source. One for every read: a depth texture
/// one draw tests and another's shaders read is used the same way by
/// both.
pub(crate) const TEXTURE_READ: u32 = 0x20 | 0x40 | 0x80;

/// A use that needs legacy state `state` as a list notes it
/// (`HostList::uses`): the state for one that writes the texture,
/// [`TEXTURE_READ`] for one that reads it.
pub(crate) fn use_class(state: u32) -> u32 {
    if state & WRITE_STATES != 0 {
        state
    } else {
        TEXTURE_READ
    }
}

/// `state` without the bits a host texture's flags `flags` forbid: the
/// console lets the title name states its own resources allow (unordered
/// access on a depth target, whose host copy cannot have both).
pub(crate) fn legal_for(flags: u32, state: u32) -> u32 {
    // (flag, set or clear forbids, state bits): render target, unordered
    // access, depth, denied shader resource.
    const FORBIDDEN: [(u32, bool, u32); 4] = [
        (0x1, false, 0x4),
        (0x4, false, 0x8),
        (0x2, false, 0x10 | 0x20),
        (0x8, true, 0x40 | 0x80),
    ];
    FORBIDDEN
        .iter()
        .filter(|&&(flag, deny, _)| (flags & flag != 0) == deny)
        .fold(state, |s, &(_, _, bits)| s & !bits)
}

impl Host {
    /// The card's memory as the system accounts it to this process, in
    /// bytes: the budget and the use of the card's own memory, then of the
    /// PC's memory shared with the card (where the system moves what does
    /// not fit on the card).
    pub(crate) fn video_memory(&self) -> Option<[u64; 4]> {
        let adapter = self.adapter.as_ref()?;
        let mut own = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let mut shared = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: plain queries that fill our structures.
        unsafe {
            adapter
                .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut own)
                .ok()?;
            // Some drivers expose only the local segment. A missing shared
            // budget must not suppress the valid local pressure signal.
            if adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut shared).is_err() {
                shared = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            }
        }
        // The card's budget moved by 256 MB or more since the last look:
        // said at once, with what was in use at the last look, so the log
        // has the moment. (It fell from 11,242 MB to some 10,300 MB with
        // the first world frame in seven runs, and the memory line,
        // seconds later, was the first to show it. We reserve nothing
        // and make the swap chain once, at the start.)
        static LAST: [std::sync::atomic::AtomicU64; 3] =
            [const { std::sync::atomic::AtomicU64::new(0) }; 3];
        let now = [own.Budget, own.CurrentUsage, shared.CurrentUsage];
        let last = [0, 1, 2].map(|i| LAST[i].swap(now[i], Ordering::Relaxed));
        if last[0] != 0 && last[0].abs_diff(own.Budget) >= (256u64 << 20) {
            tracing::debug!(
                "card memory: the system changed its budget from {} MB to {} MB (frame {}); at the last look {} MB of \
                 the card's and {} MB of the PC's shared memory were in use",
                last[0] >> 20,
                own.Budget >> 20,
                crate::frame::current(),
                last[1] >> 20,
                last[2] >> 20
            );
            self.log_video_memory("right after that change");
        }
        Some([
            own.Budget,
            own.CurrentUsage,
            shared.Budget,
            shared.CurrentUsage,
        ])
    }

    /// The host GPU adapter's name (for the performance panel).
    pub(crate) fn adapter_name(&self) -> String {
        self.adapter
            .as_ref()
            .and_then(|a| unsafe { a.GetDesc1() }.ok())
            .map(|d| {
                let end = d
                    .Description
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(d.Description.len());
                String::from_utf16_lossy(&d.Description[..end])
                    .trim()
                    .to_owned()
            })
            .unwrap_or_default()
    }

    /// The host GPU adapter's dedicated memory in bytes (0: unknown).
    pub(crate) fn adapter_memory(&self) -> u64 {
        self.adapter
            .as_ref()
            .and_then(|a| unsafe { a.GetDesc1() }.ok())
            .map_or(0, |d| d.DedicatedVideoMemory as u64)
    }

    /// The host GPU adapter's PCI vendor and device ids.
    pub(crate) fn adapter_ids(&self) -> Option<(u32, u32)> {
        self.adapter
            .as_ref()
            .and_then(|a| unsafe { a.GetDesc1() }.ok())
            .map(|d| (d.VendorId, d.DeviceId))
    }

    /// Whether the host GPU adapter is an AMD GPU (`VendorId == 0x1002`).
    pub(crate) fn is_amd(&self) -> bool {
        self.adapter
            .as_ref()
            .and_then(|a| unsafe { a.GetDesc1() }.ok())
            .is_some_and(|d| d.VendorId == 0x1002)
    }

    fn skip_empty_lists(&self) -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| {
            let enabled = !cfg!(feature = "diagnostics")
                && !dred_on()
                && !crate::pix::capturing()
                && !jaxe_tracy::ON
                && !crate::cardzones::times()
                && match std::env::var("JAXE_SKIP_EMPTY_LISTS").as_deref() {
                    Ok("0") => false,
                    Ok("1") => true,
                    _ => self.is_rdna4(),
                };
            tracing::info!(enabled, "skip empty title command lists (JAXE_SKIP_EMPTY_LISTS)");
            enabled
        })
    }

    /// Whether the host GPU adapter is an AMD RDNA 4 (RX 9000 series) GPU.
    pub(crate) fn is_rdna4(&self) -> bool {
        self.adapter_ids()
            .is_some_and(|(vendor, device)| vendor == 0x1002 && (device & 0xff00) == 0x7500)
    }

    /// Both of the system's memory groups for this process, in bytes: for
    /// the card's own memory and then for the PC's memory shared with the
    /// card, the budget, the use, what could still be reserved and what
    /// is reserved (the layer reserves none).
    pub(crate) fn video_memory_groups(&self) -> Option<[[u64; 4]; 2]> {
        let adapter = self.adapter.as_ref()?;
        let mut own = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let mut shared = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: plain queries that fill our structures.
        unsafe {
            adapter
                .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut own)
                .ok()?;
            adapter
                .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut shared)
                .ok()?;
        }
        let all = |m: &DXGI_QUERY_VIDEO_MEMORY_INFO| {
            [
                m.Budget,
                m.CurrentUsage,
                m.AvailableForReservation,
                m.CurrentReservation,
            ]
        };
        Some([all(&own), all(&shared)])
    }

    /// Logs [`Self::video_memory_groups`], with `when` it is said.
    pub(crate) fn log_video_memory(&self, when: &str) {
        let Some([own, shared]) = self.video_memory_groups() else {
            return;
        };
        tracing::debug!(
            "video memory as the system counts it, {}: the card's own: budget {} MB, in use {} MB, {} MB could still be \
             reserved, {} MB reserved; the PC's shared with the card: budget {} MB, in use {} MB, {} MB could still be \
             reserved, {} MB reserved",
            when,
            own[0] >> 20,
            own[1] >> 20,
            own[2] >> 20,
            own[3] >> 20,
            shared[0] >> 20,
            shared[1] >> 20,
            shared[2] >> 20,
            shared[3] >> 20
        );
    }

    /// A buffer in system memory that the CPU maps (write-back, so reading
    /// it is fast too) and shaders read and write: for host copies of title
    /// memory that shaders write, which upload memory cannot be. Starts in
    /// the common state (buffers move out of it implicitly).
    /// [`Host::shared_buffer`] for a taker that writes every byte it later
    /// reads: a piece of a heap of ours (`crate::heaps`), not zeroed; a
    /// committed one where none can be placed.
    #[track_caller]
    pub(crate) fn shared_scratch(
        &self,
        pool: Pool,
        size: u64,
    ) -> Option<(ID3D12Resource, *mut u8)> {
        if let Some(buffer) = crate::heaps::buffer(
            &self.device,
            crate::heaps::Kind::Shared,
            pool,
            size,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ) {
            let mut data = std::ptr::null_mut();
            // SAFETY: a live buffer in memory the CPU maps, mapped whole.
            if unsafe { buffer.Map(0, None, Some(&mut data)) }.is_ok() {
                return Some((buffer, data.cast()));
            }
        }
        self.shared_buffer(pool, size)
    }

    /// A buffer in system memory the CPU maps and shaders read and write,
    /// counted in `pool` (`crate::hostmem`); committed, so zeroed.
    #[track_caller]
    pub(crate) fn shared_buffer(&self, pool: Pool, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
        crate::made::at("shared buffer", size);
        MADE[2].fetch_add(1, Ordering::Relaxed);
        MADE[3].fetch_add(size, Ordering::Relaxed);
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size.max(1),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        let mut data = std::ptr::null_mut();
        // SAFETY: plain creation and mapping of a CPU-visible buffer.
        let made = unsafe {
            self.device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut buffer,
                )
                .and_then(|()| {
                    let b = buffer.as_ref().ok_or_else(windows::core::Error::empty)?;
                    b.Map(0, None, Some(&mut data))
                })
        };
        match made {
            Ok(()) => Some((
                buffer.inspect(|b| {
                    crate::hostmem::committed(pool, &heap, b);
                    crate::residency::set_resource(
                        &self.device,
                        b,
                        crate::residency::Priority::Low,
                    );
                    note_buffer("shared", b, size);
                })?,
                data.cast(),
            )),
            Err(e) => {
                tracing::warn!(error = %e, size, "host buffers: no shared buffer");
                None
            }
        }
    }

    /// A buffer in the card's memory that the CPU maps (write-combined, over
    /// the bus: the CPU should write it and not read it) and shaders read,
    /// if the host has such heaps (`GPUUploadHeapSupported`; a large BAR).
    /// Starts in the common state. Counted in `pool` (`crate::hostmem`).
    pub(crate) fn card_mapped_buffer(
        &self,
        pool: Pool,
        size: u64,
    ) -> Option<(ID3D12Resource, *mut u8)> {
        self.card_mapped_buffer_as(pool, size, false)
    }

    /// D3D12 capability plus the per-run upload switch.
    pub(crate) fn gpu_upload_supported(&self) -> bool {
        static SUPPORTED: OnceLock<bool> = OnceLock::new();
        *SUPPORTED.get_or_init(|| {
            let support = crate::rebar::upload_support(&self.device);
            let disabled = std::env::var("JAXE_GPU_UPLOAD").as_deref() == Ok("0");
            tracing::info!(?support, disabled, "D3D12 GPU upload heaps");
            !disabled && support == Some(true)
        })
    }

    /// Check optional headroom at allocation time. No DXGI query by default.
    pub(crate) fn upload_room(&self, bytes: u64) -> bool {
        static RESERVE: OnceLock<u64> = OnceLock::new();
        let reserve = *RESERVE.get_or_init(|| {
            std::env::var("JAXE_UPLOAD_RESERVE_MB")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .and_then(|mb| mb.checked_mul(1 << 20))
                .unwrap_or(0)
        });
        if reserve == 0 {
            return true;
        }
        let Some(adapter) = &self.adapter else { return false };
        let mut local = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: node zero, local budget, caller-owned output.
        let query = unsafe {
            adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut local)
        };
        query.is_ok() && crate::rebar::fits(local.Budget, local.CurrentUsage, bytes, reserve)
    }

    /// [`Host::card_mapped_buffer`], with `uav` one shaders may also write.
    pub(crate) fn card_mapped_buffer_as(
        &self,
        pool: Pool,
        size: u64,
        uav: bool,
    ) -> Option<(ID3D12Resource, *mut u8)> {
        if !self.gpu_upload_supported() || !self.upload_room(size) {
            return None;
        }
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_GPU_UPLOAD,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size.max(1),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: if uav {
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_FLAG_NONE
            },
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        let mut data = std::ptr::null_mut();
        // SAFETY: plain creation and mapping of a CPU-visible buffer.
        let made = unsafe {
            self.device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut buffer,
                )
                .and_then(|()| {
                    let b = buffer.as_ref().ok_or_else(windows::core::Error::empty)?;
                    b.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut data))
                })
        };
        match made {
            Ok(()) => Some((
                buffer.inspect(|b| {
                    crate::hostmem::committed(pool, &heap, b);
                    crate::residency::set_resource(
                        &self.device,
                        b,
                        crate::residency::Priority::Elevated,
                    );
                    note_buffer("mapped in the card's memory", b, size);
                })?,
                data.cast(),
            )),
            Err(e) => {
                tracing::warn!(error = %e, size, "host buffers: no buffer in the card's memory that the CPU maps");
                None
            }
        }
    }

    /// A CPU-mapped card buffer of `size` bytes placed at `from` (a multiple of
    /// 64 KiB) in `heap` (a `D3D12_HEAP_TYPE_GPU_UPLOAD` heap made by
    /// [`Host::gpu_upload_buffer_heap`]). Mapped write-only (`D3D12_RANGE` empty).
    pub(crate) fn card_mapped_buffer_from(
        &self,
        heap: &ID3D12Heap,
        from: u64,
        size: u64,
        uav: bool,
    ) -> Option<(ID3D12Resource, *mut u8)> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size.max(1),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: if uav {
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_FLAG_NONE
            },
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        let mut data = std::ptr::null_mut();
        let empty = D3D12_RANGE::default();
        // SAFETY: placed in a live GPU_UPLOAD heap and mapped write-only.
        let made = unsafe {
            self.device
                .CreatePlacedResource(
                    heap,
                    from,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut buffer,
                )
                .and_then(|()| {
                    let b = buffer.as_ref().ok_or_else(windows::core::Error::empty)?;
                    b.Map(0, Some(&raw const empty), Some(&mut data))
                })
        };
        match made {
            Ok(()) => Some((buffer?, data.cast())),
            Err(e) => {
                tracing::warn!(error = %e, from, size, "host buffers: no placed GPU_UPLOAD buffer in its heap");
                None
            }
        }
    }

    /// A device-local buffer shaders may write (unordered access) and indirect
    /// execution may read, starting in the common state, counted in `pool`
    /// (`crate::hostmem`).
    #[track_caller]
    pub(crate) fn uav_buffer(&self, pool: Pool, size: u64) -> Option<ID3D12Resource> {
        crate::made::at("card buffer", size);
        MADE[4].fetch_add(1, Ordering::Relaxed);
        MADE[5].fetch_add(size, Ordering::Relaxed);
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size.max(1),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a device-local buffer.
        let made = unsafe {
            self.device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut buffer,
            )
        };
        match made {
            Ok(()) => buffer.inspect(|b| {
                crate::hostmem::committed(pool, &heap, b);
                if let Some(priority) = crate::residency::committed_uav() {
                    crate::residency::set_resource(&self.device, b, priority);
                }
                note_buffer("unordered access", b, size);
            }),
            Err(e) => {
                tracing::warn!(error = %e, size, "host buffers: no unordered-access buffer");
                None
            }
        }
    }

    /// Title memory synchronized with enhanced barriers. Creating the buffer
    /// with an initial layout keeps copies and shader accesses in the same
    /// barrier model, including when a copy destination becomes a source in
    /// one ExecuteCommandLists scope.
    /// A heap of `bytes` in the card's memory for buffers only, made zeroed,
    /// counted in `pool` (`crate::hostmem`) until the host destroys it: for
    /// buffers placed in it ([`Host::uav_buffer_from`], [`Host::owned_title_buffer`]).
    #[track_caller]
    pub(crate) fn buffer_heap(&self, pool: Pool, bytes: u64) -> Option<ID3D12Heap> {
        crate::made::at("card heap", bytes);
        MADE[4].fetch_add(1, Ordering::Relaxed);
        MADE[5].fetch_add(bytes, Ordering::Relaxed);
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: bytes.max(1),
            Properties: D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        let made = unsafe { self.device.CreateHeap(&desc, &mut heap) };
        match made.as_ref().ok().and(heap) {
            Some(heap) => {
                crate::hostmem::heap(pool, &heap);
                // As the shader-writable buffers placed in it would be, committed.
                crate::residency::set_heap(
                    &self.device,
                    &heap,
                    crate::residency::Priority::Elevated,
                );
                Some(heap)
            }
            None => {
                tracing::warn!(error = ?made.err(), bytes, "host buffers: no heap in the card's memory for buffers");
                None
            }
        }
    }

    /// As [`Host::buffer_heap`], in `D3D12_HEAP_TYPE_GPU_UPLOAD` card memory
    /// (large BAR, CPU-mapped write-combined) for small direct buffer objects
    /// (`JAXE_OBJECT_DIRECT=1`).
    #[track_caller]
    pub(crate) fn gpu_upload_buffer_heap(&self, pool: Pool, bytes: u64) -> Option<ID3D12Heap> {
        if !self.gpu_upload_supported() || !self.upload_room(bytes) {
            return None;
        }
        crate::made::at("card heap", bytes);
        MADE[4].fetch_add(1, Ordering::Relaxed);
        MADE[5].fetch_add(bytes, Ordering::Relaxed);
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: bytes.max(1),
            Properties: D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_GPU_UPLOAD,
                ..Default::default()
            },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        let made = unsafe { self.device.CreateHeap(&desc, &mut heap) };
        match made.as_ref().ok().and(heap) {
            Some(heap) => {
                crate::hostmem::heap(pool, &heap);
                crate::residency::set_heap(
                    &self.device,
                    &heap,
                    crate::residency::Priority::Elevated,
                );
                Some(heap)
            }
            None => {
                tracing::warn!(error = ?made.err(), bytes, "host buffers: no GPU_UPLOAD heap in the card's memory for buffers");
                None
            }
        }
    }

    pub(crate) fn owned_title_buffer(
        &self,
        size: u64,
        placement: Option<(&ID3D12Heap, u64)>,
    ) -> Option<ID3D12Resource> {
        self.owned_title_buffer_as(size, placement, false)
    }

    pub(crate) fn owned_title_buffer_as(
        &self,
        size: u64,
        placement: Option<(&ID3D12Heap, u64)>,
        tight: bool,
    ) -> Option<ID3D12Resource> {
        if crate::barriers::legacy::enabled() {
            return match placement {
                Some((heap, offset)) => self.uav_buffer_from_as(heap, offset, size, tight),
                None => self.uav_buffer(Pool::Copies, size),
            };
        }
        let device = self.device.cast::<ID3D12Device10>().ok()?;
        let desc = D3D12_RESOURCE_DESC1 {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size.max(1),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: crate::heaps::copies::flags(tight && placement.is_some()),
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: a plain buffer, with a live heap for a placed allocation.
        let made = unsafe {
            if let Some((heap, offset)) = placement {
                device.CreatePlacedResource2(
                    heap,
                    offset,
                    &desc,
                    D3D12_BARRIER_LAYOUT_UNDEFINED,
                    None,
                    None,
                    &mut buffer,
                )
            } else {
                crate::made::at("card buffer", size);
                MADE[4].fetch_add(1, Ordering::Relaxed);
                MADE[5].fetch_add(size, Ordering::Relaxed);
                let heap = D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                };
                device
                    .CreateCommittedResource3(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_BARRIER_LAYOUT_UNDEFINED,
                        None,
                        None,
                        None,
                        &mut buffer,
                    )
                    .map(|()| {
                        if let Some(buffer) = &buffer {
                            crate::hostmem::committed(Pool::Copies, &heap, buffer);
                            note_buffer("unordered access", buffer, size);
                        }
                    })
            }
        };
        match made {
            Ok(()) => buffer,
            Err(error) => {
                tracing::warn!(%error, size, placed = placement.is_some(), "host buffers: no GPU-owned title buffer");
                None
            }
        }
    }

    /// A buffer as [`Host::uav_buffer`]'s of `size` bytes (a multiple of
    /// 64 KiB) placed over the whole of a heap of its own in the card's
    /// memory, with the heap: the buffer's bytes are the heap's, so a
    /// further buffer placed in the heap shows the same bytes from another
    /// first byte ([`Host::uav_buffer_from`]). Zeroed, as a committed buffer
    /// is: the heap is new and made zeroed. The heap is counted in `pool`
    /// (`crate::hostmem`).
    #[track_caller]
    pub(crate) fn uav_buffer_in_heap(
        &self,
        pool: Pool,
        size: u64,
    ) -> Option<(ID3D12Resource, ID3D12Heap)> {
        self.uav_buffer_in_heap_of(pool, size, D3D12_HEAP_TYPE_DEFAULT)
    }

    /// [`Host::uav_buffer_in_heap`] in a caller-selected `heap_type`
    /// (for example `D3D12_HEAP_TYPE_GPU_UPLOAD` for the direct fed heap).
    #[track_caller]
    pub(crate) fn uav_buffer_in_heap_of(
        &self,
        pool: Pool,
        size: u64,
        heap_type: D3D12_HEAP_TYPE,
    ) -> Option<(ID3D12Resource, ID3D12Heap)> {
        crate::made::at("card buffer", size);
        MADE[4].fetch_add(1, Ordering::Relaxed);
        MADE[5].fetch_add(size, Ordering::Relaxed);
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: size.max(1),
            Properties: D3D12_HEAP_PROPERTIES {
                Type: heap_type,
                ..Default::default()
            },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        let made = unsafe { self.device.CreateHeap(&desc, &mut heap) };
        let heap = match made.ok().and(heap) {
            Some(heap) => heap,
            None => {
                tracing::warn!(
                    size,
                    "host buffers: no heap in the card's memory for an unordered-access buffer"
                );
                return None;
            }
        };
        crate::hostmem::heap(pool, &heap);
        crate::residency::dedicated_heap(&self.device, &heap, pool);
        let buffer = self.uav_buffer_from(&heap, 0, size)?;
        note_buffer("unordered access, over a heap of its own", &buffer, size);
        Some((buffer, heap))
    }

    /// A buffer as [`Host::uav_buffer`]'s of `size` bytes placed at byte
    /// `from` (a multiple of 64 KiB) of `heap`, a heap of
    /// [`Host::uav_buffer_in_heap`]'s: it takes no memory of its own and
    /// shows the heap's bytes from `from` on.
    pub(crate) fn uav_buffer_from(
        &self,
        heap: &ID3D12Heap,
        from: u64,
        size: u64,
    ) -> Option<ID3D12Resource> {
        self.uav_buffer_from_as(heap, from, size, false)
    }

    pub(crate) fn uav_buffer_from_as(
        &self,
        heap: &ID3D12Heap,
        from: u64,
        size: u64,
        tight: bool,
    ) -> Option<ID3D12Resource> {
        let desc = placed_uav_desc(size, crate::heaps::copies::flags(tight));
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: plain creation in a live heap.
        let made = unsafe {
            self.device.CreatePlacedResource(
                heap,
                from,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut buffer,
            )
        };
        match made {
            Ok(()) => buffer,
            Err(e) => {
                tracing::warn!(error = %e, from, size, "host buffers: no unordered-access buffer placed in its heap");
                None
            }
        }
    }
}

/// Shared by the tight alignment probe and actual placed UAVs.
pub(crate) fn placed_uav_desc(size: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    }
}

/// For adapters without device-removed data (the software one): the last
/// commands each list of the failed submission noted (with
/// `JAXE_D3D12_DRED`).
fn last_notes(runs: &[&HostList]) -> String {
    let mut text = String::new();
    for (i, r) in runs.iter().enumerate() {
        let notes = r.notes.lock().unwrap_or_else(|e| e.into_inner());
        for (n, _) in notes.iter().rev().take(6).rev() {
            text.push_str(&format!(
                "; list {i} of {}, of its {}: {n}",
                runs.len(),
                notes.len()
            ));
        }
    }
    text
}

/// Where the faulting address `va` lies against a range `(start, bytes)` a
/// command reads.
fn fault_in(va: u64, (start, bytes): (u64, u64)) -> String {
    let end = start + bytes;
    if va < start {
        format!(" (fault {:#x} below its source)", start - va)
    } else if va < end {
        format!(" (fault at source +{:#x})", va - start)
    } else {
        format!(" (fault {:#x} past its source's end)", va - end)
    }
}

/// The commands that may have been running where a list stopped at
/// command `done`: those between the barriers around it (work between
/// barriers overlaps on the GPU), by kind, and what the markers just
/// before them say (`HostList::note_op`, `HostList::note_program`: with
/// device-removed data on).
///
/// A barrier is the old kind (op 15) or the enhanced kind (op 45,
/// `crate::barriers`); the enhanced ones were not counted as barriers, so a
/// window ran on past them. A list that stopped at a barrier, which has no
/// marker, shows the work on both sides of the run of barriers it stopped in.
fn in_flight(
    history: &[D3D12_AUTO_BREADCRUMB_OP],
    markers: &[(u32, String)],
    done: usize,
) -> String {
    let barrier = |op: &D3D12_AUTO_BREADCRUMB_OP| {
        *op == D3D12_AUTO_BREADCRUMB_OP_RESOURCEBARRIER || *op == D3D12_AUTO_BREADCRUMB_OP_BARRIER
    };
    let done = done.min(history.len());
    // Stopped at a barrier: the run of barriers around it is [before, after).
    let on_barrier = history.get(done).is_some_and(barrier);
    let (mut before, mut after) = (done, done);
    if on_barrier {
        while before > 0 && barrier(&history[before - 1]) {
            before -= 1;
        }
        after = done + 1;
        while history.get(after).is_some_and(barrier) {
            after += 1;
        }
    }
    let from = history[..before]
        .iter()
        .rposition(barrier)
        .map_or(0, |b| b + 1);
    let to = history[after..]
        .iter()
        .position(barrier)
        .map_or(history.len(), |b| {
            (after + b).max((done + 1).min(history.len()))
        });
    let mut text = format!(", commands {from}..{to} between its barriers:");
    let mut shown = 0;
    // From just before the command the GPU had not finished: the first
    // twelve after the barrier named draws long done when a list of 79
    // mesh draws stopped at its 45th. Of a run of barriers only the one
    // the list stopped at is shown, so a long run does not use up the twelve.
    for i in from.max(before.saturating_sub(4))..to {
        let op = history[i];
        if op == D3D12_AUTO_BREADCRUMB_OP_SETMARKER || (barrier(&op) && i != done) || shown == 12 {
            continue;
        }
        shown += 1;
        let marker = i
            .checked_sub(1)
            .filter(|&m| history[m] == D3D12_AUTO_BREADCRUMB_OP_SETMARKER)
            .and_then(|m| markers.iter().find(|(at, _)| *at as usize == m))
            .map_or("no marker", |(_, s)| s.as_str());
        text.push_str(&format!("; command {i} (op {}): {marker}", op.0));
    }
    text
}

#[cfg(test)]
mod empty_list_tests {
    use super::*;

    #[test]
    fn deferred_work_survives_the_cut_heuristic() {
        let mut d = Deferred::default();
        assert!(d.empty_for_submit());
        d.ends_at_write = true;
        assert!(d.untouched() && !d.empty_for_submit());
        d.ends_at_write = false;
        d.lighting_ops.push(String::new());
        assert!(!d.empty_for_submit());
        d.lighting_ops.clear();
        d.writes.push((0, crate::queue::Written::Own(0), 8));
        assert!(!d.empty_for_submit());
    }

    /// Compare separate processes with JAXE_SKIP_EMPTY_LISTS=0 and =1.
    /// Each synchronous submission includes real work and a fence wait.
    #[test]
    #[ignore = "release D3D12 microbenchmark, run alone"]
    fn time_empty_title_batch_on_device() {
        jaxe_core::logging::init();
        let host = host().unwrap();
        let lists: Vec<_> = (0..193).map(|_| host.new_list().unwrap()).collect();
        crate::barriers::sync_wait(&lists[96]);
        for list in &lists {
            list.close_title();
        }
        let runs: Vec<_> = lists.iter().collect();
        assert_eq!(
            runs.iter()
                .filter(|l| l.can_skip_empty(Repeat::default(), false))
                .count(),
            192
        );
        let mut times = Vec::new();
        for i in 0..550 {
            let start = std::time::Instant::now();
            host.execute(&runs);
            if i >= 50 {
                times.push(start.elapsed().as_nanos());
            }
        }
        times.sort_unstable();
        eprintln!(
            "{} skip={} synchronous 192 empty + 1 barrier, ns median={} p95={}",
            host.adapter_name(),
            host.skip_empty_lists(),
            times[250],
            times[474],
        );
    }

    #[test]
    #[ignore = "requires D3D12 and JAXE_SKIP_EMPTY_LISTS=1 without capture"]
    fn empty_title_submission_on_device() {
        jaxe_core::logging::init();
        let host = host().unwrap();
        assert!(host.skip_empty_lists());
        let list = host.new_list().unwrap();
        let plain = Repeat::default();
        list.close_title();
        assert!(list.can_skip_empty(plain, false));
        assert!(!list.can_skip_empty(plain, true));
        assert!(!list.can_skip_empty(
            Repeat {
                syncs: true,
                ..plain
            },
            false
        ));
        assert!(!list.can_skip_empty(
            Repeat {
                again: true,
                ..plain
            },
            false
        ));
        let queue = crate::queues::GRAPHICS;
        let before = host.signalled[queue].load(Ordering::Acquire);
        let calls = HOST_ECL_CALLS.load(Ordering::Relaxed);
        host.execute(&[&list]);
        assert!(host.signalled[queue].load(Ordering::Acquire) > before);
        assert_eq!(HOST_ECL_CALLS.load(Ordering::Relaxed), calls);

        list.reset();
        assert!(!list.can_skip_empty(plain, false));
        crate::barriers::sync_wait(&list);
        list.close_title();
        assert!(!list.can_skip_empty(plain, false));
        host.execute(&[&list]);
        assert!(HOST_ECL_CALLS.load(Ordering::Relaxed) > calls);

        // The first frame is sampled. A timestamp is real GPU work even on an
        // otherwise empty list and must survive until the query is read back.
        if crate::cardzones::on() {
            list.reset();
            crate::cardzones::own(&list, "empty list timing test");
            list.close_title();
            assert!(!list.can_skip_empty(plain, false));
            host.execute(&[&list]);
            list.reset();
            list.close_title();
            assert!(list.can_skip_empty(plain, false));
        }
        list.reset();
        list.mark_hudless(1);
        list.close_title();
        assert!(!list.can_skip_empty(plain, false));
        list.reset();
        list.close();
        assert!(!list.can_skip_empty(plain, false));
    }
}

#[cfg(test)]
mod in_flight_tests {
    use super::*;

    #[test]
    #[ignore = "run alone, advances the process submission counters"]
    fn replacing_a_resource_waits_for_the_last_active_submission() {
        use std::sync::mpsc::{self, TryRecvError};

        assert_eq!(started(), finished());
        let (owner, destroyed) = mpsc::channel::<()>();
        let flight = STARTED.fetch_add(1, Ordering::AcqRel) + 1;
        assert!(retire_or_return(owner).is_none());
        bury(flight - 1);
        assert_eq!(destroyed.try_recv(), Err(TryRecvError::Empty));

        FINISHED.store(flight, Ordering::Release);
        bury(flight);
        assert_eq!(
            destroyed.recv_timeout(std::time::Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert_eq!(retire_or_return(7), Some(7));
    }

    fn flight(queue: usize, fence: u64) -> Late {
        Late::Run(Flight {
            number: fence,
            queue,
            fence,
            lists: vec![],
            order: vec![],
            card: None,
            back: vec![],
            closed: vec![],
            backs: vec![],
            touch: None,
            layers: vec![],
            sent_at: Default::default(),
        })
    }

    #[test]
    fn relay_stall_keeps_fences_after_the_last_flights_leave_the_queue() {
        use crate::queues::{COMPUTE, GRAPHICS};
        let line = Mutex::new(Line {
            line: vec![
                flight(GRAPHICS, 10),
                flight(COMPUTE, 5),
                flight(GRAPHICS, 11),
            ],
            lists: LATE_MOST,
            ..Line::default()
        });
        let mut locked = line.lock().unwrap();
        let _landing = locked.begin_landing(3, [12, u64::MAX]);
        assert_eq!(
            relay_report_for(&line),
            "relay: submission line unavailable"
        );
        drop(locked);
        let text = relay_report_for(&line);
        assert!(text.contains("0 queued flights"), "{text}");
        assert!(
            text.contains("landing targets graphics 11, compute 5"),
            "{text}"
        );
        assert!(
            text.contains("completed before landing graphics 12, compute UINT64_MAX"),
            "{text}"
        );
        line.lock().unwrap().settling = false;
        assert!(!relay_report_for(&line).contains("landing targets"));
    }

    #[test]
    fn relay_stall_separates_a_new_landing_from_pending_and_previous_fences() {
        use crate::queues::{COMPUTE, GRAPHICS};
        let line = Mutex::new(Line {
            line: vec![flight(COMPUTE, 4), flight(GRAPHICS, 7), flight(COMPUTE, 5)],
            ..Line::default()
        });
        let mut locked = line.lock().unwrap();
        let _previous = locked.begin_landing(1, [6, 4]);
        let _current = locked.begin_landing(1, [7, 4]);
        drop(locked);
        let text = relay_report_for(&line);
        assert!(text.contains("1 queued flights"), "{text}");
        assert!(text.contains("compute Some(5)"), "{text}");
        assert!(
            text.contains("landing targets graphics 7, compute none"),
            "{text}"
        );
        assert!(!text.contains("removal"), "{text}");
    }

    #[test]
    fn relay_normal_native_landing_does_not_enter_the_device_query() {
        let completed = [24, 11];
        let work = [Some((0, 24)), Some((1, 11)), None, Some((1, 12))];
        assert_eq!(landable(work.into_iter(), completed), 3);
        check_relay_completion(completed, false, || panic!("blocked in device query")).unwrap();
        for fences in [[u64::MAX, 11], [24, u64::MAX], [u64::MAX; 2]] {
            let removed =
                check_relay_completion(fences, false, || Err(DXGI_ERROR_DEVICE_HUNG.into()));
            assert_eq!(removed.unwrap_err().code(), DXGI_ERROR_DEVICE_HUNG);
            let inconsistent = check_relay_completion(fences, false, || Ok(()));
            assert_eq!(inconsistent.unwrap_err().code(), DXGI_ERROR_DEVICE_REMOVED);
        }
        let wine = check_relay_completion(completed, true, || Err(DXGI_ERROR_DEVICE_HUNG.into()));
        assert_eq!(wine.unwrap_err().code(), DXGI_ERROR_DEVICE_HUNG);
    }

    #[test]
    #[ignore = "run alone, explicitly removes this process's D3D12 software device"]
    fn relay_device_status_distinguishes_healthy_and_removed_warp() -> windows::core::Result<()> {
        // SAFETY: this test creates only a local software device and fence.
        // No physical adapter, command queue or game session is involved.
        unsafe {
            let adapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                .EnumWarpAdapter::<IDXGIAdapter1>()?;
            let mut warp: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut warp)?;
            let device = warp.unwrap();
            let fence: ID3D12Fence = device.CreateFence(7, D3D12_FENCE_FLAG_NONE)?;
            assert_eq!(fence.GetCompletedValue(), 7);
            relay_device_status(&device, 1)?;
            device.cast::<ID3D12Device5>()?.RemoveDevice();
            let completed = [fence.GetCompletedValue(), 0];
            let reason =
                check_relay_completion(completed, false, || relay_device_status(&device, 2))
                    .unwrap_err();
            assert_eq!(reason.code(), DXGI_ERROR_DEVICE_REMOVED);
            assert_eq!(fence.GetCompletedValue(), u64::MAX);
        }
        Ok(())
    }

    #[test]
    #[ignore = "isolated D3D12 hardware run without JAXE_GPU_TIMING"]
    fn relay_healthy_device_returns_the_list_budget_after_landing() {
        assert!(late());
        let host = host().unwrap();
        let list = host.new_list().unwrap();
        crate::barriers::sync_wait(&list);
        list.close();
        let number = host.execute_own(&list);
        assert_ne!(number, 0, "expected a submission sent ahead");
        relay_wait(WHY_SYNC, |line| line.line.is_empty() && !line.settling);
        assert_eq!(FINISHED.load(Ordering::Acquire), number);
        assert_eq!(line().lists, 0);
        assert!(!relay_report().contains("landing targets"));
        eprintln!("{} landed submission {number}", host.adapter_name());
        if !on_wine() {
            assert_eq!(RELAY_QUERIES.load(Ordering::Relaxed), 0);
        }
    }

    #[test]
    fn relay_stops_at_first_unfinished_flight_across_queues() {
        let flights = [None, Some((0, 7)), None, Some((1, 9)), Some((0, 8)), None];
        for a in 0..12 {
            for b in 0..12 {
                let expected = if a < 7 {
                    1
                } else if b < 9 {
                    3
                } else if a < 8 {
                    4
                } else {
                    6
                };
                assert_eq!(landable(flights.into_iter(), [a, b]), expected);
            }
        }
        assert_eq!(landable([Some((1, 1))].into_iter(), [9, 0]), 0);
        assert_eq!(landable(std::iter::empty(), [0, 0]), 0);
    }

    #[test]
    fn joined_ranges_preserve_alias_boundaries_and_storage() {
        let mut owned = Vec::with_capacity(16);
        let ptr = owned.as_ptr();
        join_copy_ranges(
            &mut owned,
            [
                (2, 5, 6),
                (0, 4, 5),
                (1, 7, 10),
                (1, 1, 4),
                (1, 3, 7),
                (0, 9, 9),
            ],
        );
        assert_eq!(owned, [(0, 4, 5), (1, 1, 10), (2, 5, 6)]);
        assert_eq!(ptr, owned.as_ptr());
        let mut all = vec![(12, 14)];
        join_ranges(&mut all, owned.iter().map(|&(_, a, b)| (a, b)));
        assert_eq!(all, [(1, 10), (12, 14)]);
    }

    #[test]
    fn indirect_markers_survive_missing_runs_and_reused_lists() {
        let mut recent = RecentNotes::default();
        for id in [42, 43] {
            recent.lists.push_back(SubmittedNotes {
                raw: 7,
                id,
                submission: 8,
                notes: vec![
                    ("first".into(), None),
                    (format!("indirect list={id} args=0x1234"), None),
                ],
                bytes: 0,
            });
        }
        let mut history = vec![NEW; 272];
        history[122..126].copy_from_slice(&[
            MARK,
            DRAW,
            MARK,
            D3D12_AUTO_BREADCRUMB_OP_EXECUTEINDIRECT,
        ]);
        let record = recent.lookup(Some(7), Some(42)).unwrap();
        let markers = dred_markers(&history, &record.notes, None);
        assert!(
            in_flight(&history, &markers, 125)
                .contains("command 125 (op 5): indirect list=42 args=0x1234")
        );
        assert_eq!(recent.lookup(Some(7), None).unwrap().id, 43);
        assert!(recent.lookup(Some(7), Some(44)).is_none());
        assert!(dred_markers(&history, &record.notes[..1], None).is_empty());
    }

    #[test]
    #[ignore = "requires D3D12 and JAXE_D3D12_DRED=1"]
    fn saved_markers_on_device() {
        jaxe_core::logging::init();
        assert!(dred_on());
        let list = host().unwrap().new_list().unwrap();
        list.marker("indirect test args=0x1234".into(), None);
        list.close();
        remember_markers(&list, 77);
        let recent = RECENT_NOTES.lock().unwrap();
        let record = recent
            .lookup(Some(list.list.as_raw() as usize), None)
            .unwrap();
        assert_eq!(record.id, list.id());
        assert_eq!(record.notes[0].0, "indirect test args=0x1234");
    }

    const MARK: D3D12_AUTO_BREADCRUMB_OP = D3D12_AUTO_BREADCRUMB_OP_SETMARKER;
    const DRAW: D3D12_AUTO_BREADCRUMB_OP = D3D12_AUTO_BREADCRUMB_OP_DRAWINSTANCED;
    const NEW: D3D12_AUTO_BREADCRUMB_OP = D3D12_AUTO_BREADCRUMB_OP_BARRIER;

    #[test]
    fn an_enhanced_barrier_ends_the_window_and_a_stop_at_one_shows_both_sides() {
        let history = [MARK, DRAW, NEW, MARK, DRAW, NEW, MARK, DRAW];
        let markers = vec![
            (0, "aaaa".to_owned()),
            (3, "bbbb".to_owned()),
            (6, "cccc".to_owned()),
        ];
        // Stopped at a draw: only the work up to the next barrier.
        let text = in_flight(&history, &markers, 4);
        assert!(
            text.starts_with(", commands 3..5 between its barriers:"),
            "{text}"
        );
        assert!(!text.contains("aaaa") && !text.contains("cccc"), "{text}");
        // Stopped at a barrier: the draws on both sides of it.
        let text = in_flight(&history, &markers, 2);
        assert!(
            text.starts_with(", commands 0..5 between its barriers:"),
            "{text}"
        );
        assert!(text.contains("aaaa") && text.contains("bbbb"), "{text}");
        // Past the end: the list finished everything.
        assert!(
            in_flight(&history[..2], &markers, 2)
                .starts_with(", commands 0..2 between its barriers:")
        );
    }
}

pub(crate) fn transition(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: a borrowed pointer; the barrier never releases it.
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// A window of the given client size, owned by its own message thread.
fn window(width: u32, height: u32) -> windows::core::Result<HWND> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("jaxe-window".into())
        .spawn(move || {
            let made = make_window(width, height);
            let ok = made.is_ok();
            let _ = sender.send(made.map(|h| h.0 as usize));
            if ok {
                pump();
            }
        })
        .map_err(|_| windows::core::Error::empty())?;
    let hwnd = receiver
        .recv()
        .map_err(|_| windows::core::Error::empty())??;
    Ok(HWND(hwnd as *mut _))
}

/// What a user close of our window does (`jaxe-hle`: the title suspends and the process ends).
static ON_CLOSE: OnceLock<fn()> = OnceLock::new();

/// Sets what a user close of our window does.
pub fn set_on_close(close: fn()) {
    let _ = ON_CLOSE.set(close);
}

/// Whether the pointer shows over our window now (`jaxe-hle`: only in menus while not aiming with the mouse).
static CURSOR_WANTED: OnceLock<fn() -> bool> = OnceLock::new();

/// Sets whether the pointer shows over our window.
pub fn set_cursor_wanted(wanted: fn() -> bool) {
    let _ = CURSOR_WANTED.set(wanted);
}

extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if alt_enter(hwnd.0, message, wparam.0, lparam.0) {
        return LRESULT(0);
    }
    // The pointer over the picture: hidden while playing, shown only where it is used (`set_cursor_wanted`).
    const HTCLIENT: isize = 1;
    if message == WM_SETCURSOR
        && (lparam.0 & 0xffff) == HTCLIENT
        && let Some(wanted) = CURSOR_WANTED.get()
        && !wanted()
    {
        // SAFETY: a plain cursor call on the window's thread.
        unsafe {
            let _ = SetCursor(None);
        }
        return LRESULT(1);
    }
    // A user close (Alt+F4, the close button, a close message): the title ends cleanly (`set_on_close`). The default
    // handling would only destroy the window, and the process went on without one.
    const SC_CLOSE: usize = 0xF060;
    if message == WM_CLOSE
        || (message == WM_SYSCOMMAND && wparam.0 & 0xFFF0 == SC_CLOSE)
        || message == WM_DESTROY
    {
        if let Some(close) = ON_CLOSE.get() {
            // SAFETY: our own window, on its thread.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
            close();
            return LRESULT(0);
        }
    }
    // SAFETY: the default handling for our window.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// For the procedure of a window (the title's, through `jaxe-hle`, or
/// ours), before anything else sees `message`: true if it is Alt+Enter in
/// the window the picture is shown in, which then goes no further. The key
/// switches that window between how it was and a borderless window over
/// its monitor ([`switch_borderless`]). The swap chain is not touched: its
/// buffers keep the title's size and stretch to the window, as they do to
/// a window of any size, so neither the copy into them nor frame
/// generation (made for the picture's size) is told anything.
/// Private message posted from the render thread to switch `hwnd` to
/// borderless fullscreen safely on its own Win32 message-loop thread.
const WM_APP_BORDERLESS: u32 = 0x8000 + 0x4C;

pub fn alt_enter(hwnd: *mut std::ffi::c_void, message: u32, wparam: usize, lparam: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{WM_DISPLAYCHANGE, WM_MOVE};
    if matches!(message, WM_DISPLAYCHANGE | WM_MOVE)
        && !hwnd.is_null()
        && hwnd as usize == SHOWN_IN.load(Ordering::Acquire)
    {
        frame_schedule::display_changed(HWND(hwnd), message == WM_DISPLAYCHANGE);
    }
    if crate::display_awake::on_window_message(
        hwnd,
        message,
        wparam,
        SHOWN_IN.load(Ordering::Acquire),
    ) {
        return true;
    }
    // The startup display mode (`JAXE_DISPLAY_MODE`): borderless once, on the window's thread.
    if message == WM_APP_BORDERLESS {
        if WINDOWED.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
            switch_borderless(HWND(hwnd));
        }
        return true;
    }
    // The menu's borderless option ([`ask_borderless`]): taken up on the window's own
    // thread, at any message of the window shown in (the option posts one).
    if hwnd as usize != 0
        && hwnd as usize == SHOWN_IN.load(Ordering::Acquire)
        && !SWITCHING.load(Ordering::Relaxed)
    {
        let asked = BORDERLESS_ASKED.load(Ordering::Relaxed);
        if asked != 0 && (asked == 2) != BORDERLESS_NOW.load(Ordering::Relaxed) {
            switch_borderless(HWND(hwnd));
        }
    }
    // Alt held: bit 29 of the key's flags.
    const ALT: isize = 1 << 29;
    // The key was already down: a repeat.
    const REPEAT: isize = 1 << 30;
    const VK_RETURN: usize = 0x0D;
    let enter = match message {
        WM_SYSKEYDOWN => wparam == VK_RETURN,
        // The character the key makes, which the default procedure would
        // turn into the window menu's key.
        WM_SYSCHAR => wparam == usize::from(b'\r'),
        _ => false,
    };
    if !enter || lparam & ALT == 0 || hwnd as usize != SHOWN_IN.load(Ordering::Acquire) {
        return false;
    }
    if message == WM_SYSKEYDOWN && lparam & REPEAT == 0 {
        switch_borderless(HWND(hwnd));
        // Alt+Enter wins over the menu's choice until the menu changes it again.
        let now = BORDERLESS_NOW.load(Ordering::Relaxed);
        if BORDERLESS_ASKED.load(Ordering::Relaxed) != 0 {
            BORDERLESS_ASKED.store(if now { 2 } else { 1 }, Ordering::Relaxed);
        }
    }
    true
}

/// Whether the window shown in is borderless over its monitor now.
static BORDERLESS_NOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What the menu asks: 0 nothing (the window stays as Alt+Enter leaves it), 1 a window
/// with its frame, 2 borderless.
static BORDERLESS_ASKED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// [`switch_borderless`] is running: the messages it sends the window take nothing up.
static SWITCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The menu's borderless option (`None`: its default, the window as it is). Taken up on
/// the window's thread at its next message, which this posts.
pub fn ask_borderless(on: Option<bool>) {
    BORDERLESS_ASKED.store(
        match on {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        },
        Ordering::Relaxed,
    );
    let shown = SHOWN_IN.load(Ordering::Acquire);
    if shown != 0 {
        // SAFETY: a plain post to the window; a window gone makes it fail, nothing else.
        let _ = unsafe { PostMessageW(Some(HWND(shown as *mut _)), WM_NULL, WPARAM(0), LPARAM(0)) };
    }
}

/// The menu's line for the borderless option.
pub fn borderless_status() -> String {
    let key = if BORDERLESS_NOW.load(Ordering::Relaxed) {
        "status.borderless_on"
    } else {
        "status.borderless_off"
    };
    jaxe_core::i18n::text(key).to_owned()
}

/// How a window was before [`switch_borderless`] made it cover its monitor.
struct Windowed {
    hwnd: usize,
    style: isize,
    ex_style: isize,
    placement: WINDOWPLACEMENT,
}

// SAFETY: a window's handle as a number and plain values.
unsafe impl Send for Windowed {}

static WINDOWED: Mutex<Option<Windowed>> = Mutex::new(None);

/// Makes `hwnd` a borderless window over the monitor it is on, or, if it
/// is one, puts back its frame, place and size. On the window's thread.
/// Ends [`SWITCHING`] however [`switch_borderless`] returns.
struct Switched;
impl Drop for Switched {
    fn drop(&mut self) {
        SWITCHING.store(false, Ordering::Relaxed);
    }
}

fn switch_borderless(hwnd: HWND) {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    SWITCHING.store(true, Ordering::Relaxed);
    let _done = Switched;
    // Not held while the window is moved: that sends it messages.
    let was = WINDOWED.lock().unwrap_or_else(|e| e.into_inner()).take();
    // SAFETY: our caller's window, on its own thread; plain calls on it.
    unsafe {
        if let Some(was) = was.filter(|w| w.hwnd == hwnd.0 as usize) {
            SetWindowLongPtrW(hwnd, GWL_STYLE, was.style);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, was.ex_style);
            let _ = SetWindowPlacement(hwnd, &was.placement);
            // The frame put back is drawn.
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
            );
            mark_fullscreen(hwnd, false);
            BORDERLESS_NOW.store(false, Ordering::Relaxed);
            tracing::debug!("Alt+Enter: the window is back as it was");
            return;
        }
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetWindowPlacement(hwnd, &mut placement).is_err()
            || !GetMonitorInfoW(
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            )
            .as_bool()
        {
            tracing::warn!(
                "Alt+Enter: the window's place or its monitor is not known; the window stays as it is"
            );
            return;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let frame = WS_OVERLAPPEDWINDOW.0 as isize;
        let edges = (WS_EX_DLGMODALFRAME | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE | WS_EX_STATICEDGE).0
            as isize;
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !frame);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style & !edges);
        let m = monitor.rcMonitor;
        // The whole monitor: Windows hides the taskbar only for a window covering all of it (1px short left
        // the taskbar on top for everyone, 07.1). JAXE_BORDERLESS_SHORT=1 keeps it 1px short for 240Hz+ DSC
        // monitors that show "No Signal" when DWM switches to independent flip.
        let short = std::env::var("JAXE_BORDERLESS_SHORT")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true"));
        let borderless_h = if short {
            (m.bottom - m.top).saturating_sub(1)
        } else {
            m.bottom - m.top
        };
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            m.left,
            m.top,
            m.right - m.left,
            borderless_h,
            SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        );
        *WINDOWED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Windowed {
            hwnd: hwnd.0 as usize,
            style,
            ex_style,
            placement,
        });
        // One pixel short of the monitor (the No Signal option, above) the shell does not take the window for a
        // full-screen one, and the taskbar (always on top) stays over the picture unless it
        // hides itself: told so, the taskbar goes below the window while it is active.
        mark_fullscreen(hwnd, true);
        BORDERLESS_NOW.store(true, Ordering::Relaxed);
        tracing::debug!(
            left = m.left,
            top = m.top,
            width = m.right - m.left,
            height = m.bottom - m.top,
            "Alt+Enter: the window covers its monitor, without a frame"
        );
    }
}

/// Tells the taskbar that `hwnd` is (`on`) or no longer is a full-screen window
/// (`ITaskbarList2::MarkFullscreenWindow`): while it is the active window, the taskbar
/// stays below it. On the window's own thread; COM is started for the call only, where
/// the thread has none yet.
fn mark_fullscreen(hwnd: HWND, on: bool) {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::{ITaskbarList2, TaskbarList};
    // SAFETY: plain COM calls on this thread; the taskbar object is let go before COM is
    // ended, and COM is ended only where this call started it (S_OK, S_FALSE).
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let marked = CoCreateInstance::<_, ITaskbarList2>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
            .and_then(|taskbar| {
                taskbar
                    .HrInit()
                    .and_then(|()| taskbar.MarkFullscreenWindow(hwnd, on))
            });
        if let Err(e) = marked {
            tracing::warn!(error = %e, on, "window: the taskbar was not told the window is full-screen");
        }
        if started {
            CoUninitialize();
        }
    }
}

fn make_window(width: u32, height: u32) -> windows::core::Result<HWND> {
    const CLASS: PCWSTR = w!("jaxe");
    // SAFETY: registers our class once and creates a window of it.
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassExW(&class);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        AdjustWindowRect(&mut rect, WS_OVERLAPPEDWINDOW, false)?;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("Jaxe"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rect.right - rect.left,
            rect.bottom - rect.top,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        // Let Windows choose the monitor, then fit the frame before the first
        // show. Alt+Enter saves this placement when it goes borderless.
        fit_presentation_window(hwnd, width, height);
        let _ = ShowWindow(hwnd, SW_SHOW);
        // The launcher hides the console. Windows can use that startup flag
        // instead of SW_SHOW on the process's first ShowWindow call.
        if !IsWindowVisible(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        Ok(hwnd)
    }
}

fn fit_presentation_window(hwnd: HWND, width: u32, height: u32) {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut outer = RECT::default();
    let mut client = RECT::default();
    // SAFETY: our newly created window on its own thread. Keep the system's
    // placement if the monitor or either rectangle is unavailable.
    unsafe {
        let display = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(display, &mut monitor).as_bool()
            || GetWindowRect(hwnd, &mut outer).is_err()
            || GetClientRect(hwnd, &mut client).is_err()
        {
            return;
        }
        if let Some((x, y, w, h)) = fitted_frame(monitor.rcWork, outer, client, width, height) {
            let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }
}

/// Keep a fitting window where Windows put it. Windows can already have
/// clipped one dimension, so use the requested picture for the aspect ratio
/// and the actual rectangles only to measure the frame.
fn fitted_frame(
    work: RECT,
    outer: RECT,
    client: RECT,
    width: u32,
    height: u32,
) -> Option<(i32, i32, i32, i32)> {
    if outer.left >= work.left
        && outer.top >= work.top
        && outer.right <= work.right
        && outer.bottom <= work.bottom
    {
        return None;
    }
    let frame_w = outer.right - outer.left - client.right;
    let frame_h = outer.bottom - outer.top - client.bottom;
    let room_w = work.right - work.left - frame_w;
    let room_h = work.bottom - work.top - frame_h;
    if room_w <= 0 || room_h <= 0 || width == 0 || height == 0 {
        return None;
    }
    let (w, h) = capped_to(width, height, [room_w as u32, room_h as u32]);
    let x = work.left + (room_w - w as i32) / 2;
    let y = work.top + (room_h - h as i32) / 2;
    Some((x, y, w as i32 + frame_w, h as i32 + frame_h))
}

#[cfg(test)]
mod presentation_window_tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn desktop_picture_leaves_room_for_the_frame_and_taskbar() {
        let work = rect(0, 0, 2560, 1392);
        let outer = rect(0, 0, 2576, 1460);
        let client = rect(0, 0, 2560, 1421);
        assert_eq!(
            fitted_frame(work, outer, client, 2560, 1440),
            Some((69, 0, 2421, 1392))
        );
    }

    #[test]
    fn wide_picture_fits_left_of_the_primary_with_a_side_taskbar() {
        let work = rect(-1872, 0, 0, 1080);
        let outer = rect(-1920, 0, 16, 1119);
        let client = rect(0, 0, 1920, 1080);
        assert_eq!(
            fitted_frame(work, outer, client, 3440, 1440),
            Some((-1872, 132, 1872, 816))
        );
    }

    #[test]
    fn fitting_window_or_unknown_work_area_keeps_the_original_placement() {
        let work = rect(0, 0, 1920, 1032);
        let outer = rect(100, 100, 916, 589);
        let client = rect(0, 0, 800, 450);
        assert_eq!(fitted_frame(work, outer, client, 800, 450), None);
        assert_eq!(fitted_frame(RECT::default(), outer, client, 800, 450), None);
    }
}

fn pump() {
    let mut message = MSG::default();
    // SAFETY: the standard message loop of this thread's window.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    crate::display_awake::clear_for_thread();
}

#[cfg(test)]
mod copy_runs_tests {
    use super::*;

    #[test]
    fn an_upload_goes_behind_the_newest_flight_that_writes_its_buffer() {
        let writes = |t: &Touch| t.held_written.contains(&7);
        let (mut writer, mut other) = (Touch::default(), Touch::default());
        writer.held_written.insert(7);
        // Reading the buffer, or writing another one, asks for no wait.
        other.held.insert(7);
        other.held_written.insert(8);
        let (w, o) = (Some(&writer), Some(&other));
        assert_eq!(newest_naming(&[(1, o), (2, o)], 0, writes), None);
        // The newest writer, not the newest sent.
        assert_eq!(newest_naming(&[(1, w), (2, w), (3, o)], 0, writes), Some(2));
        // One whose uses are not known may write it.
        assert_eq!(newest_naming(&[(1, w), (2, None), (3, o)], 0, writes), Some(2));
        // What is waited for already is not waited for again.
        assert_eq!(newest_naming(&[(1, w), (2, o)], 1, writes), None);
    }

    #[test]
    fn a_send_goes_behind_the_newest_flight_that_names_it() {
        let names = |t: &Touch| t.textures.contains_key(&7);
        let other = Touch::default();
        let mut reader = Touch::default();
        let used = TexUse {
            write: false,
            bracket: false,
        };
        reader.textures.insert(7, used);
        let (r, o) = (Some(&reader), Some(&other));
        // None names it: no wait, whatever the card still runs.
        assert_eq!(newest_naming(&[(1, o), (2, o)], 0, names), None);
        // The newest that names it, not the newest sent.
        assert_eq!(newest_naming(&[(1, r), (2, r), (3, o)], 0, names), Some(2));
        // One whose uses are not known may name it.
        assert_eq!(newest_naming(&[(1, r), (2, None), (3, o)], 0, names), Some(2));
        // The queue waits for that one already.
        assert_eq!(newest_naming(&[(1, r), (2, o)], 1, names), None);
    }

    #[test]
    fn flat_spans_merge_cover_and_meet() {
        let mut s = Spans::default();
        s.add(10, 20);
        s.add(30, 40);
        assert!(s.covers(10, 20));
        assert!(s.covers(12, 18));
        assert!(!s.covers(15, 25));
        assert!(!s.meets(20, 30));
        assert!(s.meets(19, 30));
        assert!(s.meets(20, 31));
        // Bridge [10,20) and [30,40) via touching [20,30)
        s.add(20, 30);
        // BTreeMap stores (from, to) pairs
        let mut expected = std::collections::BTreeMap::new();
        expected.insert(10u64, 40u64);
        assert_eq!(s.0, expected);
        assert!(s.covers(10, 40));
    }

    #[test]
    fn copy_runs_into_subsumes_and_splits_overlaps() {
        let mut sc = CopyRunsScratch::default();
        // 0: [0..100), 1: [20..40) (partial overlap -> new run), 2: [50..60) (disjoint from 1, overlaps 0),
        // 3: [20..40) (subsumes 1!).
        let copies = [
            (1usize, 0u64, 100u64),
            (1, 20, 20),
            (1, 50, 10),
            (1, 20, 20),
        ];
        copy_runs_into(&copies, true, &mut sc);
        // Copy 1 was subsumed by copy 3; copies 0 -> run 0, copies 2 & 3 -> run 1.
        assert_eq!(sc.run_bounds.len(), 2);
        assert_eq!(&sc.runs_data[sc.run_bounds[0].0..sc.run_bounds[0].1], &[0]);
        assert_eq!(
            &sc.runs_data[sc.run_bounds[1].0..sc.run_bounds[1].1],
            &[2, 3]
        );
    }

    #[test]
    fn copy_runs_into_multi_dest_and_touching() {
        let mut sc = CopyRunsScratch::default();
        let copies = [
            (1usize, 0u64, 10u64),
            (2, 0, 10),
            (1, 10, 10),
            (2, 5, 10),
            (1, 0, 0),
        ];
        copy_runs_into(&copies, false, &mut sc);
        // Copy 4 (len 0) ignored; dest 1 has [0, 10) & [10, 20) (touching, same run);
        // dest 2 has [0, 10) & [5, 15) (overlapping -> splits before copy 3).
        assert_eq!(sc.run_bounds.len(), 2);
        assert_eq!(
            &sc.runs_data[sc.run_bounds[0].0..sc.run_bounds[0].1],
            &[0, 1, 2]
        );
        assert_eq!(&sc.runs_data[sc.run_bounds[1].0..sc.run_bounds[1].1], &[3]);
    }
}

impl Drop for HostList {
    fn drop(&mut self) {
        self.finish_pending_close();
    }
}

/// A prelude copy from a host shadow into a title list's scratch buffer.
type CardFill = (
    ID3D12Resource,
    u64,
    std::sync::Arc<crate::shadow::Shadow>,
    u64,
    u64,
);

enum PreludeWork<T> {
    Sync,
    Fills(Vec<T>),
    TitleBarriers(Vec<crate::barriers::Batch>),
}

static GROUPED_INPUT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static GROUPED_OUTPUT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn group_barrier_lists() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::trial(&ON, "JAXE_GROUP_BARRIER_LISTS")
}

// Two eligible barrier-only lists can share one prelude even when their
// barriers cannot collapse. Preserve both records in the original order.
// The ordinary submission loop still splits at every write and queue change.
fn share_prelude(
    full: bool,
    edge: Option<crate::barriers::Texture>,
    first: &crate::barriers::Batch,
    group: bool,
) -> bool {
    (full && first.full())
        || edge.zip(first.first_edge()).is_some_and(|(a, b)| crate::barriers::Batch::compatible(a, b))
        || (group && (full || edge.is_some()) && (first.full() || first.first_edge().is_some()))
}

// This is an inexpensive rejection test, never authorization to reorder.
// queue_barriers still checks the actual pair after prelude and sync work.
fn has_foldable_boundary(runs: &[&HostList]) -> bool {
    let mut previous: Option<(usize, bool, Option<crate::barriers::Texture>)> = None;
    for list in runs {
        match list.gpu_work.load(Ordering::Relaxed) {
            GPU_TITLE_EMPTY => continue,
            GPU_BARRIERS => {}
            _ => {
                previous = None;
                continue;
            }
        }
        let batches = list
            .barrier_batches
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let (Some((kind, full, edge)), Some(first)) = (previous, batches.first())
            && kind == list.kind
            && share_prelude(full, edge, first, group_barrier_lists())
        {
            return true;
        }
        previous = batches.last().map(|b| (list.kind, b.full(), b.first_edge()));
    }
    false
}

fn can_append_prelude(unique: bool, write_mark: bool) -> bool {
    unique && !write_mark
}

fn queue_prelude<T>(work: &mut Vec<PreludeWork<T>>, repeat_sync: bool, fills: Vec<T>) {
    if repeat_sync && !ends_in_full_wait(work) {
        work.push(PreludeWork::Sync);
    }
    if !fills.is_empty() {
        if let Some(PreludeWork::Fills(queued)) = work.last_mut() {
            queued.extend(fills);
        } else {
            work.push(PreludeWork::Fills(fills));
        }
    }
}

fn queue_barriers<T>(work: &mut Vec<PreludeWork<T>>, batches: Vec<crate::barriers::Batch>) {
    let mut previous_full = ends_in_full_wait(work);
    let keep = |batch: &crate::barriers::Batch| {
        let full = batch.full();
        !(std::mem::replace(&mut previous_full, full) && full)
    };
    if let Some(PreludeWork::TitleBarriers(queued)) = work.last_mut() {
        if crate::stream_work::barrier_batches() {
            for next in batches.into_iter().filter(keep) {
                if queued
                    .last_mut()
                    .is_some_and(|last| last.join_texture(&next))
                {
                    static FIRST: std::sync::Once = std::sync::Once::new();
                    FIRST
                        .call_once(|| tracing::info!("first cross-list texture transition merged"));
                } else {
                    queued.push(next);
                }
            }
        } else {
            queued.extend(batches.into_iter().filter(keep));
        }
    } else {
        let mut batches = batches;
        batches.retain(keep);
        if !batches.is_empty() {
            work.push(PreludeWork::TitleBarriers(batches));
        }
    }
}

fn ends_in_full_wait<T>(work: &[PreludeWork<T>]) -> bool {
    match work.last() {
        Some(PreludeWork::Sync) => true,
        Some(PreludeWork::TitleBarriers(batches)) => {
            batches.last().is_some_and(crate::barriers::Batch::full)
        }
        Some(PreludeWork::Fills(_)) | None => false,
    }
}

#[cfg(test)]
mod fold_barrier_tests {
    use super::*;

    fn full_batch() -> crate::barriers::Batch {
        crate::barriers::Batch::new(
            &[crate::barriers::Global {
                sync: [crate::barriers::SYNC_ALL, crate::barriers::SYNC_ALL],
                access: [crate::barriers::ACCESS_COMMON, crate::barriers::ACCESS_COMMON],
            }],
            &[],
        )
    }

    fn copy_batch() -> crate::barriers::Batch {
        crate::barriers::Batch::new(
            &[crate::barriers::Global {
                sync: [crate::barriers::SYNC_COPY, crate::barriers::SYNC_ALL],
                access: [
                    crate::barriers::ACCESS_COPY_DEST,
                    crate::barriers::ACCESS_COMMON,
                ],
            }],
            &[],
        )
    }

    #[test]
    #[ignore = "isolated D3D12 process with JAXE_EMPTY_GRIDS=1"]
    fn zero_sized_commands_leave_a_skippable_list_but_preserve_write_marks() {
        let h = host().unwrap();
        let list = h.new_list().unwrap();
        let mut state = crate::draw::State::default();
        for [x, y, z] in [[0, 1, 1], [1, 0, 1], [1, 1, 0]] {
            state.dispatch(&list, x, y, z, false);
            state.dispatch(&list, x, y, z, true);
        }
        state.draw(&list, 3, 0, 0, 0);
        state.draw_indexed(&list, 0, 1, 0, 0, 0);
        state.dispatch_mesh(&list, 0, true);
        list.close_title();
        assert_eq!(crate::gpu_cost::GRIDS.load(Ordering::Relaxed), 6);
        assert_eq!(crate::gpu_cost::DRAWS.load(Ordering::Relaxed), 3);
        assert!(list.can_skip_empty(Repeat::default(), false));
        assert!(!list.can_skip_empty(Repeat::default(), true));
    }

    #[test]
    #[ignore = "isolated D3D12 host with automatic barrier folding"]
    fn automatic_folding_keeps_ordinary_closes_and_requires_a_boundary() {
        assert!(folding() == Folding::Compatible);
        let host = host().unwrap();
        let ordinary = host.new_list().unwrap();
        ordinary.note_gpu_work();
        ordinary.close_title();
        assert!(!ordinary.pending_close());
        let make = || {
            let list = host.new_list().unwrap();
            list.note_barriers(
                &[crate::barriers::Global {
                    sync: [crate::barriers::SYNC_ALL; 2],
                    access: [crate::barriers::ACCESS_COMMON; 2],
                }],
                &[],
            );
            list.close_title();
            list
        };
        let a = make();
        let b = make();
        assert!(!has_foldable_boundary(&[&a]));
        assert!(!has_foldable_boundary(&[&a, &ordinary, &b]));
        assert!(has_foldable_boundary(&[&a, &b]));
        host.execute(&[&a, &b]);
        host.execute(&[&ordinary]);
        let grouping = std::env::var("JAXE_GROUP_BARRIER_LISTS").is_ok_and(|v| v.trim() == "1");
        assert_eq!(GROUPED_INPUT.load(Ordering::Relaxed), if grouping { 2 } else { 0 });
        assert_eq!(GROUPED_OUTPUT.load(Ordering::Relaxed), u64::from(grouping));
        // Check the automatic boundary decision without submitting a synthetic texture.
        let edge = crate::barriers::test_edge(1);
        let texture = host.new_list().unwrap();
        texture.note_barriers(&[], &[edge.first_edge().unwrap()]);
        let full = make();
        assert_eq!(has_foldable_boundary(&[&full, &texture]), grouping);
        assert!(!has_foldable_boundary(&[&full, &ordinary, &texture]));
    }

    #[test]
    fn grouping_keeps_unrelated_texture_barriers_in_order() {
        let a = crate::barriers::test_edge(1);
        let b = crate::barriers::test_edge(2);
        assert!(!share_prelude(false, a.first_edge(), &b, false));
        assert!(share_prelude(false, a.first_edge(), &b, true));
        assert!(share_prelude(true, None, &b, true));
        let mut work: Vec<PreludeWork<u32>> = Vec::new();
        queue_barriers(&mut work, vec![a]);
        queue_barriers(&mut work, vec![b]);
        let [PreludeWork::TitleBarriers(batches)] = work.as_slice() else { panic!() };
        assert_eq!(batches.len(), 2);
        assert_eq!(batches.iter().flat_map(crate::barriers::Batch::resources).collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn grouping_rejects_non_candidates_and_preserves_fill_boundaries() {
        assert!(!share_prelude(true, None, &copy_batch(), true));
        assert!(!share_prelude(false, None, &full_batch(), true));
        assert!(share_prelude(true, None, &full_batch(), false));
        let mut work = Vec::new();
        queue_barriers(&mut work, vec![full_batch()]);
        queue_prelude(&mut work, false, vec![17]);
        queue_barriers(&mut work, vec![full_batch()]);
        assert!(matches!(work.as_slice(), [
            PreludeWork::TitleBarriers(a), PreludeWork::Fills(f), PreludeWork::TitleBarriers(b)
        ] if a[0].full() && b[0].full() && f == &[17]));
    }

    #[test]
    fn can_append_prelude_requires_unique_and_no_write_mark() {
        assert!(can_append_prelude(true, false));
        assert!(!can_append_prelude(false, false));
        assert!(!can_append_prelude(true, true));
        assert!(!can_append_prelude(false, true));
    }

    #[test]
    fn queue_barriers_dedups_adjacent_full_waits_and_keeps_distinct_batches() {
        let mut work: Vec<PreludeWork<u32>> = Vec::new();
        queue_prelude(&mut work, true, Vec::new());
        assert!(ends_in_full_wait(&work));
        // A full-wait barrier immediately after Sync is redundant and dropped.
        queue_barriers(&mut work, vec![full_batch()]);
        assert_eq!(work.len(), 1);
        assert!(matches!(work[0], PreludeWork::Sync));

        // A non-full batch is kept, followed by one full wait (second dropped).
        queue_barriers(&mut work, vec![copy_batch(), full_batch(), full_batch()]);
        assert_eq!(work.len(), 2);
        let PreludeWork::TitleBarriers(ref batches) = work[1] else {
            panic!("expected TitleBarriers");
        };
        assert_eq!(batches.len(), 2);
        assert!(!batches[0].full());
        assert!(batches[1].full());
        assert!(ends_in_full_wait(&work));

        // A repeated sync right after a full barrier batch is also deduplicated.
        queue_prelude(&mut work, true, vec![10, 20]);
        assert_eq!(work.len(), 3);
        assert!(matches!(work[2], PreludeWork::Fills(ref v) if v == &[10, 20]));
        assert!(!ends_in_full_wait(&work));
    }
}

fn supports_immediate(flags: D3D12_COMMAND_LIST_SUPPORT_FLAGS, kind: usize) -> bool {
    let required = match kind {
        crate::allocators::DIRECT => D3D12_COMMAND_LIST_SUPPORT_FLAG_DIRECT,
        crate::allocators::COMPUTE => D3D12_COMMAND_LIST_SUPPORT_FLAG_COMPUTE,
        _ => return false,
    };
    flags.0 & required.0 != 0
}

#[test]
fn indirect_budget_requires_immediate_support_on_actual_list_type() {
    use crate::allocators::{COMPUTE, DIRECT};
    let direct = D3D12_COMMAND_LIST_SUPPORT_FLAG_DIRECT;
    let compute = D3D12_COMMAND_LIST_SUPPORT_FLAG_COMPUTE;
    assert!(!supports_immediate(D3D12_COMMAND_LIST_SUPPORT_FLAGS(0), DIRECT));
    assert!(!supports_immediate(compute, DIRECT));
    assert!(!supports_immediate(direct, COMPUTE));
    assert!(supports_immediate(direct, DIRECT));
    assert!(supports_immediate(direct | compute, COMPUTE));
}

#[test]
#[ignore = "isolated debug device with JAXE_D3D12_DEBUG=1"]
fn unsupported_immediate_writes_use_the_mapped_budget() {
    let h = host().unwrap();
    let queue = h.messages.as_ref().expect("debug layer");
    for flags in [D3D12_COMMAND_LIST_SUPPORT_FLAGS(0), h.immediate_writes] {
        let list = h.new_list_for(crate::allocators::DIRECT).unwrap();
        let card = list.make_card_budget(flags);
        assert_eq!(card.is_some(), supports_immediate(flags, list.kind));
        assert!(list.card_budget.set(card).is_ok());
        let gpu = list.budget().unwrap();
        let (shared, _) = list.budget.get().unwrap().as_ref().unwrap();
        let selected = list.card_budget.get().unwrap().as_ref().unwrap_or(shared);
        // SAFETY: the list owns both live buffers.
        assert_eq!(gpu, unsafe { selected.GetGPUVirtualAddress() });
        assert_eq!(list.budget(), Some(gpu));
        for n in 0..5 {
            list.marker(format!("operation {n}"), None);
        }
        let context = list.close_context();
        assert!(context.contains("list=direct"));
        assert!(!context.contains("operation 0"));
        assert!(context.ends_with("operation 4]"));
        list.close();
        assert_eq!(h.log_messages(), None);
    }
    // SAFETY: static, null-terminated test message consumed by the live queue.
    unsafe {
        queue.AddApplicationMessage(D3D12_MESSAGE_SEVERITY_ERROR, windows::core::s!("validation test")).unwrap();
    }
    assert!(h.log_messages().unwrap().contains("validation test"));
    assert_eq!(h.log_messages(), None);
    assert!(h.first_validation_error.lock().unwrap().as_ref().unwrap().contains("validation test"));
}
